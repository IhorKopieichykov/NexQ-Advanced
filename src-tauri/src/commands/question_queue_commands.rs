use std::collections::HashMap;
use std::sync::{Mutex, Once};

use serde::Serialize;
use tauri::{command, AppHandle, Emitter, Manager, State};
use tokio::sync::{oneshot, Notify};

use crate::intelligence::question_queue::{QuestionOutcome, QuestionQueue, QueuedQuestion};
use crate::intelligence::{GenerationGuard, IntelligenceEngine};
use crate::state::AppState;
use crate::user_error::UserError;

use super::intelligence_commands::{emit_cancelled, run_assist, AssistInput};

type Completion = oneshot::Sender<Result<(), UserError>>;

#[derive(Clone, Serialize)]
struct ActiveAnswer {
    question_id: Option<String>,
    request_id: String,
    automatic: bool,
}

struct ManualAnswer {
    question_id: Option<String>,
    input: AssistInput,
    completion: Completion,
}

#[derive(Default)]
struct MeetingQueue {
    id: String,
    enabled: bool,
    was_enabled: bool,
    questions: QuestionQueue,
    waiting: HashMap<String, AssistInput>,
    manual: Option<ManualAnswer>,
    active: Option<ActiveAnswer>,
}

#[derive(Clone, Serialize)]
struct QueueSnapshot<'a> {
    meeting_id: &'a str,
    questions: Vec<&'a QueuedQuestion>,
    active: Option<&'a ActiveAnswer>,
}

impl MeetingQueue {
    fn publish(&self, app: &AppHandle) {
        let _ = app.emit(
            "live_question_queue",
            QueueSnapshot {
                meeting_id: &self.id,
                questions: self.questions.questions().collect(),
                active: self.active.as_ref(),
            },
        );
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.was_enabled |= enabled;
    }

    fn enqueue(&mut self, id: String, text: String, mut input: AssistInput) {
        if self.was_enabled && self.questions.enqueue(id.clone(), text.clone()) {
            input.custom_question = Some(text);
            input.sources = None;
            self.waiting.insert(id, input);
        }
    }

    fn dismiss(&mut self, id: &str) {
        self.questions.dismiss(id);
        self.waiting.remove(id);
    }

    fn next(&mut self) -> Option<(ActiveAnswer, AssistInput, Option<Completion>)> {
        if let Some(mut manual) = self.manual.take() {
            let request_id = manual.input.request_id.clone().expect("manual request id");
            if let Some(id) = &manual.question_id {
                let text = manual
                    .input
                    .custom_question
                    .clone()
                    .expect("manual question has text");
                self.questions.enqueue(id.clone(), text);
                self.questions
                    .start_question(id, request_id.clone())
                    .expect("validated manual question");
                if let Some(saved) = self.waiting.remove(id) {
                    manual.input.transcript_segments = saved.transcript_segments;
                }
            }
            return Some((
                ActiveAnswer {
                    question_id: manual.question_id,
                    request_id,
                    automatic: false,
                },
                manual.input,
                Some(manual.completion),
            ));
        }
        if !self.enabled {
            return None;
        }
        let question = self.questions.start_next()?;
        let mut input = self
            .waiting
            .remove(&question.question_id)
            .expect("queued automatic question has input");
        let request_id = question
            .request_id
            .expect("started question has a request id");
        input.request_id = Some(request_id.clone());
        Some((
            ActiveAnswer {
                question_id: Some(question.question_id),
                request_id,
                automatic: true,
            },
            input,
            None,
        ))
    }

    fn claim_next(&mut self, engine: &IntelligenceEngine) -> Option<Work> {
        // Every foreground caller claims the same slot under the engine lock.
        if engine.is_generating() {
            return None;
        }
        let (active, input, completion) = self.next()?;
        let guard = engine
            .begin_generation(&active.request_id)
            .expect("foreground slot under engine lock");
        self.active = Some(active.clone());
        Some(Work {
            meeting_id: self.id.clone(),
            active,
            input,
            completion,
            guard,
        })
    }

    fn finish(&mut self, request_id: &str, outcome: QuestionOutcome) {
        self.questions.finish(request_id, outcome);
        self.active = None;
    }
}

#[derive(Default)]
pub(crate) struct LiveQuestionQueue {
    meeting: Mutex<Option<MeetingQueue>>,
    changed: Notify,
    worker: Once,
}

impl LiveQuestionQueue {
    pub(crate) fn start_meeting(&self, id: &str) {
        if let Ok(mut meeting) = self.meeting.lock() {
            *meeting = Some(MeetingQueue {
                id: id.to_owned(),
                ..Default::default()
            });
        }
        self.changed.notify_one();
    }

    pub(crate) fn end_meeting(&self, id: &str, state: &AppState, app: &AppHandle) {
        if let Ok(mut meeting) = self.meeting.lock() {
            if meeting.as_ref().is_some_and(|queue| queue.id == id) {
                if let Some(active) = meeting.take().and_then(|queue| queue.active) {
                    cancel(state, app, &active.request_id);
                }
            }
        }
        self.changed.notify_one();
    }

    fn with_meeting<T>(&self, id: &str, f: impl FnOnce(&mut MeetingQueue) -> T) -> Option<T> {
        let mut meeting = self.meeting.lock().ok()?;
        meeting.as_mut().filter(|queue| queue.id == id).map(f)
    }

    fn wake(&self, app: &AppHandle) {
        self.worker.call_once(|| {
            tauri::async_runtime::spawn(drive(app.clone()));
        });
        self.changed.notify_one();
    }

    fn take_work(&self, state: &AppState, app: &AppHandle) -> Option<Work> {
        let mut meeting = self.meeting.lock().ok()?;
        let queue = meeting.as_mut()?;
        let engine = state.intelligence.as_ref()?.lock().ok()?;
        let work = queue.claim_next(&engine)?;
        drop(engine);
        queue.publish(app);
        Some(work)
    }
}

struct Work {
    meeting_id: String,
    active: ActiveAnswer,
    input: AssistInput,
    completion: Option<Completion>,
    guard: GenerationGuard,
}

async fn drive(app: AppHandle) {
    let state = app.state::<AppState>();
    let service = &state.live_questions;
    let Some(released) = state.intelligence.as_ref().and_then(|engine| {
        engine
            .lock()
            .ok()
            .map(|engine| engine.foreground_released())
    }) else {
        return;
    };
    loop {
        let Some(work) = service.take_work(&state, &app) else {
            tokio::select! {
                _ = service.changed.notified() => {},
                _ = released.notified() => {},
            }
            continue;
        };
        let token = work.guard.cancel_token();
        let result = run_assist(
            work.input,
            app.clone(),
            &state,
            Some((&work.meeting_id, work.guard)),
        )
        .await;
        let outcome = if token.is_cancelled() {
            QuestionOutcome::Cancelled
        } else if result.is_err() {
            QuestionOutcome::Failed
        } else {
            QuestionOutcome::Answered
        };
        service.with_meeting(&work.meeting_id, |queue| {
            queue.finish(&work.active.request_id, outcome);
            queue.publish(&app);
        });
        if let Some(completion) = work.completion {
            let _ = completion.send(if token.is_cancelled() { Ok(()) } else { result });
        }
    }
}

fn cancel(state: &AppState, app: &AppHandle, id: &str) {
    let in_flight = state
        .intelligence
        .as_ref()
        .and_then(|engine| engine.lock().ok()?.cancel_request(id));
    emit_cancelled(app, in_flight);
}

#[command]
pub(crate) fn set_live_question_auto(
    meeting_id: String,
    enabled: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) {
    state.live_questions.with_meeting(&meeting_id, |queue| {
        queue.set_enabled(enabled);
        queue.publish(&app);
    });
    state.live_questions.wake(&app);
}

#[command]
pub(crate) fn enqueue_live_question(
    meeting_id: String,
    question_id: String,
    text: String,
    input: AssistInput,
    app: AppHandle,
    state: State<'_, AppState>,
) {
    state.live_questions.with_meeting(&meeting_id, |queue| {
        queue.enqueue(question_id, text, input);
        queue.publish(&app);
    });
    state.live_questions.wake(&app);
}

#[command]
pub(crate) fn dismiss_live_question(
    meeting_id: String,
    question_id: String,
    withdraw: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) {
    state.live_questions.with_meeting(&meeting_id, |queue| {
        if let Some(active) = &queue.active {
            if withdraw && active.automatic && active.question_id.as_deref() == Some(&question_id) {
                cancel(&state, &app, &active.request_id);
            }
        }
        let picked = queue
            .manual
            .as_ref()
            .is_some_and(|manual| manual.question_id.as_deref() == Some(&question_id));
        // A detector withdrawal cannot stop a request the user has selected.
        if picked && !withdraw {
            if let Some(manual) = queue.manual.take() {
                let _ = manual.completion.send(Ok(()));
            }
        }
        if !picked || !withdraw {
            queue.dismiss(&question_id);
        }
        queue.publish(&app);
    });
}

#[command]
pub(crate) async fn run_live_action(
    meeting_id: String,
    question_id: Option<String>,
    mut input: AssistInput,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), UserError> {
    if state.intelligence.is_none() {
        return Err(UserError::not_ready());
    }
    let (send, receive) = oneshot::channel();
    input
        .request_id
        .get_or_insert_with(|| uuid::Uuid::new_v4().to_string());
    let accepted = state
        .live_questions
        .with_meeting(&meeting_id, |queue| {
            if let Some(id) = &question_id {
                if queue
                    .active
                    .as_ref()
                    .is_some_and(|active| active.question_id.as_ref() == Some(id))
                {
                    return Ok(false);
                }
                if input.custom_question.is_none() || !queue.questions.can_start_manually(id) {
                    return Ok(false);
                }
            }
            let foreground_id = state
                .intelligence
                .as_ref()
                .and_then(|engine| engine.lock().ok()?.foreground_request_id());
            let busy = foreground_id.is_some();
            // Other live actions retain their existing ability to interrupt Auto-Answer.
            if input.mode != "Assist"
                && (queue.manual.is_some()
                    || busy && !queue.active.as_ref().is_some_and(|active| active.automatic))
            {
                return Err(UserError::new("ai.generationRunning"));
            }
            if let Some(id) = foreground_id {
                cancel(&state, &app, &id);
            }
            if let Some(previous) = queue.manual.replace(ManualAnswer {
                question_id,
                input,
                completion: send,
            }) {
                let _ = previous.completion.send(Ok(()));
            }
            Ok(true)
        })
        .transpose()?
        .unwrap_or(false);
    if accepted {
        state.live_questions.wake(&app);
        return receive.await.unwrap_or(Ok(()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intelligence::question_queue::QuestionStatus;

    fn input(text: &str, transcript: &str) -> AssistInput {
        serde_json::from_value(serde_json::json!({
            "mode": "Assist",
            "customQuestion": text,
            "transcriptSegments": transcript,
        }))
        .unwrap()
    }

    fn enqueue(queue: &mut MeetingQueue, id: &str, transcript: &str) {
        queue.enqueue(id.into(), id.into(), input(id, transcript));
    }

    fn manual(queue: &mut MeetingQueue, id: &str, request_id: &str) {
        let (completion, _) = oneshot::channel();
        let mut input = input(id, "transcript at click");
        input.request_id = Some(request_id.into());
        queue.manual = Some(ManualAnswer {
            question_id: Some(id.into()),
            input,
            completion,
        });
    }

    #[test]
    fn initially_off_collects_nothing_then_pause_keeps_pending_work() {
        let mut queue = MeetingQueue::default();
        enqueue(&mut queue, "before", "first snapshot");
        assert!(queue.questions.questions().next().is_none());

        queue.set_enabled(true);
        enqueue(&mut queue, "first", "first snapshot");
        let (first, _, _) = queue.next().unwrap();
        queue.set_enabled(false);
        enqueue(&mut queue, "second", "second snapshot");
        enqueue(&mut queue, "third", "third snapshot");
        queue.dismiss("second");
        enqueue(&mut queue, "second", "duplicate");

        assert!(queue
            .questions
            .finish(&first.request_id, QuestionOutcome::Failed));
        assert!(queue.next().is_none());
        queue.set_enabled(true);
        let (third, input, _) = queue.next().unwrap();
        assert_eq!(third.question_id.as_deref(), Some("third"));
        assert_eq!(input.transcript_segments.as_deref(), Some("third snapshot"));
    }

    #[test]
    fn pending_manual_question_takes_priority_and_reuses_the_snapshot() {
        let mut queue = MeetingQueue::default();
        queue.set_enabled(true);
        enqueue(&mut queue, "first", "first snapshot");
        enqueue(&mut queue, "second", "second snapshot");
        manual(&mut queue, "second", "manual");
        let (second, input, _) = queue.next().unwrap();
        assert_eq!(second.question_id.as_deref(), Some("second"));
        assert_eq!(second.request_id, "manual");
        assert!(!second.automatic);
        assert_eq!(
            input.transcript_segments.as_deref(),
            Some("second snapshot")
        );

        queue
            .questions
            .finish(&second.request_id, QuestionOutcome::Answered);
        let (first, _, _) = queue.next().unwrap();
        assert_eq!(first.question_id.as_deref(), Some("first"));
        queue
            .questions
            .finish(&first.request_id, QuestionOutcome::Cancelled);
        assert!(queue.next().is_none());

        manual(&mut queue, "second", "retry");
        let (retry, _, _) = queue.next().unwrap();
        assert_eq!(retry.question_id, second.question_id);
        assert_ne!(retry.request_id, second.request_id);
        assert!(!queue
            .questions
            .finish(&second.request_id, QuestionOutcome::Answered));
        assert_eq!(
            queue.questions.questions().last().unwrap().status,
            QuestionStatus::Generating
        );
    }

    #[tokio::test]
    async fn cancellation_waits_for_the_foreground_slot_before_the_manual_answer() {
        let engine = IntelligenceEngine::new();
        let released = engine.foreground_released();
        let mut queue = MeetingQueue::default();
        queue.set_enabled(true);
        enqueue(&mut queue, "first", "first snapshot");
        let first = queue.claim_next(&engine).unwrap();
        let token = first.guard.cancel_token();

        enqueue(&mut queue, "next-auto", "second snapshot");
        assert!(!token.is_cancelled());
        assert!(queue.claim_next(&engine).is_none());
        manual(&mut queue, "urgent", "manual");
        assert_eq!(
            engine.cancel_request(&first.active.request_id),
            Some(first.active.request_id.clone())
        );
        assert!(token.is_cancelled());
        assert!(queue.claim_next(&engine).is_none());

        drop(first.guard);
        tokio::time::timeout(std::time::Duration::from_secs(1), released.notified())
            .await
            .unwrap();
        queue.finish(&first.active.request_id, QuestionOutcome::Cancelled);
        let urgent = queue.claim_next(&engine).unwrap();
        assert_eq!(urgent.active.question_id.as_deref(), Some("urgent"));
        drop(urgent.guard);
        queue.finish(&urgent.active.request_id, QuestionOutcome::Answered);
        assert_eq!(
            queue
                .claim_next(&engine)
                .unwrap()
                .active
                .question_id
                .as_deref(),
            Some("next-auto")
        );
    }
}
