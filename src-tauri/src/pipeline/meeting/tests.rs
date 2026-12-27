use super::*;
use crate::pipeline::side::events::SideOutput;
use crate::pipeline::side::subscribers::Pipeline;
use crate::pipeline::side::web_speech::WebSpeechSide;
use crate::pipeline::side::Party;
use crate::stt::provider::ProviderTurn;

/// A side as a capture wires it: its turns go to the running meeting.
fn side(live: &LivePipeline, party: Party) -> SideOutput {
    SideOutput::new(party, vec![Box::new(Pipeline(live.current()))])
}

fn start(live: &LivePipeline, meeting_id: &str) {
    live.start(meeting_id, ClassifierSetup::default());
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
    }
}

fn texts(heard: &[Heard]) -> Vec<(&str, &str)> {
    heard
        .iter()
        .map(|heard| match &heard.event {
            SentenceEvent::Ready(sentence) => ("ready", sentence.text.as_str()),
            SentenceEvent::Grown(sentence) => ("grown", sentence.text.as_str()),
        })
        .collect()
}

#[test]
fn a_sentence_is_handed_on_while_the_turn_goes_on_and_only_once() {
    let pipeline = MeetingPipeline::new("m", ClassifierSetup::default());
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
    let pipeline = MeetingPipeline::new("m", ClassifierSetup::default());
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
fn a_web_speech_final_reaches_the_meeting() {
    let live = LivePipeline::default();
    start(&live, "m1");
    let mut web = WebSpeechSide::new(Party::Them, vec![Box::new(Pipeline(live.current()))]);
    web.push_final("What is a trait?", 1_700_000_000_000);
    assert_eq!(tally(&live, Party::Them), (1, 1));
}

#[test]
fn the_context_window_comes_from_the_settings() {
    let settings = ClassifierSettings {
        window_seconds: 15,
        ..Default::default()
    };
    let pipeline = MeetingPipeline::new("m", ClassifierSetup::from_settings(&settings));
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
