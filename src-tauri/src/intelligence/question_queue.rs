use std::collections::{HashSet, VecDeque};

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QueuedQuestion {
    pub question_id: String,
    pub text: String,
}

/// One meeting's questions waiting for an automatic answer, in the order they
/// were queued. A question leaves the queue when its answer starts; how that
/// answer went is not kept here.
#[derive(Default)]
pub struct QuestionQueue {
    waiting: VecDeque<QueuedQuestion>,
    seen: HashSet<String>,
}

impl QuestionQueue {
    /// A detected question. One already queued, answered or removed stays out.
    pub fn enqueue(&mut self, question_id: String, text: String) -> bool {
        if self.seen.contains(&question_id) {
            return false;
        }
        self.add(question_id, text)
    }

    /// A question the user queues, also after it was answered or removed.
    pub fn add(&mut self, question_id: String, text: String) -> bool {
        if self.waiting.iter().any(|q| q.question_id == question_id) {
            return false;
        }
        self.seen.insert(question_id.clone());
        self.waiting.push_back(QueuedQuestion { question_id, text });
        true
    }

    /// Take a question out without changing the order of the others. A repeated
    /// detection does not bring it back.
    pub fn remove(&mut self, question_id: &str) -> bool {
        self.seen.insert(question_id.to_owned());
        let before = self.waiting.len();
        self.waiting.retain(|q| q.question_id != question_id);
        self.waiting.len() < before
    }

    pub fn pop_next(&mut self) -> Option<QueuedQuestion> {
        self.waiting.pop_front()
    }

    pub fn questions(&self) -> impl Iterator<Item = &QueuedQuestion> {
        self.waiting.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(queue: &QuestionQueue) -> Vec<&str> {
        queue.questions().map(|q| q.question_id.as_str()).collect()
    }

    #[test]
    fn questions_leave_in_fifo_order() {
        let mut queue = QuestionQueue::default();
        assert!(queue.pop_next().is_none());
        queue.enqueue("first".into(), "What would you store?".into());
        queue.enqueue("second".into(), "How would you index it?".into());

        assert_eq!(queue.pop_next().unwrap().question_id, "first");
        assert_eq!(queue.pop_next().unwrap().question_id, "second");
        assert!(queue.pop_next().is_none());
    }

    #[test]
    fn question_ids_keep_identical_text_independent() {
        let mut queue = QuestionQueue::default();
        assert!(queue.enqueue("first".into(), "Why?".into()));
        assert!(queue.enqueue("second".into(), "Why?".into()));
        assert!(!queue.enqueue("first".into(), "Different text".into()));
        assert_eq!(ids(&queue), ["first", "second"]);
    }

    #[test]
    fn a_removed_question_returns_only_when_the_user_adds_it_at_the_end() {
        let mut queue = QuestionQueue::default();
        queue.enqueue("first".into(), "First question".into());
        queue.enqueue("second".into(), "Second question".into());

        assert!(queue.remove("first"));
        assert!(!queue.remove("first"));
        assert!(!queue.enqueue("first".into(), "First question".into()));
        assert!(queue.add("first".into(), "First question".into()));
        assert!(!queue.add("first".into(), "First question".into()));
        assert_eq!(ids(&queue), ["second", "first"]);
    }

    #[test]
    fn a_question_that_left_the_queue_is_not_detected_again() {
        let mut queue = QuestionQueue::default();
        queue.enqueue("first".into(), "First question".into());
        queue.pop_next();

        assert!(!queue.enqueue("first".into(), "First question".into()));
        assert!(queue.add("first".into(), "First question".into()));
    }
}
