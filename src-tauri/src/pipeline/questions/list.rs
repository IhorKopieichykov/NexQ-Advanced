//! The questions of one meeting and the order they are answered in. Plain data
//! and rules: nothing here knows about the windows or the main model.
//!
//! - A question goes by the sentence it was heard in, so a sentence judged
//!   again never becomes a second question.
//! - A sentence the classifier failed on counts as a question until a later
//!   look says "no".
//! - A sentence that is the rest of the one before makes one question with it,
//!   which takes the place of the piece. The words are the ones that were heard.
//! - A sentence that goes on after its "yes" takes its question along.
//! - A question whose answer has started is never taken away, and what is shown
//!   of it changes only when it waits for another answer or one starts.
//! - Words that came after its answer had started bring it back to the queue,
//!   once the classifier says "yes" to the longer sentence.

use std::collections::{HashMap, VecDeque};

use crate::intelligence::interview::{Category, EarlierAnswer};

use super::queue::{Classified, Verdict};
use super::sentences::{normalized, went_on, Sentence};

/// How many earlier answers go along with a question.
const EARLIER_ANSWERS: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Progress {
    /// No answer was started.
    Open,
    /// By the answer of this request; an older one may still be ending.
    Answering(String),
    /// An answer ended, however it went.
    Done,
}

/// A sentence of a question, as it reads by now.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Piece {
    sentence: u64,
    text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeardQuestion {
    pub id: String,
    /// What is shown, and what the last answer was asked.
    pub text: String,
    /// When the sentence was ready (epoch ms).
    pub asked_ms: u64,
    /// The user put it in the queue, not the classifier.
    pub by_user: bool,
    /// `None` when the classifier could not tell.
    pub category: Option<Category>,
    /// The sentences it was heard in, in order: usually one.
    pieces: Vec<Piece>,
    /// The classifier failed: nobody knows whether it is a question.
    unsure: bool,
    progress: Progress,
    /// The last whole answer to it.
    answer: Option<String>,
}

impl HeardQuestion {
    /// What an answer starting now is asked.
    pub fn newest(&self) -> String {
        let last = self.pieces.len().saturating_sub(1);
        let texts = self.pieces.iter().enumerate().map(|(index, piece)| {
            if index == last {
                piece.text.as_str()
            } else {
                // The recognizer's period in the middle of the sentence.
                piece.text.trim_end_matches(['.', '…', ',', ' '])
            }
        });
        texts.collect::<Vec<_>>().join(" ")
    }
}

/// What an answer is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asking {
    pub text: String,
    pub category: Option<Category>,
    /// The last answers to questions of the same category, oldest first.
    pub earlier: Vec<EarlierAnswer>,
}

/// Where the words added to a question's sentence went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Growth {
    /// Into the question.
    Taken,
    /// Its answer had started: the sentence is worth another look when they are
    /// more than a correction.
    Late,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Revision {
    /// The text on show changed.
    pub shown: bool,
    pub growth: Option<Growth>,
    /// An answer started on noticeably fewer words, and no question has them.
    pub judge_again: bool,
}

#[derive(Default)]
pub struct Questions {
    /// Oldest first.
    all: Vec<HeardQuestion>,
    /// Ids waiting for an automatic answer, the next one first.
    waiting: VecDeque<String>,
    /// The newest text of the sentences that changed, by sentence id. A verdict
    /// may be older, and may come after the change.
    heard: HashMap<u64, String>,
}

impl Questions {
    /// Take in what the classifier said about a sentence; whether anything
    /// changed. With `queue` a new question waits for an answer.
    pub fn take(&mut self, classified: Classified, queue: bool) -> bool {
        let sentence = classified.sentence;
        let id = question_id(sentence.id);
        let (category, unsure) = match classified.verdict {
            Verdict::Answer(category) => (category, false),
            Verdict::Failed(_) => (None, true),
            Verdict::Skip => return self.withdraw(&id),
        };
        let asked_ms = sentence.ready_at_ms;
        let known = self.all.iter().position(|question| question.id == id);
        let part_of_another = || {
            let holds = |piece: &Piece| piece.sentence == sentence.id;
            self.all.iter().any(|question| question.pieces.iter().any(holds))
        };
        if known.is_none() && part_of_another() {
            log::info!("Question {id}: not added, it is already part of another question");
            return false;
        }
        let pieces = classified.pieces.iter().chain([&sentence]);
        let pieces = pieces.map(|piece| Piece {
            sentence: piece.id,
            text: self.heard.get(&piece.id).unwrap_or(&piece.text).clone(),
        });
        let mut question = HeardQuestion {
            id: id.clone(),
            text: String::new(),
            asked_ms,
            by_user: false,
            category,
            pieces: pieces.collect(),
            unsure,
            progress: Progress::Open,
            answer: None,
        };
        question.text = question.newest();
        let started = known.map(|at| &self.all[at]).filter(|known| known.progress != Progress::Open);
        let again = started.is_some();
        if let Some(started) = started {
            // Without Auto-Answer the longer question is the user's to ask.
            if !queue || !went_on(&started.text, &question.text) {
                log::info!("Question {id}: stays as it is, its answer has started and nothing noticeable was added (or Auto-Answer is off)");
                return false;
            }
            // It has an answer: a later "no" must not take it away.
            question.unsure = false;
            question.category = question.category.or(started.category);
        }
        match known {
            Some(at) => self.all[at] = question,
            None => self.all.push(question),
        }
        let took_place = self.replace_pieces(&id);
        if queue && (known.is_none() || again) && !took_place {
            self.waiting.push_back(id.clone());
        }
        if let Some(question) = self.get(&id) {
            let how = match (known, again) {
                (None, _) => "added",
                (Some(_), true) => "asked again, it went on after its answer had started",
                (Some(_), false) => "changed",
            };
            let pieces: Vec<String> = question.pieces.iter().map(|piece| piece.sentence.to_string()).collect();
            log::info!(
                "Question {id} {how}: category {:?}{}, sentences {}, {} | waiting now: {:?}",
                question.category,
                if question.unsure { " (the classifier failed)" } else { "" },
                pieces.join("+"),
                if took_place { "in the place of its first piece" } else if queue { "at the end of the queue" } else { "Auto-Answer is off" },
                self.waiting
            );
            log::debug!("Question {id} text: {}", question.text);
        }
        true
    }

    /// A sentence of a question, or one that may yet be, changed.
    pub fn revise(&mut self, sentence: &Sentence) -> Revision {
        self.heard.insert(sentence.id, sentence.text.clone());
        let mut revision = Revision::default();
        let id = question_id(sentence.id);
        for question in &mut self.all {
            let mut pieces = question.pieces.iter_mut();
            let Some(piece) = pieces.find(|piece| piece.sentence == sentence.id) else {
                continue;
            };
            let grew = normalized(&sentence.text).count() > normalized(&piece.text).count();
            piece.text = sentence.text.clone();
            let open = question.progress == Progress::Open;
            if open {
                let newest = question.newest();
                revision.shown |= question.text != newest;
                question.text = newest;
            } else if question.id == id {
                revision.judge_again = went_on(&question.text, &question.newest());
            }
            // The words are not lost when any question took them.
            if grew && revision.growth != Some(Growth::Taken) {
                revision.growth = Some(if open { Growth::Taken } else { Growth::Late });
            }
        }
        let another = |question: &HeardQuestion| {
            question.id != id && question.pieces.iter().any(|piece| piece.sentence == sentence.id)
        };
        revision.judge_again &= !self.all.iter().any(another);
        revision
    }

    /// A "no" takes back a question that is only one because the classifier failed.
    fn withdraw(&mut self, id: &str) -> bool {
        let taken_back = |question: &HeardQuestion| {
            question.id == id && question.unsure && question.progress == Progress::Open
        };
        if !self.all.iter().any(taken_back) {
            return false;
        }
        log::info!("Question {id} withdrawn: a later look says it is none");
        self.remove(id);
        true
    }

    /// Drop the questions that are only pieces of the question `id`. Whether it
    /// now waits in the place of one of them.
    fn replace_pieces(&mut self, id: &str) -> bool {
        let Some(whole) = self.get(id) else {
            return false;
        };
        let pieces: Vec<String> = whole
            .pieces
            .iter()
            .map(|piece| question_id(piece.sentence))
            .filter(|piece| piece != id)
            .filter(|piece| self.get(piece).is_some_and(|q| q.progress == Progress::Open))
            .collect();
        let mut waits = self.waiting.iter().any(|waiting| waiting == id);
        for piece in pieces {
            if let Some(place) = self.waiting.iter().position(|waiting| *waiting == piece) {
                if !waits {
                    self.waiting[place] = id.to_string();
                    waits = true;
                }
            }
            log::info!("Question {piece} replaced: it is a part of question {id}");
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
        let mut questions = self.all.iter_mut();
        let known = questions.find(|question| question.id == id && !matches!(question.progress, Progress::Answering(_)));
        if let Some(question) = known.filter(|_| !waits) {
            question.by_user = true;
            self.waiting.push_back(id.to_string());
        }
    }

    /// The question no longer waits; it stays on the list.
    pub fn unqueue(&mut self, id: &str) {
        self.waiting.retain(|waiting| waiting != id);
    }

    /// The next waiting question; its answer starts now, as `request_id`.
    pub fn start_next(&mut self, request_id: &str) -> Option<HeardQuestion> {
        let id = self.waiting.front()?.clone();
        self.start(&id, request_id)
    }

    /// The answer to this question starts now, as `request_id`.
    pub fn start(&mut self, id: &str, request_id: &str) -> Option<HeardQuestion> {
        self.unqueue(id);
        let question = self.all.iter_mut().find(|question| question.id == id)?;
        question.progress = Progress::Answering(request_id.into());
        question.text = question.newest();
        Some(question.clone())
    }

    /// This answer ended, however it went. `answer` is there when it is whole.
    /// A question that went on meanwhile belongs to its next answer, waiting or
    /// started, and this one changes nothing.
    pub fn finish(&mut self, request_id: &str, answer: Option<String>) {
        let mut questions = self.all.iter_mut();
        let answered = questions.find(|question| matches!(&question.progress, Progress::Answering(by) if by == request_id));
        if let Some(question) = answered {
            question.progress = Progress::Done;
            question.answer = answer.or(question.answer.take());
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

    /// What an answer to this question starting now is asked.
    pub fn asking(&self, id: &str) -> Option<Asking> {
        let question = self.get(id)?;
        Some(Asking {
            text: question.newest(),
            category: question.category,
            earlier: self.earlier_answers(question),
        })
    }

    fn earlier_answers(&self, to: &HeardQuestion) -> Vec<EarlierAnswer> {
        let same_kind = |question: &&HeardQuestion| {
            question.id != to.id && question.category.is_some() && question.category == to.category
        };
        let answers = self.all.iter().rev().filter(same_kind).filter_map(|question| {
            Some(EarlierAnswer {
                question: question.text.clone(),
                answer: question.answer.clone()?,
            })
        });
        let mut answers: Vec<EarlierAnswer> = answers.take(EARLIER_ANSWERS).collect();
        answers.reverse();
        answers
    }

    /// Ids waiting for an automatic answer, the next one first.
    pub fn waiting(&self) -> impl Iterator<Item = &str> {
        self.waiting.iter().map(String::as_str)
    }
}

pub(crate) fn question_id(sentence: u64) -> String {
    format!("s{sentence}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::questions::queue::ClassifyError;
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
                spoken_ms: None,
            },
            pieces: Vec::new(),
            context: String::new(),
            verdict,
        }
    }

    fn yes(id: u64, said: &str) -> Classified {
        classified(id, said, Verdict::Answer(Some(Category::TechnicalKnowledge)))
    }

    /// A "yes" to the rest of the sentences `before`.
    fn rest(id: u64, said: &str, before: &[(u64, &str)]) -> Classified {
        Classified {
            pieces: before.iter().map(|&(id, said)| sentence(id, said)).collect(),
            ..yes(id, said)
        }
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

    /// The answer to the question "s1" has the request "r1".
    fn start_next(questions: &mut Questions) -> Option<HeardQuestion> {
        let request_id = questions.waiting().next()?.replace('s', "r");
        questions.start_next(&request_id)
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

        assert_eq!(start_next(&mut questions).unwrap().id, "s1");
        assert_eq!(start_next(&mut questions).unwrap().id, "s3");
        assert!(start_next(&mut questions).is_none());
    }

    #[test]
    fn a_question_that_is_not_queued_is_the_users_to_queue() {
        let mut questions = Questions::default();
        questions.take(yes(1, "Why Rust?"), false);
        assert!(start_next(&mut questions).is_none());
        questions.queue("s1");
        questions.queue("s1");
        questions.queue("unknown");
        assert_eq!(waiting(&questions), ["s1"]);

        // Not while it is answered; again once that ended.
        questions.start("s1", "r1");
        questions.queue("s1");
        assert!(waiting(&questions).is_empty());
        questions.finish("r1", None);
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
        start_next(&mut questions);
        assert!(!questions.take(no(1, "So we are ten."), true));
        assert!(!questions.take(yes(1, "So we are ten."), true));
        questions.finish("r1", None);
        assert!(!questions.take(no(1, "So we are ten."), true));
        assert_eq!(texts(&questions), ["So we are"]);
    }

    #[test]
    fn the_whole_question_takes_the_place_of_its_waiting_piece() {
        let mut questions = Questions::default();
        questions.take(yes(1, "How would you test a service."), true);
        questions.take(yes(2, "Why Rust?"), true);
        questions.take(rest(3, "With many dependencies?", &[(1, "How would you test a service.")]), true);
        assert_eq!(texts(&questions), ["Why Rust?", "How would you test a service With many dependencies?"]);
        assert_eq!(waiting(&questions), ["s3", "s2"]);
    }

    #[test]
    fn a_piece_being_answered_stays_and_the_whole_question_is_answered_too() {
        let mut questions = Questions::default();
        questions.take(yes(1, "How would you test."), true);
        start_next(&mut questions);
        questions.take(rest(2, "A service?", &[(1, "How would you test.")]), true);
        assert_eq!(texts(&questions), ["How would you test.", "How would you test A service?"]);
        assert_eq!(waiting(&questions), ["s2"]);
    }

    #[test]
    fn a_piece_nobody_took_for_a_question_still_gives_its_words() {
        let mut questions = Questions::default();
        questions.take(no(1, "In your last project."), true);
        questions.take(rest(2, "What was hard?", &[(1, "In your last project.")]), true);
        assert_eq!(texts(&questions), ["In your last project What was hard?"]);
        assert_eq!(waiting(&questions), ["s2"]);
    }

    #[test]
    fn a_piece_nobody_queued_gives_way_too() {
        let mut questions = Questions::default();
        questions.take(yes(1, "How would you test."), false);
        questions.take(rest(2, "A service?", &[(1, "How would you test.")]), false);
        assert_eq!(texts(&questions), ["How would you test A service?"]);
        assert!(waiting(&questions).is_empty());

        // Auto-Answer is on again: the whole question waits although its piece did not.
        questions.take(yes(3, "Why."), false);
        questions.take(rest(4, "Rust?", &[(3, "Why.")]), true);
        assert_eq!(waiting(&questions), ["s4"]);
    }

    #[test]
    fn several_pieces_become_one_waiting_question() {
        let mut questions = Questions::default();
        questions.take(yes(1, "How would."), true);
        questions.take(rest(2, "You test.", &[(1, "How would.")]), true);
        questions.take(rest(3, "A service?", &[(1, "How would."), (2, "You test.")]), true);
        assert_eq!(waiting(&questions), ["s3"]);
        assert_eq!(texts(&questions), ["How would You test A service?"]);
    }

    /// A wrong join loses nothing: both questions are asked together.
    #[test]
    fn a_question_taken_for_a_piece_keeps_its_question_mark() {
        let mut questions = Questions::default();
        questions.take(yes(1, "What is a mutex?"), true);
        questions.take(rest(2, "Why Rust?", &[(1, "What is a mutex?")]), true);
        assert_eq!(texts(&questions), ["What is a mutex? Why Rust?"]);
    }

    #[test]
    fn a_whole_question_goes_on_with_each_of_its_pieces() {
        let mut questions = Questions::default();
        questions.take(yes(1, "How would you."), true);
        questions.take(rest(2, "A service?", &[(1, "How would you.")]), true);
        let revision = questions.revise(&sentence(1, "How would you test."));
        assert_eq!(revision, Revision { shown: true, growth: Some(Growth::Taken), judge_again: false });
        questions.revise(&sentence(2, "A service with a database?"));
        assert_eq!(texts(&questions), ["How would you test A service with a database?"]);

        // The piece is judged once more: it is in the whole question already.
        assert!(!questions.take(yes(1, "How would you test."), true));
        assert_eq!(waiting(&questions), ["s2"]);
    }

    #[test]
    fn a_question_brings_the_last_answers_of_its_own_kind() {
        let design = |id, said| classified(id, said, Verdict::Answer(Some(Category::SystemDesign)));
        let mut questions = Questions::default();
        for id in 1..=7 {
            questions.take(design(id, "Which tables?"), true);
            start_next(&mut questions);
            questions.finish(&format!("r{id}"), (id != 6).then(|| format!("answer {id}")));
        }
        questions.take(yes(8, "What is ACID?"), true);
        questions.start("s8", "r8");
        questions.finish("r8", Some("Four rules.".into()));
        questions.take(design(9, "Why?"), true);

        let answers = |id: &str| -> Vec<String> {
            questions.asking(id).unwrap().earlier.into_iter().map(|earlier| earlier.answer).collect()
        };
        // Not the one that was stopped, and not another kind's.
        assert_eq!(answers("s9"), ["answer 2", "answer 3", "answer 4", "answer 5", "answer 7"]);
        // Asked again: its own answer does not count.
        assert_eq!(answers("s7"), ["answer 1", "answer 2", "answer 3", "answer 4", "answer 5"]);
        assert!(answers("s8").is_empty());
    }

    #[test]
    fn questions_without_a_category_have_nothing_in_common() {
        let mut questions = Questions::default();
        questions.take(failed(1, "Why?"), true);
        start_next(&mut questions);
        questions.finish("r1", Some("Because.".into()));
        questions.take(failed(2, "How?"), true);
        assert!(questions.asking("s2").unwrap().earlier.is_empty());
    }

    #[test]
    fn a_question_has_the_category_of_its_last_verdict() {
        let mut questions = Questions::default();
        questions.take(failed(1, "How do"), true);
        assert_eq!(questions.latest().unwrap().category, None);
        questions.take(yes(1, "How do you test?"), true);
        assert_eq!(questions.latest().unwrap().category, Some(Category::TechnicalKnowledge));
    }

    #[test]
    fn a_waiting_question_goes_on_with_its_sentence() {
        let mut questions = Questions::default();
        questions.take(yes(1, "Would you store it?"), true);
        let revision = questions.revise(&sentence(1, "Would you store the price and the offer?"));
        assert_eq!(revision, Revision { shown: true, growth: Some(Growth::Taken), judge_again: false });
        assert_eq!(texts(&questions), ["Would you store the price and the offer?"]);

        let revision = questions.revise(&sentence(1, "Would you store the price and an offer?"));
        assert_eq!(revision, Revision { shown: true, growth: None, judge_again: false });
        assert_eq!(start_next(&mut questions).unwrap().text, "Would you store the price and an offer?");
    }

    #[test]
    fn a_question_that_went_on_after_its_answer_started_waits_once_more() {
        for ended in [false, true] {
            let mut questions = Questions::default();
            questions.take(yes(1, "16."), true);
            questions.take(yes(2, "Why Rust?"), true);
            start_next(&mut questions);
            if ended {
                questions.finish("r1", Some("Old.".into()));
            }
            let longer = "16 Why did you leave?";
            assert!(questions.revise(&sentence(1, longer)).judge_again);
            assert!(!questions.take(no(1, longer), true));
            assert_eq!(waiting(&questions), ["s2"]);

            assert!(questions.take(yes(1, longer), true));
            assert_eq!(texts(&questions), [longer, "Why Rust?"]);
            // The end of the first attempt leaves the next one alone.
            questions.finish("r1", Some("Old.".into()));
            assert_eq!(waiting(&questions), ["s2", "s1"]);
            assert!(questions.asking("s2").unwrap().earlier.is_empty());

            // From here on it is a waiting question like any other.
            let revision = questions.revise(&sentence(1, "16. Why did you leave your last job?"));
            assert_eq!(revision.growth, Some(Growth::Taken));
            assert!(!revision.judge_again);
            questions.take(yes(1, longer), true);
            assert_eq!(waiting(&questions), ["s2", "s1"]);
            questions.start("s1", "r1");
            assert!(!questions.take(yes(1, longer), true));
        }
    }

    #[test]
    fn a_correction_after_the_answer_started_changes_nothing() {
        let mut questions = Questions::default();
        questions.take(yes(1, "What did you do at Soft Blues."), true);
        start_next(&mut questions);
        assert!(!questions.revise(&sentence(1, "What did you do at SoftBlues?")).judge_again);
        assert!(!questions.take(yes(1, "What did you do at SoftBlues?"), true));
        assert!(waiting(&questions).is_empty());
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
        start_next(&mut questions);
        let revision = questions.revise(&sentence(1, "Would you store it in one table?"));
        assert_eq!(revision, Revision { shown: false, growth: Some(Growth::Late), judge_again: true });
        assert_eq!(texts(&questions), ["Would you store it?"]);
        questions.finish("r1", None);
        assert_eq!(texts(&questions), ["Would you store it?"]);
        assert_eq!(questions.start("s1", "r1").unwrap().text, "Would you store it in one table?");
        assert_eq!(texts(&questions), ["Would you store it in one table?"]);
    }

    #[test]
    fn an_older_answer_ending_late_leaves_the_newer_one_to_its_question() {
        let mut questions = Questions::default();
        questions.take(yes(1, "Would you store it?"), true);
        questions.start("s1", "old");
        questions.take(yes(1, "Would you store it in one table?"), true);
        questions.start("s1", "new");
        questions.finish("old", Some("No.".into()));
        // Still being answered: not queued again, and the older words are no answer to it.
        questions.queue("s1");
        assert!(waiting(&questions).is_empty());
        questions.take(yes(2, "And then?"), true);
        assert!(questions.asking("s2").unwrap().earlier.is_empty());

        questions.finish("new", Some("Two tables.".into()));
        assert_eq!(questions.asking("s2").unwrap().earlier[0].answer, "Two tables.");
    }
}
