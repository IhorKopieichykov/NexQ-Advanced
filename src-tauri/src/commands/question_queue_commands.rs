//! The running meeting's questions and their answers: the classifier hands its
//! verdicts in here, the answers are given one after the other, and the windows
//! are told about every change.

use std::future::Future;
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use serde::Serialize;
use tauri::{command, AppHandle, Emitter, Listener, Manager, State};
use tokio::sync::{oneshot, Notify};

use crate::intelligence::interview::kept_answer;
use crate::intelligence::{GenerationGuard, IntelligenceEngine, Written};
use crate::pipeline::questions::list::{question_id, Asking, Growth, HeardQuestion, Questions};
use crate::pipeline::questions::queue::{Classified, Outbox, Verdict};
use crate::pipeline::questions::sentences::Sentence;
use crate::pipeline::trace;
use crate::state::AppState;
use crate::user_error::UserError;

use super::intelligence_commands::{emit_cancelled, run_assist, AssistInput};

/// How long an automatic answer may run, from the moment its question is taken
/// from the queue. What still arrives does not make it longer.
const ANSWER_TIME_LIMIT: Duration = Duration::from_secs(10);
/// The most an automatic answer may write.
const ANSWER_MAX_TOKENS: u64 = 512;
/// How long a stopped answer gets to end by itself.
const STOP_GRACE: Duration = Duration::from_secs(1);

type Completion = oneshot::Sender<Result<(), UserError>>;

#[derive(Clone, Serialize)]
struct ActiveAnswer {
    question_id: Option<String>,
    request_id: String,
    automatic: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
enum AnswerStatus {
    Answered,
    Failed,
    Cancelled,
}

/// How one attempt ended. It names the request, so a retried question keeps
/// every earlier result.
#[derive(Clone, Serialize)]
struct FinishedAnswer<'a> {
    meeting_id: &'a str,
    #[serde(flatten)]
    answer: &'a ActiveAnswer,
    status: AnswerStatus,
    error: Option<&'a UserError>,
}

struct ManualAnswer {
    question_id: Option<String>,
    input: AssistInput,
    completion: Completion,
}

#[derive(Default)]
struct MeetingQueue {
    id: String,
    /// Auto-Answer is on: new questions wait for an answer, and get it.
    enabled: bool,
    questions: Questions,
    manual: Option<ManualAnswer>,
    active: Option<ActiveAnswer>,
}

#[derive(Clone, Serialize)]
struct ShownQuestion<'a> {
    id: &'a str,
    text: &'a str,
    asked_ms: u64,
}

/// Everything about the questions, so a window that opens late or misses one
/// change is right again with the next.
#[derive(Clone, Serialize)]
struct QueueSnapshot<'a> {
    meeting_id: &'a str,
    /// Oldest first.
    questions: Vec<ShownQuestion<'a>>,
    /// Ids waiting for an automatic answer, the next one first.
    waiting: Vec<&'a str>,
    active: Option<&'a ActiveAnswer>,
}

/// The moments of a question the time to its answer is counted from (epoch ms).
#[derive(Debug, Clone, Copy)]
struct AskedAt {
    /// Its speech ended, if the recognizer tells it.
    spoken_ms: Option<u64>,
    /// Its sentence was ready.
    ready_ms: u64,
    /// The user asked for the answer: how long ago the question was heard says
    /// nothing then.
    by_hand: bool,
}

impl AskedAt {
    fn new(question: &HeardQuestion, by_hand: bool) -> Self {
        Self { spoken_ms: question.spoken_ms, ready_ms: question.asked_ms, by_hand }
    }
}

/// What `next` starts: `asked` is there for a question heard in the meeting.
struct Next {
    active: ActiveAnswer,
    input: AssistInput,
    completion: Option<Completion>,
    asked: Option<AskedAt>,
}

impl MeetingQueue {
    fn snapshot(&self) -> QueueSnapshot<'_> {
        let shown = self.questions.all().iter().map(|question| ShownQuestion {
            id: &question.id,
            text: &question.text,
            asked_ms: question.asked_ms,
        });
        QueueSnapshot {
            meeting_id: &self.id,
            questions: shown.collect(),
            waiting: self.questions.waiting().collect(),
            active: self.active.as_ref(),
        }
    }

    fn publish(&self, app: &AppHandle) {
        let _ = app.emit("live_question_queue", self.snapshot());
    }

    fn next(&mut self) -> Option<Next> {
        if let Some(mut manual) = self.manual.take() {
            let started = manual.question_id.as_deref().and_then(|id| self.questions.start(id));
            // The sentence may have gone on since the click.
            if let Some(question) = &started {
                manual.input.heard_question = self.questions.asking(&question.id);
            }
            return Some(Next {
                active: ActiveAnswer {
                    question_id: manual.question_id,
                    request_id: manual.input.request_id.clone().expect("manual request id"),
                    automatic: false,
                },
                input: manual.input,
                completion: Some(manual.completion),
                asked: started.map(|question| AskedAt::new(&question, true)),
            });
        }
        if !self.enabled {
            return None;
        }
        let question = self.questions.start_next()?;
        let request_id = uuid::Uuid::new_v4().to_string();
        let asked = AskedAt::new(&question, question.by_user);
        Some(Next {
            input: AssistInput {
                mode: "Assist".into(),
                request_id: Some(request_id.clone()),
                heard_question: self.questions.asking(&question.id),
                max_tokens: Some(ANSWER_MAX_TOKENS),
                ..Default::default()
            },
            active: ActiveAnswer {
                question_id: Some(question.id),
                request_id,
                automatic: true,
            },
            completion: None,
            asked: Some(asked),
        })
    }

    /// Take in a verdict: whether anything changed, and the request of the
    /// automatic answer to stop, which runs for the same question without its
    /// new words.
    fn take(&mut self, classified: Classified) -> (bool, Option<String>) {
        let id = classified.sentence.id;
        let yes = matches!(classified.verdict, Verdict::Answer(_));
        let changed = self.questions.take(classified, self.enabled);
        let outdated = self.active.as_ref().filter(|active| {
            yes && changed && active.automatic && active.question_id.as_deref() == Some(question_id(id).as_str())
        });
        (changed, outdated.map(|active| active.request_id.clone()))
    }

    /// The running answer ended, however it went; `answer` is there when it is whole.
    fn finish(&mut self, answer: Option<String>) {
        if let Some(id) = self.active.take().and_then(|active| active.question_id) {
            self.questions.finish(&id, answer);
        }
    }

    fn claim_next(&mut self, engine: &IntelligenceEngine) -> Option<Work> {
        // Every foreground caller claims the same slot under the engine lock.
        if engine.is_generating() {
            return None;
        }
        let Next { active, input, completion, asked } = self.next()?;
        let guard = engine
            .begin_generation(&active.request_id)
            .expect("foreground slot under engine lock");
        self.active = Some(active.clone());
        Some(Work {
            meeting_id: self.id.clone(),
            active,
            input,
            completion,
            asked,
            guard,
        })
    }
}

#[derive(Default)]
pub(crate) struct LiveQuestionQueue {
    meeting: Mutex<Option<MeetingQueue>>,
    changed: Notify,
    worker: Once,
}

impl LiveQuestionQueue {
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

/// Where one meeting's classifier leaves its verdicts.
struct AnswerQueue {
    app: AppHandle,
    meeting_id: String,
}

impl Outbox for AnswerQueue {
    fn deliver(&self, classified: Classified) {
        let state = self.app.state::<AppState>();
        state.live_questions.with_meeting(&self.meeting_id, |queue| {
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
        state.live_questions.wake(&self.app);
    }

    fn revise(&self, sentence: &Sentence) -> bool {
        let state = self.app.state::<AppState>();
        state.live_questions.with_meeting(&self.meeting_id, |queue| {
            let revision = queue.questions.revise(sentence);
            if let Some(growth) = revision.growth {
                let went = match growth {
                    Growth::Taken => "the question took the words",
                    Growth::Late => "its answer had started",
                };
                log::info!("Sentence {}: it grew after the verdict, {went}", sentence.id);
            }
            if revision.shown {
                queue.publish(&self.app);
            }
            revision.judge_again
        })
        .unwrap_or(false)
    }
}

struct Work {
    meeting_id: String,
    active: ActiveAnswer,
    input: AssistInput,
    completion: Option<Completion>,
    asked: Option<AskedAt>,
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
        // Only what Assist answers is an answer to the question.
        let assists = work.input.mode == "Assist";
        let trace = trace::Answer::begin();
        let question = work.active.question_id.as_deref().unwrap_or("(none)");
        let times = question.strip_prefix('s').and_then(|id| id.parse().ok()).map(trace::sentence).unwrap_or_default();
        let asked = work.asked.map(|asked| AskedAt { spoken_ms: asked.spoken_ms.or(times.spoken), ..asked });
        let first_word = log_times(&app, &work.active, asked, trace.clone());
        let waiting = service.with_meeting(&work.meeting_id, |queue| queue.questions.waiting().map(str::to_owned).collect::<Vec<_>>());
        let waiting = waiting.unwrap_or_default();
        trace::gauge("answer queue", waiting.len());
        log::info!(
            "Question {question}: its answer starts ({}, {}), {} more waiting {waiting:?}",
            work.input.mode, if work.active.automatic { "automatic" } else { "by hand" }, waiting.len()
        );
        if let Some(heard) = &work.input.heard_question {
            log::debug!("Question {question} asks: {} | category {:?}, {} earlier answers go along", heard.text, heard.category, heard.earlier.len());
        }
        let answer = run_assist(
            work.input,
            app.clone(),
            &state,
            Some((&work.meeting_id, work.guard)),
        );
        let limit = work.active.automatic.then_some(ANSWER_TIME_LIMIT);
        let result = run_limited(limit, trace.run(answer), || {
            log::warn!("Question {question}: its answer is stopped at the time limit of {} s, while: {}", ANSWER_TIME_LIMIT.as_secs(), trace.current_stage());
            trace::count("answers over the time limit");
            cancel(&state, &app, &work.active.request_id);
        })
        .await
        .unwrap_or(Ok(None));
        app.unlisten(first_word);
        if matches!(&result, Ok(Some(written)) if written.truncated) {
            log::warn!("Question {question}: its answer was cut at the output limit");
        }
        let status = outcome(token.is_cancelled(), &result);
        if let (AnswerStatus::Failed, Err(error)) = (status, &result) {
            log::warn!("Question {question}: its answer failed: {error:?}");
        }
        let how = match status {
            AnswerStatus::Answered => "ANSWERED",
            AnswerStatus::Failed => "FAILED",
            AnswerStatus::Cancelled => "STOPPED",
        };
        let from_speech = asked.filter(|asked| !asked.by_hand);
        trace.finish(question, how, from_speech.map(|asked| (asked.ready_ms, trace::SentenceTimes { spoken: asked.spoken_ms, ..times })));
        let answer = result.as_ref().ok().and_then(Option::as_ref);
        let answer = answer.filter(|_| assists && status == AnswerStatus::Answered);
        let answer = answer.and_then(|written| kept_answer(&written.text));
        service.with_meeting(&work.meeting_id, |queue| {
            queue.finish(answer);
            let _ = app.emit(
                "live_answer_finished",
                FinishedAnswer {
                    meeting_id: &work.meeting_id,
                    answer: &work.active,
                    status,
                    error: result
                        .as_ref()
                        .err()
                        .filter(|_| status == AnswerStatus::Failed),
                },
            );
            queue.publish(&app);
        });
        if let Some(completion) = work.completion {
            let _ = completion.send(if token.is_cancelled() { Ok(()) } else { result.map(drop) });
        }
    }
}

/// Waits for `answer`, at most `limit`. Then `stop` tells it to end; one that
/// does not within [`STOP_GRACE`] is dropped with all it holds (`None`).
async fn run_limited<T>(limit: Option<Duration>, answer: impl Future<Output = T>, stop: impl FnOnce()) -> Option<T> {
    let Some(limit) = limit else {
        return Some(answer.await);
    };
    tokio::pin!(answer);
    if let Ok(ended) = tokio::time::timeout(limit, &mut answer).await {
        return Some(ended);
    }
    stop();
    tokio::time::timeout(STOP_GRACE, answer).await.ok()
}

/// An answer cut at the output limit is as unfinished as a stopped one.
fn outcome(stopped: bool, result: &Result<Option<Written>, UserError>) -> AnswerStatus {
    match result {
        _ if stopped => AnswerStatus::Cancelled,
        Err(_) => AnswerStatus::Failed,
        Ok(Some(written)) if written.truncated => AnswerStatus::Cancelled,
        Ok(_) => AnswerStatus::Answered,
    }
}

/// Follows what the answer writes and logs how long its first word took. The
/// listener is there until it is taken off.
fn log_times(app: &AppHandle, active: &ActiveAnswer, asked: Option<AskedAt>, trace: Arc<trace::Answer>) -> tauri::EventId {
    let now_ms = || chrono::Utc::now().timestamp_millis() as u64;
    let started_ms = now_ms();
    let question = active.question_id.clone().unwrap_or_default();
    let request_id = active.request_id.clone();
    app.listen_any("llm_stream_token", move |event| {
        // Another stream may run beside this one; the id is unique in any text.
        if !event.payload().contains(&request_id) {
            return;
        }
        let payload: Option<crate::llm::provider::StreamTokenPayload> = serde_json::from_str(event.payload()).ok();
        let first = payload.is_some_and(|payload| trace.wrote(&payload.token));
        if let Some(asked) = asked.filter(|_| first) {
            log::info!("Question {question}: first word {}", first_word_times(asked, started_ms, now_ms()));
        }
    })
}

/// The time to the first word and the stages it is made of, which add up to it.
fn first_word_times(asked: AskedAt, started_ms: u64, word_ms: u64) -> String {
    let model = word_ms.saturating_sub(started_ms);
    if asked.by_hand {
        return format!("{model} ms after its answer started (asked by hand)");
    }
    let queue = started_ms.saturating_sub(asked.ready_ms);
    match asked.spoken_ms {
        Some(spoken_ms) => {
            let recognition = asked.ready_ms.saturating_sub(spoken_ms);
            let total = recognition + queue + model;
            format!("{total} ms after its speech ended: until its sentence was ready {recognition}, classifier and queue {queue}, documents, prompt and model {model}")
        }
        None => {
            let total = queue + model;
            format!("{total} ms after its sentence was ready: classifier and queue {queue}, documents, prompt and model {model} (end of speech unknown)")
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

/// For a window that opens: everything about the questions, as the next event.
#[command]
pub(crate) fn send_live_questions(meeting_id: String, app: AppHandle, state: State<'_, AppState>) {
    state.live_questions.with_meeting(&meeting_id, |queue| queue.publish(&app));
}

/// The user wants a question answered in its turn, also while Auto-Answer is off.
#[command]
pub(crate) fn queue_live_question(meeting_id: String, question_id: String, app: AppHandle, state: State<'_, AppState>) {
    state.live_questions.with_meeting(&meeting_id, |queue| {
        queue.questions.queue(&question_id);
        queue.publish(&app);
    });
    state.live_questions.wake(&app);
}

/// The user takes a question out of the queue; an answer already running goes on.
#[command]
pub(crate) fn unqueue_live_question(meeting_id: String, question_id: String, app: AppHandle, state: State<'_, AppState>) {
    state.live_questions.with_meeting(&meeting_id, |queue| {
        queue.questions.unqueue(&question_id);
        queue.publish(&app);
    });
}

/// `question_id` names the meeting's question the action answers.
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
    use std::sync::atomic::{AtomicBool, Ordering};
    use crate::pipeline::questions::sentences::Sentence;
    use crate::pipeline::side::Party;

    fn judged(id: u64, text: &str, verdict: Verdict) -> Classified {
        Classified {
            sentence: Sentence {
                id,
                party: Party::Them,
                turn_id: id,
                text: text.into(),
                span: 0..text.len(),
                turn_start_ms: 0,
                ready_at_ms: id,
                spoken_ms: None,
            },
            pieces: Vec::new(),
            context: String::new(),
            verdict,
        }
    }

    /// The classifier says "yes" to a sentence; its question goes by `s<id>`.
    fn ask(queue: &mut MeetingQueue, id: u64, text: &str) {
        assert!(queue.questions.take(judged(id, text, Verdict::Answer(None)), queue.enabled));
    }

    fn auto_queue() -> MeetingQueue {
        MeetingQueue { enabled: true, ..Default::default() }
    }

    fn next_id(queue: &mut MeetingQueue) -> Option<String> {
        let id = queue.next().and_then(|next| next.active.question_id);
        id.inspect(|id| queue.questions.finish(id, None))
    }

    fn manual(queue: &mut MeetingQueue, id: &str, request_id: &str) {
        let (completion, _) = oneshot::channel();
        let input = AssistInput {
            mode: "Assist".into(),
            request_id: Some(request_id.into()),
            ..Default::default()
        };
        queue.manual = Some(ManualAnswer { question_id: Some(id.into()), input, completion });
    }

    #[test]
    fn an_automatic_answer_is_asked_with_the_question_alone() {
        let mut queue = auto_queue();
        ask(&mut queue, 1, "Why Rust?");
        let next = queue.next().unwrap();
        assert!(next.active.automatic && next.completion.is_none());
        assert_eq!(next.input.mode, "Assist");
        assert_eq!(next.input.heard_question.unwrap().text, "Why Rust?");
        assert_eq!(next.input.request_id.as_deref(), Some(next.active.request_id.as_str()));
        // The talk is read when the answer starts, and only the user may launch sources.
        assert!(next.input.custom_question.is_none() && next.input.transcript_segments.is_none());
        assert!(next.input.sources.is_none());
    }

    #[test]
    fn only_an_automatic_answer_has_an_output_limit() {
        let mut queue = auto_queue();
        ask(&mut queue, 1, "Why Rust?");
        assert_eq!(queue.next().unwrap().input.max_tokens, Some(ANSWER_MAX_TOKENS));
        manual(&mut queue, "s1", "manual");
        assert_eq!(queue.next().unwrap().input.max_tokens, None);
    }

    #[test]
    fn an_answer_cut_at_the_output_limit_is_not_a_finished_one() {
        let written = |truncated| Ok(Some(Written { text: "You can".into(), truncated }));
        assert_eq!(outcome(false, &written(false)), AnswerStatus::Answered);
        assert_eq!(outcome(false, &written(true)), AnswerStatus::Cancelled);
        assert_eq!(outcome(true, &written(false)), AnswerStatus::Cancelled);
        assert_eq!(outcome(false, &Err(UserError::busy())), AnswerStatus::Failed);
    }

    /// A model that never ends its answer: a token every 100 ms.
    #[tokio::test(start_paused = true)]
    async fn an_endless_answer_is_stopped_and_the_next_question_starts() {
        let engine = IntelligenceEngine::new();
        let mut queue = auto_queue();
        ask(&mut queue, 1, "8.");
        ask(&mut queue, 2, "How did you optimize it?");
        let Work { guard, active, .. } = queue.claim_next(&engine).unwrap();
        let started = tokio::time::Instant::now();
        let tokens = AtomicBool::new(false);
        let answer = async {
            let token = guard.cancel_token();
            while !token.is_cancelled() {
                tokio::time::sleep(Duration::from_millis(100)).await;
                tokens.store(true, Ordering::Relaxed);
            }
            drop(guard);
            Ok(None)
        };
        let stop = || {
            assert_eq!(started.elapsed(), ANSWER_TIME_LIMIT);
            assert!(engine.cancel_request(&active.request_id).is_some());
        };
        let result = run_limited(Some(ANSWER_TIME_LIMIT), answer, stop).await;
        assert!(tokens.load(Ordering::Relaxed));
        assert!(started.elapsed() <= ANSWER_TIME_LIMIT + Duration::from_millis(100));
        assert_eq!(outcome(true, &result.unwrap()), AnswerStatus::Cancelled);

        queue.finish(None);
        assert_eq!(queue.claim_next(&engine).unwrap().active.question_id.as_deref(), Some("s2"));
        // What was cut is no earlier answer for the next one.
        assert!(queue.questions.asking("s2").unwrap().earlier.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_does_not_react_to_the_stop_is_dropped() {
        let engine = IntelligenceEngine::new();
        let guard = engine.begin_generation("stuck").unwrap();
        let started = tokio::time::Instant::now();
        let answer = async {
            let _guard = guard;
            std::future::pending::<()>().await
        };
        let ended = run_limited(Some(ANSWER_TIME_LIMIT), answer, || drop(engine.cancel_request("stuck"))).await;
        assert!(ended.is_none());
        assert_eq!(started.elapsed(), ANSWER_TIME_LIMIT + STOP_GRACE);
        assert!(!engine.is_generating());
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_the_user_asked_for_takes_its_time() {
        let answer = tokio::time::sleep(ANSWER_TIME_LIMIT * 3);
        assert!(run_limited(None, answer, || panic!("stopped")).await.is_some());
    }

    #[test]
    fn with_auto_answer_off_questions_are_shown_and_not_answered() {
        let mut queue = MeetingQueue::default();
        ask(&mut queue, 1, "Off?");
        assert!(queue.next().is_none());
        assert_eq!(queue.snapshot().questions.len(), 1);

        // On again: only what is asked from now on, and what the user queues.
        queue.enabled = true;
        assert!(queue.next().is_none());
        ask(&mut queue, 2, "On?");
        queue.questions.queue("s1");
        queue.enabled = false;
        assert!(queue.next().is_none());
        assert_eq!(queue.snapshot().waiting, ["s2", "s1"]);
        queue.enabled = true;
        assert_eq!(next_id(&mut queue).as_deref(), Some("s2"));
        assert_eq!(next_id(&mut queue).as_deref(), Some("s1"));
    }

    #[test]
    fn the_question_being_answered_is_not_queued_again_until_it_ends() {
        let engine = IntelligenceEngine::new();
        let mut queue = auto_queue();
        ask(&mut queue, 1, "First?");
        let first = queue.claim_next(&engine).unwrap();
        queue.questions.queue("s1");
        assert!(queue.snapshot().waiting.is_empty());

        queue.finish(None);
        drop(first.guard);
        queue.questions.queue("s1");
        let retry = queue.claim_next(&engine).unwrap();
        assert_eq!(retry.active.question_id.as_deref(), Some("s1"));
        assert_ne!(retry.active.request_id, first.active.request_id);
    }

    #[test]
    fn a_running_answer_is_stopped_only_by_a_yes_to_the_longer_question() {
        let engine = IntelligenceEngine::new();
        let mut queue = auto_queue();
        ask(&mut queue, 1, "16.");
        let first = queue.claim_next(&engine).unwrap();
        let longer = "16. Why did you leave?";
        assert_eq!(queue.take(judged(1, "16", Verdict::Answer(None))).1, None);
        assert_eq!(queue.take(judged(1, longer, Verdict::Skip)).1, None);
        assert!(queue.snapshot().waiting.is_empty());
        let (_, stopped) = queue.take(judged(1, longer, Verdict::Answer(None)));
        assert_eq!(stopped.as_ref(), Some(&first.active.request_id));

        // The stopped attempt ends: the next one still waits, and runs as its own.
        queue.finish(None);
        drop(first.guard);
        assert_eq!(queue.snapshot().waiting, ["s1"]);
        let next = queue.claim_next(&engine).unwrap();
        assert_ne!(next.active.request_id, first.active.request_id);
        assert_eq!(next.input.heard_question.unwrap().text, longer);
        assert!(queue.next().is_none());
    }

    #[test]
    fn an_answer_the_user_asked_for_is_not_stopped_by_the_longer_question() {
        let engine = IntelligenceEngine::new();
        let mut queue = auto_queue();
        ask(&mut queue, 1, "16.");
        manual(&mut queue, "s1", "manual");
        let _running = queue.claim_next(&engine).unwrap();
        assert_eq!(queue.take(judged(1, "16. Why did you leave?", Verdict::Answer(None))).1, None);
        assert_eq!(queue.snapshot().waiting, ["s1"]);
    }

    #[test]
    fn the_users_pick_goes_before_the_waiting_questions() {
        let mut queue = auto_queue();
        ask(&mut queue, 1, "First?");
        ask(&mut queue, 2, "Second?");
        manual(&mut queue, "s2", "manual");
        let picked = queue.next().unwrap();
        assert_eq!(picked.active.question_id.as_deref(), Some("s2"));
        assert_eq!(picked.active.request_id, "manual");
        assert!(!picked.active.automatic);
        assert_eq!(next_id(&mut queue).as_deref(), Some("s1"));
        assert!(queue.next().is_none());
    }

    #[test]
    fn a_clicked_question_is_asked_as_it_is_when_its_answer_starts() {
        let mut queue = auto_queue();
        ask(&mut queue, 1, "Would you store it?");
        assert!(queue.next().is_some());
        queue.finish(None);
        queue.questions.revise(&Sentence {
            id: 1,
            party: Party::Them,
            turn_id: 1,
            text: "Would you store it in one table?".into(),
            span: 0..0,
            turn_start_ms: 0,
            ready_at_ms: 1,
            spoken_ms: None,
        });
        manual(&mut queue, "s1", "again");
        let next = queue.next().unwrap();
        assert_eq!(next.input.heard_question.unwrap().text, "Would you store it in one table?");
    }

    #[test]
    fn the_first_word_is_timed_from_the_end_of_the_speech() {
        let asked = AskedAt { spoken_ms: Some(1_000), ready_ms: 3_500, by_hand: false };
        assert_eq!(
            first_word_times(asked, 3_900, 4_400),
            "3400 ms after its speech ended: until its sentence was ready 2500, classifier and queue 400, documents, prompt and model 500"
        );
        assert_eq!(
            first_word_times(AskedAt { spoken_ms: None, ..asked }, 3_900, 4_400),
            "900 ms after its sentence was ready: classifier and queue 400, documents, prompt and model 500 (end of speech unknown)"
        );
        assert_eq!(
            first_word_times(AskedAt { by_hand: true, ..asked }, 60_000, 60_500),
            "500 ms after its answer started (asked by hand)"
        );
    }

    #[test]
    fn a_question_the_user_queued_is_not_timed_from_its_speech() {
        let mut queue = auto_queue();
        ask(&mut queue, 1, "First?");
        assert!(!queue.next().unwrap().asked.unwrap().by_hand);
        queue.questions.finish("s1", None);
        queue.questions.queue("s1");
        assert!(queue.next().unwrap().asked.unwrap().by_hand);
    }

    #[test]
    fn the_windows_get_everything_at_once() {
        let engine = IntelligenceEngine::new();
        let mut queue = auto_queue();
        queue.id = "m1".into();
        ask(&mut queue, 1, "First?");
        ask(&mut queue, 2, "Second?");
        let work = queue.claim_next(&engine).unwrap();
        assert_eq!(
            serde_json::to_value(queue.snapshot()).unwrap(),
            serde_json::json!({
                "meeting_id": "m1",
                "questions": [
                    { "id": "s1", "text": "First?", "asked_ms": 1 },
                    { "id": "s2", "text": "Second?", "asked_ms": 2 },
                ],
                "waiting": ["s2"],
                "active": { "question_id": "s1", "request_id": work.active.request_id, "automatic": true },
            })
        );
    }

    #[tokio::test]
    async fn cancellation_waits_for_the_foreground_slot_before_the_manual_answer() {
        let engine = IntelligenceEngine::new();
        let released = engine.foreground_released();
        let mut queue = auto_queue();
        ask(&mut queue, 1, "First?");
        let first = queue.claim_next(&engine).unwrap();
        let token = first.guard.cancel_token();

        ask(&mut queue, 2, "Next?");
        ask(&mut queue, 3, "Urgent?");
        assert!(!token.is_cancelled());
        assert!(queue.claim_next(&engine).is_none());
        manual(&mut queue, "s3", "manual");
        assert_eq!(engine.cancel_request(&first.active.request_id), Some(first.active.request_id.clone()));
        assert!(token.is_cancelled());
        assert!(queue.claim_next(&engine).is_none());

        drop(first.guard);
        tokio::time::timeout(std::time::Duration::from_secs(1), released.notified()).await.unwrap();
        queue.finish(None);
        let urgent = queue.claim_next(&engine).unwrap();
        assert_eq!(urgent.active.question_id.as_deref(), Some("s3"));
        drop(urgent.guard);
        queue.finish(None);
        assert_eq!(queue.claim_next(&engine).unwrap().active.question_id.as_deref(), Some("s2"));
    }
}
