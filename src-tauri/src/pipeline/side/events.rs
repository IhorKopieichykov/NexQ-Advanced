//! What comes out of a side. Everything that reads a meeting's speech (the
//! windows, question detection, the live features, speaker memory) subscribes
//! here; the side knows nothing about them.

use crate::stt::time::clock_time;
use crate::stt::provider::{ProviderTurn, TranscriptResult};
use crate::pipeline::side::segment_accumulator::AccumulatorOutput;

use super::turns::{TurnEvent, TurnKind, TurnTracker};
use super::Party;

/// One transcript line, whichever way it was put together.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub id: String,
    pub text: String,
    pub speaker_tag: Option<String>,
    pub timestamp_ms: u64,
    pub is_final: bool,
    pub confidence: f32,
}

impl Line {
    /// A line of the accumulator.
    pub(super) fn merged(id: String, output: AccumulatorOutput) -> Self {
        Self {
            id,
            text: output.text,
            speaker_tag: output.speaker_tag,
            timestamp_ms: output.timestamp_ms,
            is_final: output.is_final,
            confidence: output.confidence,
        }
    }

    /// A line straight from a provider that segments on its own.
    pub(super) fn direct(id: String, result: TranscriptResult) -> Self {
        Self {
            id,
            text: result.text,
            speaker_tag: result.speaker_tag,
            timestamp_ms: result.timestamp_ms,
            is_final: result.is_final,
            confidence: result.confidence,
        }
    }

    /// An unconfirmed hypothesis taken back.
    pub fn is_interim_clear(&self) -> bool {
        !self.is_final && self.text.is_empty()
    }
}

#[derive(Debug)]
pub enum SideEvent<'a> {
    /// A result as the provider gave it (the speaker already named), before
    /// any merging into lines.
    Heard(&'a TranscriptResult),
    /// A transcript line was made or changed.
    Line(Line),
    Turn(TurnEvent),
}

pub trait SideSubscriber: Send {
    /// Events arrive in order, on the side's transcript task: don't block.
    fn receive(&mut self, party: Party, event: &SideEvent<'_>);
}

/// A side's single way out.
pub struct SideOutput {
    party: Party,
    turns: TurnTracker,
    subscribers: Vec<Box<dyn SideSubscriber>>,
}

impl SideOutput {
    pub fn new(party: Party, subscribers: Vec<Box<dyn SideSubscriber>>) -> Self {
        Self { party, turns: TurnTracker::new(party), subscribers }
    }

    pub fn heard(&mut self, result: &TranscriptResult) {
        self.send(&SideEvent::Heard(result));
    }

    pub fn line(&mut self, line: Line) {
        self.send(&SideEvent::Line(line));
    }

    /// What the provider said about the turn, as the turn events it amounts to.
    pub fn report(&mut self, report: ProviderTurn) {
        for turn in self.turns.apply(report) {
            let (side, id) = (self.party.label(), turn.turn_id);
            if turn.kind == TurnKind::Started {
                crate::pipeline::trace::turn_started(side, turn.start_ms, id);
                // The same time as in the "START" line of the buffered engine.
                log::debug!("{side} turn {id}: Started, speech began at {}", clock_time(turn.start_ms));
            } else if turn.kind != TurnKind::Updated {
                // The text of an update is in the recognizer's own line.
                log::debug!("{side} turn {id}: {:?}", turn.kind);
            }
            self.send(&SideEvent::Turn(turn));
        }
    }

    fn send(&mut self, event: &SideEvent<'_>) {
        for subscriber in &mut self.subscribers {
            subscriber.receive(self.party, event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct Recorder(Arc<Mutex<Vec<(&'static str, TurnKind)>>>, &'static str);

    impl SideSubscriber for Recorder {
        fn receive(&mut self, _: Party, event: &SideEvent<'_>) {
            if let SideEvent::Turn(turn) = event {
                self.0.lock().unwrap().push((self.1, turn.kind));
            }
        }
    }

    #[test]
    fn every_subscriber_gets_the_turn_events_in_order() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let subscriber = |name| Box::new(Recorder(seen.clone(), name)) as Box<dyn SideSubscriber>;
        let mut output = SideOutput::new(Party::Them, vec![subscriber("a"), subscriber("b")]);
        output.report(ProviderTurn::Started { text: "Hi".into(), start_ms: 1 });
        output.report(ProviderTurn::Cut);
        assert_eq!(
            *seen.lock().unwrap(),
            [("a", TurnKind::Started), ("b", TurnKind::Started), ("a", TurnKind::Ended), ("b", TurnKind::Ended)]
        );
    }
}
