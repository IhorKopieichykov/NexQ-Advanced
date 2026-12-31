//! What waits for an answer in one meeting, what is being answered, and what
//! comes next. Plain state: nothing here waits or talks to a model.
//!
//! - What the user asks for goes before the questions of the other side, in the
//!   order it was asked. It stops nothing that runs.
//! - The same thing asked again while it waits or runs changes nothing.
//! - An answer goes by its request: what one ends with never touches another,
//!   also when both are to the same question.

use std::collections::VecDeque;

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;

use crate::commands::intelligence_commands::AssistInput;
use crate::intelligence::action_config::GlobalDefaults;
use crate::pipeline::questions::list::{question_id, Asking, Questions};
use crate::pipeline::questions::queue::{Classified, Verdict};
use crate::pipeline::trace;
use crate::user_error::UserError;

/// The most an automatic answer may write.
const ANSWER_MAX_TOKENS: u64 = 512;

pub(super) type Completion = oneshot::Sender<Result<(), UserError>>;

/// What the user chose in Settings. A change applies at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AnswerSettings {
    /// New questions wait for an answer, and get it.
    pub auto_answer: bool,
    pub at_once: usize,
}

impl From<&GlobalDefaults> for AnswerSettings {
    fn from(defaults: &GlobalDefaults) -> Self {
        Self { auto_answer: defaults.auto_answer(), at_once: defaults.answers_at_once() }
    }
}

/// What an answer is about, to tell the same request from another one.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Subject {
    /// A question of the meeting.
    Question(String),
    Action {
        mode: String,
        words: Option<String>,
        lines: Option<Vec<String>>,
        /// The part of the talk the user picked, by its name.
        scope: Option<String>,
    },
    /// Never the same as another: two pictures are not compared.
    WithImages(String),
}

impl Subject {
    fn of(question_id: Option<&str>, request_id: &str, input: &AssistInput) -> Self {
        if input.images.as_ref().is_some_and(|images| !images.is_empty()) {
            return Self::WithImages(request_id.into());
        }
        match question_id {
            Some(id) => Self::Question(id.into()),
            None => Self::Action {
                mode: input.mode.clone(),
                words: input.custom_question.clone(),
                lines: input.selected_segment_ids.clone(),
                scope: input.scope.as_ref().map(|scope| scope.label.clone()),
            },
        }
    }
}

/// An answer on its way.
#[derive(Debug, Clone, Serialize)]
pub(super) struct ActiveAnswer {
    /// The question of the meeting it answers, if any.
    pub question_id: Option<String>,
    pub request_id: String,
    pub automatic: bool,
    #[serde(skip)]
    subject: Subject,
    /// For the log, see [`trace::answer_name`].
    #[serde(skip)]
    pub name: String,
    /// The most other answers that ran at the same time.
    #[serde(skip)]
    beside: usize,
}

/// What the user asked for and what has not started yet.
struct Asked {
    question_id: Option<String>,
    request_id: String,
    subject: Subject,
    name: String,
    input: AssistInput,
    completion: Completion,
}

pub(super) struct MeetingQueue {
    pub id: String,
    settings: AnswerSettings,
    pub questions: Questions,
    asked: VecDeque<Asked>,
    active: Vec<ActiveAnswer>,
    /// The classifier is not answering: every sentence counts as a question.
    pub classifier_down: bool,
}

#[derive(Clone, Serialize)]
struct ShownQuestion<'a> {
    id: &'a str,
    text: &'a str,
    asked_ms: u64,
}

/// One that waits: a question for its automatic answer, or what the user asked
/// for, which has a request already.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct Waiting<'a> {
    question_id: Option<&'a str>,
    request_id: Option<&'a str>,
    /// For the log.
    #[serde(skip)]
    name: &'a str,
}

/// Everything about the questions, so a window that opens late or misses one
/// change is right again with the next.
#[derive(Clone, Serialize)]
struct QueueSnapshot<'a> {
    meeting_id: &'a str,
    /// Oldest first.
    questions: Vec<ShownQuestion<'a>>,
    /// The next one first.
    waiting: Vec<Waiting<'a>>,
    /// In the order they started.
    active: &'a [ActiveAnswer],
    classifier_down: bool,
}

/// What `next` starts.
pub(super) struct Next {
    pub active: ActiveAnswer,
    pub input: AssistInput,
    /// Told when the answer ends; the user's click waits for it.
    pub completion: Option<Completion>,
    /// The user asked for the answer, not the classifier.
    pub by_hand: bool,
}

impl MeetingQueue {
    pub fn new(id: &str, settings: AnswerSettings) -> Self {
        Self {
            id: id.into(),
            settings,
            questions: Questions::default(),
            asked: VecDeque::new(),
            active: Vec::new(),
            classifier_down: false,
        }
    }

    /// Answers that run already go on, also when fewer may from now on.
    pub fn configure(&mut self, settings: AnswerSettings) {
        if self.settings == settings {
            return;
        }
        log::info!("Answers from now on: {settings:?} (before: {:?}), {}", self.settings, self.standing());
        self.settings = settings;
    }

    /// What runs and what waits, for the log.
    fn standing(&self) -> String {
        let running: Vec<&str> = self.active.iter().map(|active| active.name.as_str()).collect();
        let waiting: Vec<&str> = self.waiting().map(|waiting| waiting.name).collect();
        format!("running {running:?}, waiting {waiting:?}")
    }

    fn snapshot(&self) -> QueueSnapshot<'_> {
        let shown = self.questions.all().iter().map(|question| ShownQuestion {
            id: &question.id,
            text: &question.text,
            asked_ms: question.asked_ms,
        });
        QueueSnapshot {
            meeting_id: &self.id,
            questions: shown.collect(),
            waiting: self.waiting().collect(),
            active: &self.active,
            classifier_down: self.classifier_down,
        }
    }

    /// Tells the windows, and the log's summary how long the queue is.
    pub fn publish(&self, app: &AppHandle) {
        trace::gauge("answer queue", self.waiting().count());
        trace::gauge("answers at once", self.active.len());
        let _ = app.emit("live_question_queue", self.snapshot());
    }

    /// The next one first.
    pub fn waiting(&self) -> impl Iterator<Item = Waiting<'_>> {
        let asked = self.asked.iter().map(|asked| Waiting {
            question_id: asked.question_id.as_deref(),
            request_id: Some(&asked.request_id),
            name: &asked.name,
        });
        asked.chain(self.questions.waiting().map(|id| Waiting { question_id: Some(id), request_id: None, name: id }))
    }

    /// Whether another answer may start now.
    pub fn has_room(&self) -> bool {
        self.active.len() < self.settings.at_once
    }

    /// The user asks for an answer. False: it is on its way already.
    pub fn ask(&mut self, question_id: Option<String>, mut input: AssistInput, completion: Completion) -> bool {
        let request_id = input.request_id.get_or_insert_with(|| uuid::Uuid::new_v4().to_string()).clone();
        let subject = Subject::of(question_id.as_deref(), &request_id, &input);
        let name = trace::answer_name(question_id.as_deref().unwrap_or(&input.mode), &request_id);
        let mut on_their_way = self.active.iter().map(|active| &active.subject).chain(self.asked.iter().map(|asked| &asked.subject));
        if on_their_way.any(|other| *other == subject) {
            log::info!("{name}, asked for by the user, is on its way already and not added: {}", self.standing());
            return false;
        }
        if let Some(id) = &question_id {
            // The card may show a question a longer one has replaced since: its words still count.
            let clicked = input.custom_question.take().map(|text| Asking { text, category: None, earlier: Vec::new() });
            input.heard_question = self.questions.asking(id).or(clicked);
            self.questions.unqueue(id);
        }
        self.asked.push_back(Asked { question_id, request_id, subject, name: name.clone(), input, completion });
        log::info!("{name}, asked for by the user, is queued before the questions: {}", self.standing());
        true
    }

    /// The user takes one that waits out of the queue. An answer already running goes on.
    pub fn take_back(&mut self, question_id: Option<&str>, request_id: Option<&str>) {
        if let Some(request_id) = request_id {
            self.asked.retain(|asked| asked.request_id != request_id);
        } else if let Some(id) = question_id {
            self.questions.unqueue(id);
        }
        log::info!("{} taken out of the queue by the user: {}", request_id.map(trace::short).or(question_id).unwrap_or("Nothing"), self.standing());
    }

    /// The user wants a question answered in its turn, after the others.
    pub fn queue_question(&mut self, id: &str) {
        self.questions.queue(id);
        log::info!("Question {id} queued by the user: {}", self.standing());
    }

    /// What starts now, if anything may.
    pub fn next(&mut self) -> Option<Next> {
        if !self.has_room() {
            return None;
        }
        let mut next = self.next_asked().or_else(|| self.next_question())?;
        let others = self.active.len();
        next.active.beside = others;
        for active in &mut self.active {
            active.beside = active.beside.max(others);
        }
        self.active.push(next.active.clone());
        log::info!(
            "{} starts ({}), {} of {} places taken: {}",
            next.active.name, if next.active.automatic { "automatic" } else { "asked for by the user" },
            self.active.len(), self.settings.at_once, self.standing()
        );
        Some(next)
    }

    fn next_asked(&mut self) -> Option<Next> {
        let Asked { question_id, request_id, subject, name, mut input, completion } = self.asked.pop_front()?;
        // The sentence may have gone on since the click.
        if let Some(question) = question_id.as_deref().and_then(|id| self.questions.start(id, &request_id)) {
            input.heard_question = self.questions.asking(&question.id);
        }
        Some(Next {
            active: ActiveAnswer { question_id, request_id, automatic: false, subject, name, beside: 0 },
            input,
            completion: Some(completion),
            by_hand: true,
        })
    }

    fn next_question(&mut self) -> Option<Next> {
        if !self.settings.auto_answer {
            return None;
        }
        let request_id = uuid::Uuid::new_v4().to_string();
        let question = self.questions.start_next(&request_id)?;
        Some(Next {
            input: AssistInput {
                mode: "Assist".into(),
                request_id: Some(request_id.clone()),
                heard_question: self.questions.asking(&question.id),
                max_tokens: Some(ANSWER_MAX_TOKENS),
                ..Default::default()
            },
            active: ActiveAnswer {
                subject: Subject::Question(question.id.clone()),
                name: trace::answer_name(&question.id, &request_id),
                beside: 0,
                question_id: Some(question.id),
                request_id,
                automatic: true,
            },
            completion: None,
            by_hand: question.by_user,
        })
    }

    /// Take in a verdict: whether anything changed, and the requests of the
    /// automatic answers to stop, which run for the same question without its
    /// new words.
    pub fn take(&mut self, classified: Classified) -> (bool, Vec<String>) {
        let id = question_id(classified.sentence.id);
        let yes = matches!(classified.verdict, Verdict::Answer(_));
        let changed = self.questions.take(classified, self.settings.auto_answer);
        let outdated = self.active.iter().filter(|active| {
            yes && changed && active.automatic && active.question_id.as_deref() == Some(id.as_str())
        });
        (changed, outdated.map(|active| active.request_id.clone()).collect())
    }

    /// An answer ended, however it went; `answer` is there when it is whole.
    pub fn finish(&mut self, request_id: &str, answer: Option<String>) {
        self.active.retain(|active| active.request_id != request_id);
        self.questions.finish(request_id, answer);
    }

    /// The most other answers that ran beside this one; `None` where only one may run.
    pub fn beside(&self, request_id: &str) -> Option<usize> {
        let active = self.active.iter().find(|active| active.request_id == request_id)?;
        (self.settings.at_once > 1 || active.beside > 0).then_some(active.beside)
    }

    /// The requests of the answers on their way.
    pub fn running(&self) -> impl Iterator<Item = &str> {
        self.active.iter().map(|active| active.request_id.as_str())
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
    pub fn hear(queue: &mut MeetingQueue, id: u64, text: &str) {
        assert!(queue.questions.take(judged(id, text, Verdict::Answer(None)), queue.settings.auto_answer));
    }

    fn settings(auto_answer: bool, at_once: usize) -> AnswerSettings {
        AnswerSettings { auto_answer, at_once }
    }

    /// Answers `at_once` questions at a time.
    pub fn auto_queue(at_once: usize) -> MeetingQueue {
        MeetingQueue::new("m1", settings(true, at_once))
    }

    fn input(mode: &str, request_id: &str) -> AssistInput {
        AssistInput { mode: mode.into(), request_id: Some(request_id.into()), ..Default::default() }
    }

    /// The user presses Assist on a question. Whether it was taken.
    fn press(queue: &mut MeetingQueue, question_id: &str, request_id: &str) -> bool {
        queue.ask(Some(question_id.into()), input("Assist", request_id), oneshot::channel().0)
    }

    /// The user starts an action that answers no question.
    fn act(queue: &mut MeetingQueue, input: AssistInput) -> bool {
        queue.ask(None, input, oneshot::channel().0)
    }

    /// What starts next, by its question, and ends at once.
    fn answer_next(queue: &mut MeetingQueue) -> Option<String> {
        let active = queue.next()?.active;
        queue.finish(&active.request_id, None);
        active.question_id
    }

    fn waiting(queue: &MeetingQueue) -> Vec<&str> {
        queue.waiting().map(|waiting| waiting.question_id.or(waiting.request_id).unwrap()).collect()
    }

    #[test]
    fn an_automatic_answer_is_asked_with_the_question_alone() {
        let mut queue = auto_queue(1);
        hear(&mut queue, 1, "Why Rust?");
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
        let mut queue = auto_queue(2);
        hear(&mut queue, 1, "Why Rust?");
        assert_eq!(queue.next().unwrap().input.max_tokens, Some(ANSWER_MAX_TOKENS));
        act(&mut queue, input("Recap", "r"));
        assert_eq!(queue.next().unwrap().input.max_tokens, None);
    }

    #[test]
    fn with_auto_answer_off_questions_are_shown_and_not_answered() {
        let mut queue = MeetingQueue::new("m1", settings(false, 1));
        hear(&mut queue, 1, "Off?");
        assert!(queue.next().is_none());
        assert_eq!(queue.snapshot().questions.len(), 1);

        // On again: only what is asked from now on, and what the user queues.
        queue.configure(settings(true, 1));
        assert!(queue.next().is_none());
        hear(&mut queue, 2, "On?");
        queue.questions.queue("s1");
        queue.configure(settings(false, 1));
        assert!(queue.next().is_none());
        assert_eq!(waiting(&queue), ["s2", "s1"]);
        // What the user asks for is answered all the same.
        assert!(press(&mut queue, "s1", "mine"));
        assert_eq!(answer_next(&mut queue).as_deref(), Some("s1"));
        assert!(queue.next().is_none());
        queue.configure(settings(true, 1));
        assert_eq!(answer_next(&mut queue).as_deref(), Some("s2"));
    }

    #[test]
    fn as_many_answers_run_as_there_is_room_for() {
        let mut queue = auto_queue(2);
        for id in 1..=4 {
            hear(&mut queue, id, "Why?");
        }
        let [first, second] = [(); 2].map(|_| queue.next().unwrap().active);
        assert!(queue.next().is_none());
        assert_eq!(waiting(&queue), ["s3", "s4"]);

        queue.finish(&second.request_id, None);
        assert_eq!(queue.next().unwrap().active.question_id.as_deref(), Some("s3"));
        assert!(queue.next().is_none());
        assert!(queue.running().any(|id| id == first.request_id));
    }

    #[test]
    fn another_number_of_answers_applies_at_once_and_stops_none() {
        let mut queue = auto_queue(1);
        for id in 1..=5 {
            hear(&mut queue, id, "Why?");
        }
        let first = queue.next().unwrap().active;
        assert!(queue.next().is_none());
        queue.configure(settings(true, 3));
        let second = queue.next().unwrap().active;
        assert!(queue.next().is_some() && queue.next().is_none());

        queue.configure(settings(true, 1));
        assert_eq!(queue.running().count(), 3);
        queue.finish(&first.request_id, None);
        queue.finish(&second.request_id, None);
        assert!(queue.next().is_none(), "one still runs");
    }

    #[test]
    fn an_answer_knows_how_many_ran_beside_it() {
        let mut queue = auto_queue(3);
        for id in 1..=4 {
            hear(&mut queue, id, "Why?");
        }
        let [a, b] = [(); 2].map(|_| queue.next().unwrap().active);
        assert_eq!([&a, &b].map(|active| queue.beside(&active.request_id)), [Some(1), Some(1)]);
        queue.finish(&a.request_id, None);
        let c = queue.next().unwrap().active;
        assert_eq!(queue.beside(&b.request_id), Some(1), "never more than one at a time");
        queue.next().unwrap();
        assert_eq!([&b, &c].map(|active| queue.beside(&active.request_id)), [Some(2), Some(2)]);

        let mut single = auto_queue(1);
        hear(&mut single, 1, "Why?");
        let alone = single.next().unwrap().active;
        assert_eq!(single.beside(&alone.request_id), None);
        assert_eq!(alone.name, format!("s1/{}", &alone.request_id[..8]));
    }

    #[test]
    fn the_question_being_answered_is_not_queued_again_until_it_ends() {
        let mut queue = auto_queue(2);
        hear(&mut queue, 1, "First?");
        let first = queue.next().unwrap().active;
        queue.questions.queue("s1");
        assert!(waiting(&queue).is_empty());

        queue.finish(&first.request_id, None);
        queue.questions.queue("s1");
        let retry = queue.next().unwrap().active;
        assert_eq!(retry.question_id.as_deref(), Some("s1"));
        assert_ne!(retry.request_id, first.request_id);
    }

    #[test]
    fn a_running_answer_is_stopped_only_by_a_yes_to_the_longer_question() {
        let mut queue = auto_queue(1);
        hear(&mut queue, 1, "16.");
        let first = queue.next().unwrap().active;
        let longer = "16. Why did you leave?";
        assert!(queue.take(judged(1, "16", Verdict::Answer(None))).1.is_empty());
        assert!(queue.take(judged(1, longer, Verdict::Skip)).1.is_empty());
        assert!(waiting(&queue).is_empty());
        let (_, stopped) = queue.take(judged(1, longer, Verdict::Answer(None)));
        assert_eq!(stopped, [first.request_id.as_str()]);

        // The stopped attempt ends: the next one still waits, and runs as its own.
        queue.finish(&first.request_id, None);
        assert_eq!(waiting(&queue), ["s1"]);
        let next = queue.next().unwrap();
        assert_ne!(next.active.request_id, first.request_id);
        assert_eq!(next.input.heard_question.unwrap().text, longer);
    }

    #[test]
    fn a_stopped_answer_ending_late_leaves_the_one_to_the_longer_question_alone() {
        let mut queue = auto_queue(2);
        hear(&mut queue, 1, "16.");
        let first = queue.next().unwrap().active;
        queue.take(judged(1, "16. Why did you leave?", Verdict::Answer(None)));
        let second = queue.next().unwrap().active;
        assert_eq!(second.question_id, first.question_id);

        queue.finish(&first.request_id, None);
        assert_eq!(queue.running().collect::<Vec<_>>(), [second.request_id.as_str()]);
        queue.questions.queue("s1");
        assert!(waiting(&queue).is_empty(), "it is still being answered");
    }

    #[test]
    fn an_answer_the_user_asked_for_is_not_stopped_by_the_longer_question() {
        let mut queue = auto_queue(1);
        hear(&mut queue, 1, "16.");
        press(&mut queue, "s1", "mine");
        queue.next().unwrap();
        assert!(queue.take(judged(1, "16. Why did you leave?", Verdict::Answer(None))).1.is_empty());
        assert_eq!(waiting(&queue), ["s1"]);
    }

    #[test]
    fn what_the_user_asks_for_goes_first_in_the_order_of_the_clicks_and_stops_nothing() {
        let mut queue = auto_queue(1);
        for id in 1..=4 {
            hear(&mut queue, id, "Why?");
        }
        let running = queue.next().unwrap().active;
        assert!(press(&mut queue, "s4", "a"));
        assert!(act(&mut queue, input("Recap", "b")));
        assert!(press(&mut queue, "s3", "c"));
        assert!(queue.next().is_none());
        assert_eq!(queue.running().collect::<Vec<_>>(), [running.request_id.as_str()]);
        // A question that waited for its automatic answer only moves forward.
        assert_eq!(waiting(&queue), ["s4", "b", "s3", "s2"]);

        queue.finish(&running.request_id, None);
        let first = queue.next().unwrap();
        assert_eq!((first.active.request_id.as_str(), first.active.automatic, first.by_hand), ("a", false, true));
        assert!(first.completion.is_some());
        queue.finish("a", None);
        assert_eq!(queue.next().unwrap().active.request_id, "b");
        queue.finish("b", None);
        assert_eq!(answer_next(&mut queue).as_deref(), Some("s3"));
        assert_eq!(answer_next(&mut queue).as_deref(), Some("s2"));
        assert!(queue.next().is_none());
    }

    #[test]
    fn the_same_thing_asked_again_changes_nothing() {
        let scoped = |request_id: &str, label: &str| AssistInput {
            scope: serde_json::from_value(serde_json::json!({ "kind": "minutes", "label": label })).unwrap(),
            ..input("Recap", request_id)
        };
        let words = |request_id: &str, words: &str| AssistInput { custom_question: Some(words.into()), ..input("AskQuestion", request_id) };
        let mut queue = auto_queue(1);
        hear(&mut queue, 1, "First?");
        hear(&mut queue, 2, "Second?");
        queue.next().unwrap();
        assert!(!press(&mut queue, "s1", "a"), "it is being answered");
        assert!(press(&mut queue, "s2", "b"));
        assert!(!press(&mut queue, "s2", "c"), "it waits");
        assert!(act(&mut queue, scoped("d", "Last 5 min")));
        assert!(!act(&mut queue, scoped("e", "Last 5 min")));
        assert!(act(&mut queue, scoped("f", "Whole meeting")));
        assert!(act(&mut queue, words("g", "What is CAP?")));
        assert!(!act(&mut queue, words("h", "What is CAP?")));
        assert!(act(&mut queue, words("i", "What is ACID?")));
        assert_eq!(waiting(&queue), ["s2", "d", "f", "g", "i"]);
    }

    #[test]
    fn the_user_can_take_back_what_waits() {
        let mut queue = auto_queue(1);
        for id in 1..=3 {
            hear(&mut queue, id, "Why?");
        }
        queue.next().unwrap();
        press(&mut queue, "s3", "a");
        act(&mut queue, input("Recap", "b"));
        queue.take_back(Some("s3"), Some("a"));
        queue.take_back(None, Some("b"));
        assert_eq!(waiting(&queue), ["s2"]);
        queue.take_back(Some("s2"), None);
        assert!(waiting(&queue).is_empty());
        // The click that waited for its answer is told: it is over.
        let (completion, mut ended) = oneshot::channel();
        queue.ask(None, input("Recap", "c"), completion);
        queue.take_back(None, Some("c"));
        assert!(matches!(ended.try_recv(), Err(oneshot::error::TryRecvError::Closed)));
    }

    #[test]
    fn a_clicked_question_is_asked_as_it_is_when_its_answer_starts() {
        let mut queue = auto_queue(1);
        hear(&mut queue, 1, "Would you store it?");
        answer_next(&mut queue);
        press(&mut queue, "s1", "again");
        let longer = judged(1, "Would you store it in one table?", Verdict::Skip).sentence;
        queue.questions.revise(&longer);
        let next = queue.next().unwrap();
        assert_eq!(next.input.heard_question.unwrap().text, "Would you store it in one table?");
    }

    #[test]
    fn a_clicked_question_a_longer_one_has_replaced_is_asked_in_its_own_words() {
        let mut queue = auto_queue(1);
        let clicked = AssistInput { custom_question: Some("Gone?".into()), ..input("Assist", "a") };
        assert!(queue.ask(Some("s9".into()), clicked, oneshot::channel().0));
        let next = queue.next().unwrap();
        assert_eq!(next.input.heard_question.unwrap().text, "Gone?");
        assert!(next.input.custom_question.is_none());
    }

    #[test]
    fn a_question_the_user_queued_is_not_timed_from_its_speech() {
        let mut queue = auto_queue(2);
        hear(&mut queue, 1, "First?");
        let next = queue.next().unwrap();
        assert!(!next.by_hand);
        queue.finish(&next.active.request_id, None);
        queue.questions.queue("s1");
        assert!(queue.next().unwrap().by_hand);
    }

    #[test]
    fn the_windows_get_everything_at_once() {
        let mut queue = auto_queue(1);
        for id in 1..=2 {
            hear(&mut queue, id, if id == 1 { "First?" } else { "Second?" });
        }
        let active = queue.next().unwrap().active;
        act(&mut queue, input("Recap", "mine"));
        assert_eq!(
            serde_json::to_value(queue.snapshot()).unwrap(),
            serde_json::json!({
                "meeting_id": "m1",
                "questions": [
                    { "id": "s1", "text": "First?", "asked_ms": 1 },
                    { "id": "s2", "text": "Second?", "asked_ms": 2 },
                ],
                "waiting": [
                    { "question_id": null, "request_id": "mine" },
                    { "question_id": "s2", "request_id": null },
                ],
                "active": [{ "question_id": "s1", "request_id": active.request_id, "automatic": true }],
                "classifier_down": false,
            })
        );
    }
}
