//! The questions of one meeting and the order they are answered in. Plain data
//! and rules: nothing here knows about the windows or the main model.
//!
//! - A question goes by the sentence it was heard in, so a sentence judged
//!   again never becomes a second question.
//! - A sentence the classifier failed on counts as a question until a later
//!   look says "no".
//! - A piece of a question gives way to the whole one only when the whole one
//!   has all its words: the model may name the wrong piece or lose words.
//! - A sentence that goes on after its "yes" takes its question along, unless
//!   the classifier had rewritten it.
//! - A question whose answer has started is never taken away, and what is shown
//!   of it changes only when another answer starts.

use std::collections::{HashMap, HashSet, VecDeque};

use super::queue::{Classified, Question, Verdict};
use super::sentences::{normalized, same_words, Sentence};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Progress {
    /// No answer was started.
    Open,
    Answering,
    /// An answer ended, however it went.
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeardQuestion {
    pub id: String,
    /// What is shown, and what the last answer was asked.
    pub text: String,
    /// The sentence as it was heard, before the classifier completed it.
    pub said: String,
    /// When the sentence was ready (epoch ms).
    pub asked_ms: u64,
    /// The classifier failed: nobody knows whether it is a question.
    unsure: bool,
    progress: Progress,
    /// The classifier worded `text` itself.
    rewritten: bool,
}

impl HeardQuestion {
    /// What an answer starting now is asked.
    pub fn newest(&self) -> &str {
        if self.rewritten {
            &self.text
        } else {
            &self.said
        }
    }
}

/// Where the words added to a question's sentence went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Growth {
    /// Into the question.
    Taken,
    /// Its answer had started: they wait for the next one.
    Late,
    /// Nowhere: the classifier had rewritten it.
    Left,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Revision {
    /// The text on show changed.
    pub shown: bool,
    pub growth: Option<Growth>,
}

#[derive(Default)]
pub struct Questions {
    /// Oldest first.
    all: Vec<HeardQuestion>,
    /// Ids waiting for an automatic answer, the next one first.
    waiting: VecDeque<String>,
    /// The newest text of the sentences that changed, by question id. A verdict
    /// may be older, and may come after the change.
    heard: HashMap<String, String>,
}

impl Questions {
    /// Take in what the classifier said about a sentence; whether anything
    /// changed. With `queue` a new question waits for an answer.
    pub fn take(&mut self, classified: Classified, queue: bool) -> bool {
        let sentence = classified.sentence;
        let id = format!("s{}", sentence.id);
        let (question, replaces, unsure) = match classified.verdict {
            Verdict::Answer(judgement) => (judgement.question, judgement.replaces, false),
            Verdict::Failed(_) => (sentence.text.clone(), Vec::new(), true),
            Verdict::Skip => return self.withdraw(&id),
        };
        let rewritten = !same_words(&question, &sentence.text);
        let said = self.heard.get(&id).cloned().unwrap_or(sentence.text);
        let text = if rewritten { question } else { said.clone() };
        if let Some(known) = self.all.iter_mut().find(|question| question.id == id) {
            if known.progress != Progress::Open {
                return false;
            }
            known.text = text;
            known.said = said;
            known.unsure = unsure;
            known.rewritten = rewritten;
            self.replace(&replaces, &id);
            return true;
        }
        self.all.push(HeardQuestion {
            id: id.clone(),
            text,
            said,
            asked_ms: sentence.ready_at_ms,
            unsure,
            progress: Progress::Open,
            rewritten,
        });
        let took_place = self.replace(&replaces, &id);
        if queue && !took_place {
            self.waiting.push_back(id);
        }
        true
    }

    /// The sentence a question was heard in, or may yet be, changed.
    pub fn revise(&mut self, sentence: &Sentence) -> Revision {
        let id = format!("s{}", sentence.id);
        self.heard.insert(id.clone(), sentence.text.clone());
        let Some(question) = self.all.iter_mut().find(|question| question.id == id) else {
            return Revision::default();
        };
        let grew = normalized(&sentence.text).count() > normalized(&question.said).count();
        question.said = sentence.text.clone();
        let open = question.progress == Progress::Open;
        let shown = open && !question.rewritten && question.text != question.said;
        if shown {
            question.text = question.said.clone();
        }
        let growth = grew.then_some(if question.rewritten {
            Growth::Left
        } else if open {
            Growth::Taken
        } else {
            Growth::Late
        });
        Revision { shown, growth }
    }

    /// A "no" takes back a question that is only one because the classifier failed.
    fn withdraw(&mut self, id: &str) -> bool {
        let taken_back = |question: &HeardQuestion| {
            question.id == id && question.unsure && question.progress == Progress::Open
        };
        if !self.all.iter().any(taken_back) {
            return false;
        }
        self.remove(id);
        true
    }

    /// Drop the `pieces` the question `id` holds completely. Whether it now
    /// waits in the place of one of them.
    fn replace(&mut self, pieces: &[String], id: &str) -> bool {
        let Some(whole) = self.get(id) else {
            return false;
        };
        let words: HashSet<String> = normalized(&whole.text).collect();
        let held: Vec<String> = self
            .all
            .iter()
            .filter(|piece| piece.id != id && pieces.contains(&piece.id))
            .filter(|piece| piece.progress == Progress::Open)
            .filter(|piece| normalized(&piece.text).all(|word| words.contains(&word)))
            .map(|piece| piece.id.clone())
            .collect();
        let mut waits = self.waiting.iter().any(|waiting| waiting == id);
        for piece in held {
            if let Some(place) = self.waiting.iter().position(|waiting| *waiting == piece) {
                if !waits {
                    self.waiting[place] = id.to_string();
                    waits = true;
                }
            }
            self.remove(&piece);
        }
        waits
    }

    fn remove(&mut self, id: &str) {
        self.all.retain(|question| question.id != id);
        self.unqueue(id);
    }

    /// The user wants this question answered in its turn, after the others.
    /// One waiting or being answered stays as it is.
    pub fn queue(&mut self, id: &str) {
        let waits = self.waiting.iter().any(|waiting| waiting == id);
        let known = self
            .get(id)
            .is_some_and(|question| question.progress != Progress::Answering);
        if known && !waits {
            self.waiting.push_back(id.to_string());
        }
    }

    /// The question no longer waits; it stays on the list.
    pub fn unqueue(&mut self, id: &str) {
        self.waiting.retain(|waiting| waiting != id);
    }

    /// The next waiting question; its answer starts now.
    pub fn start_next(&mut self) -> Option<HeardQuestion> {
        let id = self.waiting.front()?.clone();
        self.start(&id)
    }

    /// The answer to this question starts now.
    pub fn start(&mut self, id: &str) -> Option<HeardQuestion> {
        self.unqueue(id);
        let question = self.all.iter_mut().find(|question| question.id == id)?;
        question.progress = Progress::Answering;
        question.text = question.newest().to_string();
        Some(question.clone())
    }

    /// The answer to this question ended, however it went.
    pub fn finish(&mut self, id: &str) {
        if let Some(question) = self.all.iter_mut().find(|question| question.id == id) {
            question.progress = Progress::Done;
        }
    }

    pub fn get(&self, id: &str) -> Option<&HeardQuestion> {
        self.all.iter().find(|question| question.id == id)
    }

    /// Oldest first.
    pub fn all(&self) -> &[HeardQuestion] {
        &self.all
    }

    pub fn latest(&self) -> Option<&HeardQuestion> {
        self.all.last()
    }

    /// Ids waiting for an automatic answer, the next one first.
    pub fn waiting(&self) -> impl Iterator<Item = &str> {
        self.waiting.iter().map(String::as_str)
    }

    /// What a new sentence may belong to: the questions without a finished
    /// answer, for the classifier.
    pub fn unanswered(&self) -> Vec<Question> {
        self.all
            .iter()
            .filter(|question| question.progress != Progress::Done)
            .map(|question| Question {
                id: question.id.clone(),
                text: question.newest().to_string(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::questions::queue::{ClassifyError, Judgement};
    use crate::pipeline::questions::sentences::Sentence;
    use crate::pipeline::side::Party;

    fn classified(id: u64, said: &str, verdict: Verdict) -> Classified {
        Classified {
            sentence: Sentence {
                id,
                party: Party::Them,
                turn_id: id,
                text: said.into(),
                span: 0..said.len(),
                turn_start_ms: 0,
                ready_at_ms: id * 1_000,
            },
            context: String::new(),
            verdict,
        }
    }

    fn yes(id: u64, said: &str) -> Classified {
        whole(id, said, said, &[])
    }

    /// A "yes" that completes the sentence and names the pieces it replaces.
    fn whole(id: u64, said: &str, question: &str, replaces: &[&str]) -> Classified {
        let judgement = Judgement {
            question: question.into(),
            replaces: replaces.iter().map(|id| id.to_string()).collect(),
        };
        classified(id, said, Verdict::Answer(judgement))
    }

    fn failed(id: u64, said: &str) -> Classified {
        classified(id, said, Verdict::Failed(ClassifyError::Timeout))
    }

    fn no(id: u64, said: &str) -> Classified {
        classified(id, said, Verdict::Skip)
    }

    fn sentence(id: u64, said: &str) -> Sentence {
        no(id, said).sentence
    }

    fn texts(questions: &Questions) -> Vec<&str> {
        questions.all().iter().map(|q| q.text.as_str()).collect()
    }

    fn waiting(questions: &Questions) -> Vec<&str> {
        questions.waiting().collect()
    }

    #[test]
    fn questions_wait_in_the_order_they_were_asked() {
        let mut questions = Questions::default();
        assert!(questions.take(yes(1, "Why Rust?"), true));
        assert!(!questions.take(no(2, "I see."), true));
        assert!(questions.take(yes(3, "Why Rust?"), true));
        assert_eq!(waiting(&questions), ["s1", "s3"]);
        assert_eq!(questions.latest().unwrap().asked_ms, 3_000);

        assert_eq!(questions.start_next().unwrap().id, "s1");
        assert_eq!(questions.start_next().unwrap().id, "s3");
        assert!(questions.start_next().is_none());
    }

    #[test]
    fn a_question_that_is_not_queued_is_the_users_to_queue() {
        let mut questions = Questions::default();
        questions.take(yes(1, "Why Rust?"), false);
        assert!(questions.start_next().is_none());
        questions.queue("s1");
        questions.queue("s1");
        questions.queue("unknown");
        assert_eq!(waiting(&questions), ["s1"]);

        // Not while it is answered; again once that ended.
        questions.start("s1");
        questions.queue("s1");
        assert!(waiting(&questions).is_empty());
        questions.finish("s1");
        questions.queue("s1");
        assert_eq!(waiting(&questions), ["s1"]);
    }

    #[test]
    fn a_question_the_user_took_out_does_not_come_back_by_itself() {
        let mut questions = Questions::default();
        questions.take(failed(1, "Why did"), true);
        questions.unqueue("s1");
        questions.take(yes(1, "Why did you leave?"), true);
        assert!(waiting(&questions).is_empty());
        assert_eq!(texts(&questions), ["Why did you leave?"]);
    }

    #[test]
    fn a_failed_sentence_is_a_question_until_a_later_no() {
        let mut questions = Questions::default();
        questions.take(failed(1, "So we are"), true);
        assert_eq!(waiting(&questions), ["s1"]);
        assert!(questions.take(no(1, "So we are a team of ten."), true));
        assert!(texts(&questions).is_empty() && waiting(&questions).is_empty());

        // A later "yes" updates it, and then a "no" no longer counts.
        questions.take(failed(2, "How do"), true);
        questions.take(yes(2, "How do you test?"), true);
        assert!(!questions.take(no(2, "How do you test?"), true));
        assert_eq!(texts(&questions), ["How do you test?"]);
        assert_eq!(waiting(&questions), ["s2"]);
    }

    #[test]
    fn a_question_whose_answer_started_stays_as_it_is() {
        let mut questions = Questions::default();
        questions.take(failed(1, "So we are"), true);
        questions.start_next();
        assert!(!questions.take(no(1, "So we are ten."), true));
        assert!(!questions.take(yes(1, "So we are ten, right?"), true));
        questions.finish("s1");
        assert!(!questions.take(no(1, "So we are ten."), true));
        assert_eq!(texts(&questions), ["So we are"]);
    }

    #[test]
    fn the_whole_question_takes_the_place_of_its_waiting_piece() {
        let mut questions = Questions::default();
        questions.take(yes(1, "How would you test a service."), true);
        questions.take(yes(2, "Why Rust?"), true);
        let full = "How would you test a service with many dependencies?";
        questions.take(whole(3, "With many dependencies?", full, &["s1"]), true);
        assert_eq!(texts(&questions), ["Why Rust?", full]);
        assert_eq!(waiting(&questions), ["s3", "s2"]);
        assert_eq!(questions.get("s3").unwrap().said, "With many dependencies?");
    }

    #[test]
    fn a_piece_whose_words_were_lost_stays_beside_the_new_question() {
        let mut questions = Questions::default();
        questions.take(yes(1, "Які патерни ви використовували."), true);
        let rest = "У своєму останньому проєкті?";
        questions.take(whole(2, rest, rest, &["s1"]), true);
        assert_eq!(waiting(&questions), ["s1", "s2"]);
    }

    #[test]
    fn a_piece_being_answered_stays_and_the_whole_question_is_answered_too() {
        let mut questions = Questions::default();
        questions.take(yes(1, "How would you test."), true);
        questions.start_next();
        assert_eq!(questions.unanswered().len(), 1);
        questions.take(
            whole(2, "A service?", "How would you test a service?", &["s1"]),
            true,
        );
        assert_eq!(texts(&questions).len(), 2);
        assert_eq!(waiting(&questions), ["s2"]);
        questions.finish("s1");
        assert_eq!(questions.unanswered()[0].id, "s2");
    }

    #[test]
    fn a_piece_nobody_queued_gives_way_too() {
        let mut questions = Questions::default();
        questions.take(yes(1, "How would you test."), false);
        questions.take(
            whole(2, "A service?", "How would you test a service?", &["s1"]),
            false,
        );
        assert_eq!(texts(&questions), ["How would you test a service?"]);
        assert!(waiting(&questions).is_empty());

        // Auto-Answer is on again: the whole question waits although its piece did not.
        questions.take(yes(3, "Why."), false);
        questions.take(whole(4, "Rust?", "Why Rust?", &["s3"]), true);
        assert_eq!(waiting(&questions), ["s4"]);
    }

    #[test]
    fn several_pieces_become_one_waiting_question() {
        let mut questions = Questions::default();
        questions.take(yes(1, "How would."), true);
        questions.take(yes(2, "You test."), true);
        questions.take(
            whole(
                3,
                "A service?",
                "How would you test a service?",
                &["s1", "s2"],
            ),
            true,
        );
        assert_eq!(waiting(&questions), ["s3"]);
        assert_eq!(texts(&questions).len(), 1);
    }

    #[test]
    fn a_waiting_question_goes_on_with_its_sentence() {
        let mut questions = Questions::default();
        questions.take(yes(1, "Would you store it?"), true);
        let revision = questions.revise(&sentence(1, "Would you store the price and the offer?"));
        assert_eq!(revision, Revision { shown: true, growth: Some(Growth::Taken) });
        assert_eq!(texts(&questions), ["Would you store the price and the offer?"]);

        let revision = questions.revise(&sentence(1, "Would you store the price and an offer?"));
        assert_eq!(revision, Revision { shown: true, growth: None });
        assert_eq!(questions.start_next().unwrap().text, "Would you store the price and an offer?");
    }

    #[test]
    fn a_verdict_older_than_the_sentence_brings_no_old_text_back() {
        let mut questions = Questions::default();
        assert_eq!(questions.revise(&sentence(1, "Why Rust and not Go?")), Revision::default());
        questions.take(yes(1, "Why Rust?"), true);
        assert_eq!(texts(&questions), ["Why Rust and not Go?"]);
    }

    #[test]
    fn an_answered_question_changes_when_it_is_answered_again() {
        let mut questions = Questions::default();
        questions.take(yes(1, "Would you store it?"), true);
        questions.start_next();
        let revision = questions.revise(&sentence(1, "Would you store it in one table?"));
        assert_eq!(revision, Revision { shown: false, growth: Some(Growth::Late) });
        assert_eq!(texts(&questions), ["Would you store it?"]);
        assert_eq!(questions.unanswered()[0].text, "Would you store it in one table?");
        questions.finish("s1");
        assert_eq!(texts(&questions), ["Would you store it?"]);
        assert_eq!(questions.start("s1").unwrap().text, "Would you store it in one table?");
        assert_eq!(texts(&questions), ["Would you store it in one table?"]);
    }

    #[test]
    fn a_question_the_classifier_rewrote_keeps_its_words() {
        let mut questions = Questions::default();
        let full = "How would you test a service?";
        questions.take(whole(1, "A service?", full, &[]), true);
        let revision = questions.revise(&sentence(1, "A service with a database?"));
        assert_eq!(revision, Revision { shown: false, growth: Some(Growth::Left) });
        assert_eq!(questions.start_next().unwrap().text, full);
    }
}
