//! One answer of the meeting, from the queue to its last word.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Listener, Manager};

use crate::commands::intelligence_commands::{run_assist, stop_generation};
use crate::intelligence::interview::kept_answer;
use crate::intelligence::generations::Generation;
use crate::intelligence::Written;
use crate::pipeline::trace::{self, Ending};
use crate::state::AppState;
use crate::user_error::UserError;

use super::queue::{ActiveAnswer, Next};

/// How long an automatic answer may run, from the moment its question is taken
/// from the queue. What still arrives does not make it longer.
const ANSWER_TIME_LIMIT: Duration = Duration::from_secs(10);
/// How long a stopped answer gets to end by it
const STOP_GRACE: Duration = Duration::from_secs(1);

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

/// An answer the queue has started.
pub(super) struct Work {
    pub meeting_id: String,
    pub next: Next,
    pub generation: Generation,
}

impl Work {
    pub async fn run(self, app: AppHandle) {
        let Work { meeting_id, next: Next { active, input, completion, by_hand }, generation } = self;
        let state = app.state::<AppState>();
        let service = &state.live_answers;
        let token = generation.cancel_token();
        // Only what Assist answers is an answer to the question.
        let assists = input.mode == "Assist";
        let trace = trace::Answer::begin();
        let question = active.question_id.as_deref().unwrap_or("(none)");
        let times = question.strip_prefix('s').and_then(|id| id.parse().ok()).map(trace::sentence);
        let words = follow(&app, &active, trace.clone());
        let waiting = service.with_meeting(&meeting_id, |queue| queue.waiting().map(|waiting| waiting.name().to_owned()).collect::<Vec<_>>());
        let waiting = waiting.unwrap_or_default();
        trace::gauge("answer queue", waiting.len());
        log::info!(
            "Question {question}: its answer starts ({}, {}), {} more waiting {waiting:?}",
            input.mode, if active.automatic { "automatic" } else { "by hand" }, waiting.len()
        );
        if let Some(heard) = &input.heard_question {
            log::debug!("Question {question} asks: {} | category {:?}, {} earlier answers go along", heard.text, heard.category, heard.earlier.len());
        }
        let answer = run_assist(
            input,
            app.clone(),
            &state,
            Some((&meeting_id, generation)),
        );
        let limit = active.automatic.then_some(ANSWER_TIME_LIMIT);
        let mut out_of_time = false;
        let result = run_limited(limit, trace.run(answer), || {
            out_of_time = true;
            log::warn!("Question {question}: its answer is stopped at the time limit of {} s, while: {}", ANSWER_TIME_LIMIT.as_secs(), trace.current_stage());
            stop_generation(&state, &app, &active.request_id);
        })
        .await
        .unwrap_or(Ok(None));
        app.unlisten(words);
        let truncated = matches!(&result, Ok(Some(written)) if written.truncated);
        if truncated {
            log::warn!("Question {question}: its answer was cut at the output limit");
        }
        let status = outcome(token.is_cancelled(), &result);
        if let (AnswerStatus::Failed, Err(error)) = (status, &result) {
            log::warn!("Question {question}: its answer failed: {error:?}");
        }
        let ending = match status {
            AnswerStatus::Answered => Ending::Answered,
            AnswerStatus::Failed => Ending::Failed,
            AnswerStatus::Cancelled if out_of_time => Ending::TimeLimit,
            AnswerStatus::Cancelled if truncated => Ending::LengthLimit,
            AnswerStatus::Cancelled => Ending::Stopped,
        };
        trace.finish(question, ending, times.filter(|_| !by_hand), assists && active.question_id.is_some());
        let answer = result.as_ref().ok().and_then(Option::as_ref);
        let answer = answer.filter(|_| assists && status == AnswerStatus::Answered);
        let answer = answer.and_then(|written| kept_answer(&written.text));
        service.with_meeting(&meeting_id, |queue| {
            queue.finish(&active.request_id, answer);
            let _ = app.emit(
                "live_answer_finished",
                FinishedAnswer {
                    meeting_id: &meeting_id,
                    answer: &active,
                    status,
                    error: result
                        .as_ref()
                        .err()
                        .filter(|_| status == AnswerStatus::Failed),
                },
            );
            queue.publish(&app);
        });
        service.wake(&app);
        if let Some(completion) = completion {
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

/// Tells `trace` what the answer writes. The listener is there until it is taken off.
fn follow(app: &AppHandle, active: &ActiveAnswer, trace: Arc<trace::Answer>) -> tauri::EventId {
    let request_id = active.request_id.clone();
    app.listen_any("llm_stream_token", move |event| {
        // Another stream may run beside this one; the id is unique in any text.
        if !event.payload().contains(&request_id) {
            return;
        }
        if let Ok(payload) = serde_json::from_str::<crate::llm::provider::StreamTokenPayload>(event.payload()) {
            trace.wrote(&payload.token);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use crate::intelligence::generations::Generations;
    use crate::live_answers::queue::tests::{auto_queue, hear};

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
        let generations = Generations::default();
        let mut queue = auto_queue(1);
        hear(&mut queue, 1, "8.");
        hear(&mut queue, 2, "How did you optimize it?");
        let active = queue.next().unwrap().active;
        let generation = generations.begin_live(&active.request_id);
        let started = tokio::time::Instant::now();
        let tokens = AtomicBool::new(false);
        let answer = async {
            let token = generation.cancel_token();
            while !token.is_cancelled() {
                tokio::time::sleep(Duration::from_millis(100)).await;
                tokens.store(true, Ordering::Relaxed);
            }
            Ok(None)
        };
        let stop = || {
            assert_eq!(started.elapsed(), ANSWER_TIME_LIMIT);
            assert!(generations.stop(&active.request_id));
        };
        let result = run_limited(Some(ANSWER_TIME_LIMIT), answer, stop).await;
        assert!(tokens.load(Ordering::Relaxed));
        assert!(started.elapsed() <= ANSWER_TIME_LIMIT + Duration::from_millis(100));
        assert_eq!(outcome(true, &result.unwrap()), AnswerStatus::Cancelled);

        queue.finish(&active.request_id, None);
        assert_eq!(queue.next().unwrap().active.question_id.as_deref(), Some("s2"));
        // What was cut is no earlier answer for the next one.
        assert!(queue.questions.asking("s2").unwrap().earlier.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_does_not_react_to_the_stop_is_dropped() {
        let generations = Generations::default();
        let generation = generations.begin_live("stuck");
        let token = generation.cancel_token();
        let started = tokio::time::Instant::now();
        let answer = async {
            let _generation = generation;
            std::future::pending::<()>().await
        };
        let ended = run_limited(Some(ANSWER_TIME_LIMIT), answer, || { generations.stop("stuck"); }).await;
        assert!(ended.is_none() && token.is_cancelled());
        assert_eq!(started.elapsed(), ANSWER_TIME_LIMIT + STOP_GRACE);
        assert_eq!(std::sync::Arc::strong_count(&token), 1, "nothing holds it any more");
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_the_user_asked_for_takes_its_time() {
        let answer = tokio::time::sleep(ANSWER_TIME_LIMIT * 3);
        assert!(run_limited(None, answer, || panic!("stopped")).await.is_some());
    }
}
