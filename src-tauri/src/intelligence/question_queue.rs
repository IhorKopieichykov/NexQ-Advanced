use std::collections::{HashSet, VecDeque};

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum QuestionStatus {
    Queued,
    Generating,
    Answered,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionOutcome {
    Answered,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QueuedQuestion {
    pub question_id: String,
    pub text: String,
    pub status: QuestionStatus,
    pub request_id: Option<String>,
}

/// One meeting's questions, kept in arrival order even after they finish.
/// The caller owns the generation and reports when it has actually stopped.
#[derive(Default)]
pub struct QuestionQueue {
    questions: VecDeque<QueuedQuestion>,
    seen: HashSet<String>,
}

impl QuestionQueue {
    /// A repeated submission of the same question id leaves the original alone.
    pub fn enqueue(&mut self, question_id: String, text: String) -> bool {
        if !self.seen.insert(question_id.clone()) {
            return false;
        }
        self.questions.push_back(QueuedQuestion {
            question_id,
            text,
            status: QuestionStatus::Queued,
            request_id: None,
        });
        true
    }

    pub fn questions(&self) -> impl Iterator<Item = &QueuedQuestion> {
        self.questions.iter()
    }

    /// Dismiss a waiting question without changing the order of the others.
    pub fn remove_queued(&mut self, question_id: &str) -> bool {
        let Some(index) = self
            .questions
            .iter()
            .position(|q| q.question_id == question_id && q.status == QuestionStatus::Queued)
        else {
            return false;
        };
        self.questions.remove(index).is_some()
    }

    pub fn start_next(&mut self) -> Option<QueuedQuestion> {
        let index = self
            .questions
            .iter()
            .position(|q| q.status == QuestionStatus::Queued)?;
        self.start(index)
    }

    /// A manual request can pick a waiting question or start another attempt.
    pub fn start_question(
        &mut self,
        question_id: &str,
        request_id: String,
    ) -> Option<QueuedQuestion> {
        let index = self
            .questions
            .iter()
            .position(|q| q.question_id == question_id && q.status != QuestionStatus::Generating)?;
        self.start_with_id(index, request_id)
    }

    fn start(&mut self, index: usize) -> Option<QueuedQuestion> {
        self.start_with_id(index, uuid::Uuid::new_v4().to_string())
    }

    fn start_with_id(&mut self, index: usize, request_id: String) -> Option<QueuedQuestion> {
        if self
            .questions
            .iter()
            .any(|q| q.status == QuestionStatus::Generating)
        {
            return None;
        }
        let question = &mut self.questions[index];
        question.request_id = Some(request_id);
        question.status = QuestionStatus::Generating;
        Some(question.clone())
    }

    pub(crate) fn can_start_manually(&self, id: &str) -> bool {
        !self.seen.contains(id)
            || self
                .questions
                .iter()
                .any(|q| q.question_id == id && q.status != QuestionStatus::Generating)
    }

    pub(crate) fn dismiss(&mut self, question_id: &str) {
        self.seen.insert(question_id.to_owned());
        self.remove_queued(question_id);
    }

    /// A late result from a previous attempt must not change a retried question.
    pub fn finish(&mut self, request_id: &str, outcome: QuestionOutcome) -> bool {
        let Some(question) = self.questions.iter_mut().find(|q| {
            q.status == QuestionStatus::Generating && q.request_id.as_deref() == Some(request_id)
        }) else {
            return false;
        };
        question.status = match outcome {
            QuestionOutcome::Answered => QuestionStatus::Answered,
            QuestionOutcome::Failed => QuestionStatus::Failed,
            QuestionOutcome::Cancelled => QuestionStatus::Cancelled,
        };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_start_in_fifo_order_one_at_a_time() {
        let mut queue = QuestionQueue::default();
        assert!(queue.start_next().is_none());
        queue.enqueue("first".into(), "What would you store?".into());
        queue.enqueue("second".into(), "How would you index it?".into());

        let first = queue.start_next().expect("first question starts");
        assert_eq!(first.question_id, "first");
        assert_eq!(first.status, QuestionStatus::Generating);
        assert!(queue.start_next().is_none());
        assert!(queue
            .start_question("second", uuid::Uuid::new_v4().to_string())
            .is_none());
        assert!(queue.finish(
            first.request_id.as_deref().unwrap(),
            QuestionOutcome::Answered
        ));

        let second = queue.start_next().expect("second question starts");
        assert_eq!(second.question_id, "second");
        assert_ne!(second.request_id, first.request_id);
        assert!(queue.finish(
            second.request_id.as_deref().unwrap(),
            QuestionOutcome::Answered
        ));
        assert!(queue.start_next().is_none());
        assert!(queue
            .questions()
            .all(|q| q.status == QuestionStatus::Answered));
    }

    #[test]
    fn question_ids_keep_identical_text_independent() {
        let mut queue = QuestionQueue::default();
        assert!(queue.enqueue("first".into(), "Why?".into()));
        assert!(queue.enqueue("second".into(), "Why?".into()));
        assert!(!queue.enqueue("first".into(), "Different text".into()));

        let questions: Vec<_> = queue.questions().collect();
        assert_eq!(questions.len(), 2);
        assert_eq!(questions[0].text, "Why?");
        assert_ne!(questions[0].question_id, questions[1].question_id);
    }

    #[test]
    fn a_manual_pick_keeps_its_id_and_does_not_run_again_automatically() {
        let mut queue = QuestionQueue::default();
        queue.enqueue("first".into(), "First question".into());
        queue.enqueue("second".into(), "Second question".into());

        let picked = queue
            .start_question("second", uuid::Uuid::new_v4().to_string())
            .expect("manual pick starts");
        assert_eq!(picked.question_id, "second");
        assert!(queue
            .start_question("second", uuid::Uuid::new_v4().to_string())
            .is_none());
        assert!(queue.finish(
            picked.request_id.as_deref().unwrap(),
            QuestionOutcome::Answered
        ));
        let first = queue.start_next().expect("first question is still queued");
        assert_eq!(first.question_id, "first");
        assert!(queue.finish(
            first.request_id.as_deref().unwrap(),
            QuestionOutcome::Answered
        ));
        assert!(queue.start_next().is_none());
        let ids: Vec<_> = queue.questions().map(|q| q.question_id.as_str()).collect();
        assert_eq!(ids, ["first", "second"]);
    }

    #[test]
    fn a_waiting_question_can_be_removed_by_id() {
        let mut queue = QuestionQueue::default();
        queue.enqueue("first".into(), "First question".into());
        queue.enqueue("second".into(), "Second question".into());
        queue.enqueue("third".into(), "Third question".into());
        let first = queue.start_next().expect("first question starts");

        assert!(!queue.remove_queued("first"));
        assert!(queue.remove_queued("second"));
        assert!(!queue.remove_queued("second"));
        assert!(queue
            .start_question("second", uuid::Uuid::new_v4().to_string())
            .is_none());
        assert!(queue.finish(
            first.request_id.as_deref().unwrap(),
            QuestionOutcome::Answered
        ));
        assert_eq!(queue.start_next().unwrap().question_id, "third");
    }

    #[test]
    fn a_new_manual_question_can_take_the_slot_after_cancellation() {
        let mut queue = QuestionQueue::default();
        queue.enqueue("old".into(), "Old question".into());
        let old = queue
            .start_question("old", uuid::Uuid::new_v4().to_string())
            .expect("old manual question starts");
        queue.enqueue("waiting".into(), "Waiting question".into());
        queue.enqueue("urgent".into(), "Urgent question".into());

        assert!(queue
            .start_question("urgent", uuid::Uuid::new_v4().to_string())
            .is_none());
        assert!(queue.finish(
            old.request_id.as_deref().unwrap(),
            QuestionOutcome::Cancelled
        ));
        let urgent = queue
            .start_question("urgent", uuid::Uuid::new_v4().to_string())
            .expect("new manual question starts");
        assert_eq!(urgent.question_id, "urgent");
        assert!(queue.finish(
            urgent.request_id.as_deref().unwrap(),
            QuestionOutcome::Answered
        ));
        assert_eq!(queue.start_next().unwrap().question_id, "waiting");
        assert_eq!(
            queue.questions().next().unwrap().status,
            QuestionStatus::Cancelled
        );
    }

    #[test]
    fn failed_and_cancelled_questions_wait_for_a_manual_retry() {
        for (outcome, status) in [
            (QuestionOutcome::Failed, QuestionStatus::Failed),
            (QuestionOutcome::Cancelled, QuestionStatus::Cancelled),
        ] {
            let mut queue = QuestionQueue::default();
            queue.enqueue("first".into(), "First question".into());
            queue.enqueue("second".into(), "Second question".into());
            let first = queue.start_next().expect("first question starts");
            let request_id = first.request_id.as_deref().unwrap();
            assert!(queue.finish(request_id, outcome));
            assert_eq!(queue.questions().next().unwrap().status, status);

            let second = queue.start_next().expect("next question starts");
            assert_eq!(second.question_id, "second");
            assert!(queue.finish(
                second.request_id.as_deref().unwrap(),
                QuestionOutcome::Answered
            ));
            assert!(queue.start_next().is_none());

            let retry = queue
                .start_question("first", uuid::Uuid::new_v4().to_string())
                .expect("manual retry starts");
            assert_ne!(retry.request_id, first.request_id);
            assert!(!queue.finish(request_id, QuestionOutcome::Answered));
            assert_eq!(
                queue.questions().next().unwrap().status,
                QuestionStatus::Generating
            );
            assert!(queue.finish(
                retry.request_id.as_deref().unwrap(),
                QuestionOutcome::Answered
            ));
            assert_eq!(
                queue.questions().next().unwrap().status,
                QuestionStatus::Answered
            );
        }
    }
}
