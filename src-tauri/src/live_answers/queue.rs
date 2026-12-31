//! What waits for an answer in one meeting, what is being answered, and what
//! comes next. Plain state: nothing here waits or talks to a model.

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;

use crate::commands::intelligence_commands::AssistInput;
use crate::intelligence::IntelligenceEngine;
use crate::pipeline::questions::list::{question_id, Questions};
use crate::pipeline::questions::queue::{Classified, Verdict};
use crate::user_error::UserError;

use super::run::Work;

/// The most an automatic answer may write.
const ANSWER_MAX_TOKENS: u64 = 512;

pub(super) type Completion = oneshot::Sender<Result<(), UserError>>;

#[derive(Clone, Serialize)]
pub(super) struct ActiveAnswer {
    pub question_id: Option<String>,
    pub request_id: String,
    pub automatic: bool,
}

pub(super) struct ManualAnswer {
    pub question_id: Option<String>,
    pub input: AssistInput,
    pub completion: Completion,
}

#[derive(Default)]
pub(super) struct MeetingQueue {
    pub id: String,
    /// Auto-Answer is on: new questions wait for an answer, and get it.
    pub enabled: bool,
    pub questions: Questions,
    pub manual: Option<ManualAnswer>,
    pub active: Option<ActiveAnswer>,
    /// The classifier is not answering: every sentence counts as a question.
    pub classifier_down: bool,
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
    classifier_down: bool,
}

/// What `next` starts.
struct Next {
    active: ActiveAnswer,
    input: AssistInput,
    completion: Option<Completion>,
    /// The user asked for the answer, not the classifier.
    by_hand: bool,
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
            classifier_down: self.classifier_down,
        }
    }

    pub fn publish(&self, app: &AppHandle) {
        let _ = app.emit("live_question_queue", self.snapshot());
    }

    fn next(&mut self) -> Option<Next> {
        if let Some(mut manual) = self.manual.take() {
            // The sentence may have gone on since the click.
            if let Some(question) = manual.question_id.as_deref().and_then(|id| self.questions.start(id)) {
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
                by_hand: true,
            });
        }
        if !self.enabled {
            return None;
        }
        let question = self.questions.start_next()?;
        let request_id = uuid::Uuid::new_v4().to_string();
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
            by_hand: question.by_user,
        })
    }

    /// Take in a verdict: whether anything changed, and the request of the
    /// automatic answer to stop, which runs for the same question without its
    /// new words.
    pub fn take(&mut self, classified: Classified) -> (bool, Option<String>) {
        let id = classified.sentence.id;
        let yes = matches!(classified.verdict, Verdict::Answer(_));
        let changed = self.questions.take(classified, self.enabled);
        let outdated = self.active.as_ref().filter(|active| {
            yes && changed && active.automatic && active.question_id.as_deref() == Some(question_id(id).as_str())
        });
        (changed, outdated.map(|active| active.request_id.clone()))
    }

    /// The running answer ended, however it went; `answer` is there when it is whole.
    pub fn finish(&mut self, answer: Option<String>) {
        if let Some(id) = self.active.take().and_then(|active| active.question_id) {
            self.questions.finish(&id, answer);
        }
    }

    pub fn claim_next(&mut self, engine: &IntelligenceEngine) -> Option<Work> {
        // Every foreground caller claims the same slot under the engine lock.
        if engine.is_generating() {
            return None;
        }
        let Next { active, input, completion, by_hand } = self.next()?;
        let guard = engine
            .begin_generation(&active.request_id)
            .expect("foreground slot under engine lock");
        self.active = Some(active.clone());
        Some(Work {
            meeting_id: self.id.clone(),
            active,
            input,
            completion,
            by_hand,
            guard,
        })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::pipeline::questions::sentences::Sentence;
    use crate::pipeline::side::Party;

    pub fn judged(id: u64, text: &str, verdict: Verdict) -> Classified {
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
    pub fn ask(queue: &mut MeetingQueue, id: u64, text: &str) {
        assert!(queue.questions.take(judged(id, text, Verdict::Answer(None)), queue.enabled));
    }

    pub fn auto_queue() -> MeetingQueue {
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
    fn a_question_the_user_queued_is_not_timed_from_its_speech() {
        let mut queue = auto_queue();
        ask(&mut queue, 1, "First?");
        assert!(!queue.next().unwrap().by_hand);
        queue.questions.finish("s1", None);
        queue.questions.queue("s1");
        assert!(queue.next().unwrap().by_hand);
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
                "classifier_down": false,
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
