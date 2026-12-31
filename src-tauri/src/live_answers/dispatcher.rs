//! Which answer runs now: the next one is taken from the meeting's queue as soon
//! as it may start. The classifier's verdicts and the user's clicks come in here.

use std::sync::{Arc, Mutex, Once};

use tauri::{AppHandle, Manager};
use tokio::sync::{oneshot, Notify};

use crate::commands::intelligence_commands::{emit_cancelled, AssistInput};
use crate::pipeline::questions::list::{Asking, Growth};
use crate::pipeline::questions::queue::{Classified, Outbox};
use crate::pipeline::questions::sentences::Sentence;
use crate::pipeline::trace;
use crate::state::AppState;
use crate::user_error::UserError;

use super::queue::{ManualAnswer, MeetingQueue};
use super::run::Work;

/// Ends when the answer the user asked for does.
type Asked = oneshot::Receiver<Result<(), UserError>>;

#[derive(Default)]
pub(crate) struct LiveAnswers {
    meeting: Mutex<Option<MeetingQueue>>,
    changed: Notify,
    worker: Once,
}

impl LiveAnswers {
    /// The questions of a new meeting; its classifier's verdicts go to what this returns.
    pub(crate) fn start_meeting(&self, id: &str, auto_answer: bool, app: &AppHandle) -> Arc<dyn Outbox> {
        if let Ok(mut meeting) = self.meeting.lock() {
            *meeting = Some(MeetingQueue {
                id: id.to_owned(),
                enabled: auto_answer,
                ..Default::default()
            });
        }
        self.changed.notify_one();
        Arc::new(AnswerQueue { app: app.clone(), meeting_id: id.to_owned() })
    }

    /// Auto-Answer was switched; without a meeting nothing happens. What was
    /// asked while it was off is the user's to queue.
    pub(crate) fn set_auto_answer(&self, on: bool, app: &AppHandle) {
        if let Ok(mut meeting) = self.meeting.lock() {
            let Some(queue) = meeting.as_mut() else { return };
            queue.enabled = on;
        }
        self.wake(app);
    }

    /// The question asked last in the meeting `id`.
    pub(crate) fn latest(&self, id: &str) -> Option<Asking> {
        self.with_meeting(id, |queue| queue.questions.asking(&queue.questions.latest()?.id))?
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

    /// Has the windows told everything about the questions.
    pub(crate) fn publish(&self, meeting_id: &str, app: &AppHandle) {
        self.with_meeting(meeting_id, |queue| queue.publish(app));
    }

    /// The user wants a question answered in its turn, also while Auto-Answer is off.
    pub(crate) fn queue_question(&self, meeting_id: &str, question_id: &str, app: &AppHandle) {
        self.with_meeting(meeting_id, |queue| {
            queue.questions.queue(question_id);
            queue.publish(app);
        });
        self.wake(app);
    }

    /// The user takes a question out of the queue; an answer already running goes on.
    pub(crate) fn unqueue_question(&self, meeting_id: &str, question_id: &str, app: &AppHandle) {
        self.with_meeting(meeting_id, |queue| {
            queue.questions.unqueue(question_id);
            queue.publish(app);
        });
    }

    /// The user asks for an answer; `question_id` names the meeting's question it is to.
    /// What it returns ends with the answer. `None`: that question is being answered already.
    pub(crate) fn ask(
        &self,
        meeting_id: &str,
        question_id: Option<String>,
        mut input: AssistInput,
        app: &AppHandle,
    ) -> Result<Option<Asked>, UserError> {
        let state = app.state::<AppState>();
        let (send, receive) = oneshot::channel();
        input
            .request_id
            .get_or_insert_with(|| uuid::Uuid::new_v4().to_string());
        let accepted = self
            .with_meeting(meeting_id, |queue| {
                if let Some(id) = &question_id {
                    let answering = queue
                        .active
                        .as_ref()
                        .is_some_and(|active| active.question_id.as_ref() == Some(id));
                    if answering {
                        return Ok(false);
                    }
                    // The card may show a question a longer one has replaced since: its words still count.
                    let clicked = input.custom_question.take().map(|text| Asking { text, category: None, earlier: Vec::new() });
                    input.heard_question = queue.questions.asking(id).or(clicked);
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
                    cancel(&state, app, &id);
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
            self.wake(app);
        }
        Ok(accepted.then_some(receive))
    }

    pub(super) fn with_meeting<T>(&self, id: &str, f: impl FnOnce(&mut MeetingQueue) -> T) -> Option<T> {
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

/// Where one meeting's classifier leaves its verdicts.
struct AnswerQueue {
    app: AppHandle,
    meeting_id: String,
}

impl Outbox for AnswerQueue {
    fn deliver(&self, classified: Classified) {
        let state = self.app.state::<AppState>();
        state.live_answers.with_meeting(&self.meeting_id, |queue| {
            let (changed, outdated) = queue.take(classified);
            if let Some(request_id) = outdated {
                log::info!("The running answer is stopped: its question went on");
                cancel(&state, &self.app, &request_id);
            }
            trace::gauge("answer queue", queue.questions.waiting().count());
            if changed {
                queue.publish(&self.app);
            }
        });
        state.live_answers.wake(&self.app);
    }

    fn revise(&self, sentence: &Sentence) -> bool {
        let state = self.app.state::<AppState>();
        state.live_answers.with_meeting(&self.meeting_id, |queue| {
            let revision = queue.questions.revise(sentence);
            if let Some(growth) = revision.growth {
                let went = match growth {
                    Growth::Taken => "the question took the words",
                    Growth::Late => "its answer had started",
                };
                log::info!("Sentence {}: it grew after the verdict, {went}", sentence.id);
                trace::count(format!("sentences that grew after the verdict, {went}"));
            }
            if revision.shown {
                queue.publish(&self.app);
            }
            revision.judge_again
        })
        .unwrap_or(false)
    }

    fn classifier_down(&self, down: bool) {
        let state = self.app.state::<AppState>();
        state.live_answers.with_meeting(&self.meeting_id, |queue| {
            queue.classifier_down = down;
            queue.publish(&self.app);
        });
    }
}

/// Works the queue off, one answer after the other.
async fn drive(app: AppHandle) {
    let state = app.state::<AppState>();
    let service = &state.live_answers;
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
        work.run(app.clone()).await;
    }
}

pub(super) fn cancel(state: &AppState, app: &AppHandle, id: &str) {
    let in_flight = state
        .intelligence
        .as_ref()
        .and_then(|engine| engine.lock().ok()?.cancel_request(id));
    emit_cancelled(app, in_flight);
}

