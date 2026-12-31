use async_trait::async_trait;
use tokio::sync::{mpsc, oneshot};

use super::*;
use crate::intelligence::interview::Category;
use crate::pipeline::questions::list::Questions;
use crate::pipeline::questions::queue::{Classified, ClassifyError, Judgement};
use crate::pipeline::side::events::SideOutput;
use crate::pipeline::side::subscribers::Pipeline;
use crate::pipeline::side::Party;
use crate::stt::provider::ProviderTurn;

/// A side as a capture wires it: its turns go to the running meeting.
fn side(live: &LivePipeline, party: Party) -> SideOutput {
    SideOutput::new(party, vec![Box::new(Pipeline(live.current()))])
}

/// The meeting's questions as the app keeps them, with Auto-Answer on.
#[derive(Default)]
struct Answers {
    questions: Mutex<Questions>,
    /// Every report about the classifier, in order.
    down: Mutex<Vec<bool>>,
}

impl Outbox for Answers {
    fn deliver(&self, classified: Classified) {
        self.questions.lock().unwrap().take(classified, true);
    }

    fn revise(&self, sentence: &Sentence) -> bool {
        self.questions.lock().unwrap().revise(sentence).judge_again
    }

    fn classifier_down(&self, down: bool) {
        self.down.lock().unwrap().push(down);
    }
}

fn start(live: &LivePipeline, meeting_id: &str) {
    live.start(
        meeting_id,
        ClassifierSetup::default(),
        true,
        Arc::<Answers>::default(),
    );
}

fn running(live: &LivePipeline) -> Arc<MeetingPipeline> {
    live.current().upgrade().expect("a meeting is running")
}

fn tally(live: &LivePipeline, party: Party) -> (u64, u64) {
    let said = running(live).state().said[party.index()];
    (said.turns, said.sentences)
}

fn updated(text: &str) -> ProviderTurn {
    ProviderTurn::Updated {
        text: text.into(),
        start_ms: 1_000,
        confirmed: None,
    }
}

fn ended(text: &str) -> ProviderTurn {
    ProviderTurn::Ended {
        text: text.into(),
        start_ms: 1_000,
        end_ms: None,
    }
}

/// A turn event as a side would report it, for reading what comes back.
fn turn(party: Party, turn_id: u64, kind: TurnKind, text: &str, start_ms: u64) -> TurnEvent {
    TurnEvent {
        party,
        turn_id,
        kind,
        text: text.into(),
        start_ms,
        end_ms: None,
        confirmed: None,
    }
}

fn texts(heard: &[Heard]) -> Vec<(&str, &str)> {
    heard
        .iter()
        .map(|heard| match &heard.event {
            SentenceEvent::Ready(sentence) => ("ready", sentence.text.as_str()),
            SentenceEvent::Grown(sentence) => ("grown", sentence.text.as_str()),
            SentenceEvent::Revised(sentence) => ("revised", sentence.text.as_str()),
        })
        .collect()
}

#[test]
fn a_sentence_is_handed_on_while_the_turn_goes_on_and_only_once() {
    let pipeline = MeetingPipeline::new("m", ClassifierSetup::default(), Arc::<Answers>::default());
    let first = pipeline.apply(
        &turn(
            Party::Them,
            1,
            TurnKind::Updated,
            "What is Rust? Tell",
            1_000,
        ),
        2_000,
    );
    assert_eq!(texts(&first), [("ready", "What is Rust?")]);

    let end = pipeline.apply(
        &turn(
            Party::Them,
            1,
            TurnKind::Ended,
            "What is Rust? Tell me.",
            1_000,
        ),
        3_000,
    );
    assert_eq!(texts(&end), [("ready", "Tell me.")]);
    assert_eq!(end[0].context, "Them: What is Rust?");
}

#[test]
fn the_context_has_both_sides_in_the_order_they_spoke() {
    let pipeline = MeetingPipeline::new("m", ClassifierSetup::default(), Arc::<Answers>::default());
    pipeline.apply(
        &turn(Party::Them, 1, TurnKind::Ended, "Do you know Go?", 1_000),
        2_000,
    );
    pipeline.apply(
        &turn(Party::You, 2, TurnKind::Ended, "Yes, a little.", 3_000),
        4_000,
    );
    let heard = pipeline.apply(
        &turn(Party::Them, 3, TurnKind::Ended, "And Rust?", 5_000),
        6_000,
    );
    assert_eq!(
        heard[0].context,
        "Them: Do you know Go?\nYou: Yes, a little."
    );
}

#[test]
fn both_sides_reach_the_running_meeting() {
    let live = LivePipeline::default();
    start(&live, "m1");
    let (mut you, mut them) = (side(&live, Party::You), side(&live, Party::Them));
    them.report(updated("How are you"));
    you.report(ended("Fine."));
    them.report(ended("How are you?"));

    assert_eq!(tally(&live, Party::You), (1, 1));
    assert_eq!(tally(&live, Party::Them), (1, 1));
}

#[test]
fn a_restarted_capture_feeds_the_same_meeting() {
    let live = LivePipeline::default();
    start(&live, "m1");
    let mut before = side(&live, Party::Them);
    before.report(updated("We use two services"));
    // Stopping a capture cuts the open turn, which closes its sentence.
    before.report(ProviderTurn::Cut);
    drop(before);
    assert_eq!(tally(&live, Party::Them), (1, 1));

    let mut after = side(&live, Party::Them);
    after.report(ended("How do they talk?"));
    assert_eq!(tally(&live, Party::Them), (2, 2));
    let next = turn(Party::Them, u64::MAX, TurnKind::Ended, "Why?", u64::MAX);
    let heard = running(&live).apply(&next, 0);
    assert_eq!(
        heard[0].context,
        "Them: We use two services\nThem: How do they talk?"
    );
}

#[test]
fn a_capture_of_an_ended_meeting_reaches_nothing() {
    let live = LivePipeline::default();
    start(&live, "m1");
    let mut old = side(&live, Party::Them);
    live.end("m1");
    assert!(live.current().upgrade().is_none());
    old.report(ended("A late word."));

    start(&live, "m2");
    old.report(ended("Another late word."));
    assert_eq!(tally(&live, Party::Them), (0, 0));
}

#[test]
fn a_new_meeting_replaces_the_one_still_open() {
    let live = LivePipeline::default();
    start(&live, "m1");
    let mut old = side(&live, Party::Them);
    start(&live, "m2");
    old.report(ended("For the first one."));
    assert_eq!(running(&live).meeting_id, "m2");
    assert_eq!(tally(&live, Party::Them), (0, 0));
}

#[test]
fn ending_another_meeting_changes_nothing() {
    let live = LivePipeline::default();
    start(&live, "m1");
    live.end("m0");
    assert_eq!(running(&live).meeting_id, "m1");
}

#[test]
fn without_a_meeting_a_capture_feeds_nothing() {
    let live = LivePipeline::default();
    let mut lone = side(&live, Party::Them);
    lone.report(ended("Nobody listens."));
    start(&live, "m1");
    lone.report(ended("Still nobody."));
    assert_eq!(tally(&live, Party::Them), (0, 0));
}

#[test]
fn the_context_window_comes_from_the_settings() {
    let settings = ClassifierSettings {
        window_seconds: 15,
        ..Default::default()
    };
    let pipeline = MeetingPipeline::new("m", ClassifierSetup::from_settings(&settings), Arc::<Answers>::default());
    pipeline.apply(
        &turn(Party::Them, 1, TurnKind::Ended, "Old talk.", 1_000),
        2_000,
    );
    pipeline.apply(
        &turn(Party::Them, 2, TurnKind::Ended, "Fresh talk.", 3_000),
        20_000,
    );
    let heard = pipeline.apply(
        &turn(Party::Them, 3, TurnKind::Ended, "Why?", 4_000),
        30_000,
    );
    assert_eq!(heard[0].context, "Them: Fresh talk.");
}

#[test]
fn a_classifier_is_built_only_once_a_model_is_picked() {
    let unset = ClassifierSetup::from_settings(&ClassifierSettings::default());
    assert!(unset.classifier.is_none());

    let settings = ClassifierSettings {
        model: "small".into(),
        timeout_seconds: 7,
        ..Default::default()
    };
    let set = ClassifierSetup::from_settings(&settings);
    assert!(set.classifier.is_some());
    assert_eq!(set.timeout, Duration::from_secs(7));
}

type Reply = Result<Judgement, ClassifyError>;

fn judged(category: Category, continues: bool) -> Reply {
    Ok(Judgement { category, continues })
}

/// Says when it was warmed up and asked; the test decides how a call ends.
struct Fake {
    warm_ups: mpsc::UnboundedSender<()>,
    calls: mpsc::UnboundedSender<Call>,
}

struct Call {
    sentence: String,
    context: String,
    reply: oneshot::Sender<Reply>,
}

#[async_trait]
impl Classifier for Fake {
    async fn warm_up(&self) -> Result<(), ClassifyError> {
        let _ = self.warm_ups.send(());
        Ok(())
    }

    async fn classify(&self, sentence: &str, context: &str, _: Option<&str>) -> Reply {
        let (reply, answer) = oneshot::channel();
        let call = Call {
            sentence: sentence.into(),
            context: context.into(),
            reply,
        };
        let _ = self.calls.send(call);
        answer.await.unwrap_or(judged(Category::Statement, false))
    }
}

struct Model {
    warm_ups: mpsc::UnboundedReceiver<()>,
    calls: mpsc::UnboundedReceiver<Call>,
}

impl Model {
    /// Let the queue's task run, then check it asked nothing more.
    async fn assert_idle(&mut self) {
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert!(self.warm_ups.try_recv().is_err(), "an unexpected warm-up");
        assert!(self.calls.try_recv().is_err(), "an unexpected call");
    }

    async fn warmed_up(&mut self) {
        self.warm_ups.recv().await.expect("a warm-up");
    }

    async fn call(&mut self, expected: &str) -> Call {
        let call = self.calls.recv().await.expect("a call");
        assert_eq!(call.sentence, expected);
        call
    }
}

/// A meeting with a classifier the test answers for, and its other side.
fn classified(detection: bool) -> (LivePipeline, SideOutput, Model) {
    answered(detection, Arc::default())
}

/// The same with the verdicts left in `answers`.
fn answered(detection: bool, answers: Arc<Answers>) -> (LivePipeline, SideOutput, Model) {
    let (warm_ups_tx, warm_ups) = mpsc::unbounded_channel();
    let (calls_tx, calls) = mpsc::unbounded_channel();
    let setup = ClassifierSetup {
        classifier: Some(Arc::new(Fake {
            warm_ups: warm_ups_tx,
            calls: calls_tx,
        })),
        ..Default::default()
    };
    let live = LivePipeline::default();
    live.start("m1", setup, detection, answers);
    let them = side(&live, Party::Them);
    (live, them, Model { warm_ups, calls })
}

#[tokio::test(start_paused = true)]
async fn the_other_sides_sentences_are_classified_with_both_sides_as_context() {
    let (live, mut them, mut model) = classified(true);
    model.warmed_up().await;
    side(&live, Party::You).report(ended("I use Go."));
    model.assert_idle().await;

    them.report(ended("Why?"));
    let call = model.call("Why?").await;
    assert_eq!(call.context, "You: I use Go.");
}

#[tokio::test(start_paused = true)]
async fn with_detection_off_the_model_is_left_alone_until_it_is_turned_on() {
    let (live, mut them, mut model) = classified(false);
    them.report(ended("Said while off."));
    model.assert_idle().await;

    live.set_detection(true);
    model.warmed_up().await;
    model.assert_idle().await;
    them.report(ended("Said while on."));
    let call = model.call("Said while on.").await;
    assert_eq!(call.context, "Them: Said while off.");

    // The settings arrive on every change of any of them.
    live.set_detection(true);
    model.assert_idle().await;
}

#[tokio::test(start_paused = true)]
async fn turning_detection_off_cancels_the_call_and_forgets_what_waits() {
    let (live, mut them, mut model) = classified(true);
    model.warmed_up().await;
    them.report(ended("One."));
    them.report(ended("Two."));
    let mut call = model.call("One.").await;

    live.set_detection(false);
    call.reply.closed().await;
    live.set_detection(true);
    model.warmed_up().await;
    model.assert_idle().await;
}

#[tokio::test(start_paused = true)]
async fn the_end_of_the_meeting_cancels_the_call_and_forgets_what_waits() {
    let (live, mut them, mut model) = classified(true);
    model.warmed_up().await;
    them.report(ended("One."));
    them.report(ended("Two."));
    let mut call = model.call("One.").await;
    // A side's task may still hold the pipeline for a moment.
    let held = running(&live);

    live.end("m1");
    call.reply.closed().await;
    model.assert_idle().await;
    drop(held);
}

#[tokio::test(start_paused = true)]
async fn a_meeting_without_a_classifier_takes_detection_in_its_stride() {
    let live = LivePipeline::default();
    start(&live, "m1");
    live.set_detection(false);
    live.set_detection(true);
    side(&live, Party::Them).report(ended("Anyone?"));
    assert!(running(&live).state().queue.is_none());
}

#[tokio::test(start_paused = true)]
async fn turning_detection_off_ends_the_report_of_an_outage() {
    let answers = Arc::<Answers>::default();
    let (live, mut them, mut model) = answered(true, answers.clone());
    model.warmed_up().await;
    for text in ["One.", "Two."] {
        them.report(ended(text));
        model.call(text).await.reply.send(Err(ClassifyError::Timeout)).ok();
    }
    model.assert_idle().await;
    assert_eq!(*answers.down.lock().unwrap(), [true]);
    live.set_detection(false);
    assert_eq!(*answers.down.lock().unwrap(), [true, false]);
}

fn picked(model: &str) -> ClassifierSettings {
    ClassifierSettings { model: model.into(), timeout_seconds: 7, ..Default::default() }
}

#[tokio::test(start_paused = true)]
async fn a_classifier_set_up_during_the_meeting_starts_at_once() {
    let live = LivePipeline::default();
    live.set_up(&picked("small"));
    start(&live, "m1");
    live.set_up(&ClassifierSettings::default());
    assert!(running(&live).state().queue.is_none());

    live.set_up(&picked("small"));
    assert!(running(&live).state().queue.is_some());
    assert_eq!(running(&live).state().timeout, Duration::from_secs(7));
}

#[tokio::test(start_paused = true)]
async fn a_classifier_set_up_with_detection_off_waits_for_it() {
    let live = LivePipeline::default();
    live.start("m1", ClassifierSetup::default(), false, Arc::<Answers>::default());
    live.set_up(&picked("small"));
    assert!(running(&live).state().queue.is_none());
    live.set_detection(true);
    assert!(running(&live).state().queue.is_some());
}

#[tokio::test(start_paused = true)]
async fn a_meeting_keeps_the_classifier_it_has() {
    let (live, mut them, mut model) = classified(true);
    model.warmed_up().await;
    live.set_up(&picked("other"));
    them.report(ended("Why?"));
    model.call("Why?").await;
}

#[tokio::test(start_paused = true)]
async fn what_the_classifier_picks_waits_for_an_answer_whole() {
    let answers = Arc::<Answers>::default();
    let (_live, mut them, mut model) = answered(true, answers.clone());
    model.warmed_up().await;
    them.report(ended("We are ten people."));
    them.report(ended("How would you test."));
    them.report(ended("A service?"));
    them.report(ended("Why Rust?"));

    let call = model.call("We are ten people.").await;
    call.reply.send(judged(Category::Statement, false)).ok();
    let call = model.call("How would you test.").await;
    call.reply.send(judged(Category::TechnicalKnowledge, false)).ok();
    let call = model.call("A service?").await;
    call.reply.send(judged(Category::TechnicalKnowledge, true)).ok();
    let call = model.call("Why Rust?").await;
    call.reply.send(Err(ClassifyError::Timeout)).ok();
    model.assert_idle().await;

    let mut questions = answers.questions.lock().unwrap();
    let mut next = || questions.start_next("r").map(|question| question.text);
    assert_eq!(next().as_deref(), Some("How would you test A service?"));
    assert_eq!(next().as_deref(), Some("Why Rust?"), "a failure is not a no");
    assert_eq!(next(), None);
}

#[tokio::test(start_paused = true)]
async fn a_question_that_went_on_while_it_waited_is_answered_whole() {
    let answers = Arc::<Answers>::default();
    let (_live, mut them, mut model) = answered(true, answers.clone());
    model.warmed_up().await;
    them.report(updated("Would you store the inquiry? So"));
    let call = model.call("Would you store the inquiry?").await;
    call.reply.send(judged(Category::SystemDesign, false)).ok();
    model.assert_idle().await;

    them.report(updated("Would you store the initial price and the final"));
    them.report(ended("Would you store the initial price and the final offer?"));
    model.assert_idle().await;

    let next = answers.questions.lock().unwrap().start_next("r").unwrap();
    assert_eq!(next.text, "Would you store the initial price and the final offer?");
}
