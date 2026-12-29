//! The speaker's turns of one side, reported the same way whatever recognizes
//! the speech. Providers only say what happened (`ProviderTurn`); the side's
//! [`TurnTracker`] keeps the turn and guarantees:
//! - every started turn ends exactly once, also when the stream breaks, the
//!   party is muted or the provider is swapped or stopped (`Cut`);
//! - after `EagerEnd` comes `Resumed` or `Ended`;
//! - nothing changes a turn after `Ended`.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::stt::provider::ProviderTurn;

use super::Party;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnKind {
    Started,
    /// Sent for every provider update, also when the text didn't change.
    Updated,
    /// The speaker has probably finished; `Resumed` may withdraw it.
    EagerEnd,
    Resumed,
    /// The turn is over and its text is final. It may differ from `EagerEnd`'s.
    Ended,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnEvent {
    pub party: Party,
    /// Unique for the whole app run.
    pub turn_id: u64,
    pub kind: TurnKind,
    /// The whole turn so far; replaces what came before. May be empty.
    pub text: String,
    /// Epoch ms.
    pub start_ms: u64,
    /// End of speech (epoch ms), when the provider tells it.
    pub end_ms: Option<u64>,
    /// How many bytes of `text` will not change any more, when the provider
    /// tells it (see [`ProviderTurn::Updated`]).
    pub confirmed: Option<usize>,
}

static NEXT_TURN_ID: AtomicU64 = AtomicU64::new(1);

struct OpenTurn {
    id: u64,
    start_ms: u64,
    text: String,
    eager: bool,
    confirmed: Option<usize>,
}

/// One side's turns.
pub struct TurnTracker {
    party: Party,
    open: Option<OpenTurn>,
}

impl TurnTracker {
    pub fn new(party: Party) -> Self {
        Self { party, open: None }
    }

    /// What `report` means for the side's turns, in order. Often nothing.
    pub fn apply(&mut self, report: ProviderTurn) -> Vec<TurnEvent> {
        let mut out = Vec::new();
        match report {
            ProviderTurn::Started { text, start_ms } => {
                self.cut(&mut out);
                self.open_turn(&text, start_ms, None, &mut out);
            }
            ProviderTurn::Updated { text, start_ms, confirmed } => self.update(&text, start_ms, confirmed, &mut out),
            ProviderTurn::EagerEnd { text, start_ms, end_ms } => self.eager_end(&text, start_ms, end_ms, &mut out),
            ProviderTurn::Resumed => self.resume(&mut out),
            ProviderTurn::Ended { text, start_ms, end_ms } => self.end(&text, start_ms, end_ms, &mut out),
            ProviderTurn::Cut => self.cut(&mut out),
        }
        out
    }

    /// Without an open turn, text starts one.
    fn update(&mut self, text: &str, start_ms: u64, confirmed: Option<usize>, out: &mut Vec<TurnEvent>) {
        let Some(turn) = self.open.as_ref() else {
            if !text.is_empty() {
                self.open_turn(text, start_ms, confirmed, out);
            }
            return;
        };
        if turn.eager {
            // The same words leave the eager end standing.
            if turn.text == text {
                return;
            }
            self.resume(out);
        }
        if let Some(turn) = self.open.as_mut() {
            turn.confirmed = confirmed;
        }
        self.send_text(TurnKind::Updated, text, None, out);
    }

    fn eager_end(&mut self, text: &str, start_ms: u64, end_ms: Option<u64>, out: &mut Vec<TurnEvent>) {
        if self.open.is_none() {
            if text.is_empty() {
                return;
            }
            self.open_turn(text, start_ms, None, out);
        }
        if let Some(turn) = self.open.as_mut() {
            turn.eager = true;
        }
        self.send_text(TurnKind::EagerEnd, text, end_ms, out);
    }

    /// The speaker kept talking. Does nothing without an eager end.
    fn resume(&mut self, out: &mut Vec<TurnEvent>) {
        let Some(turn) = self.open.as_mut() else { return };
        if !std::mem::take(&mut turn.eager) {
            return;
        }
        let text = turn.text.clone();
        self.send_text(TurnKind::Resumed, &text, None, out);
    }

    /// An empty `text` keeps the latest one: a heard word is better analysed
    /// than lost. Text for a turn never reported is its own turn.
    fn end(&mut self, text: &str, start_ms: u64, end_ms: Option<u64>, out: &mut Vec<TurnEvent>) {
        if self.open.is_none() {
            if text.is_empty() {
                return;
            }
            self.open_turn(text, start_ms, None, out);
        }
        let Some(mut turn) = self.open.take() else { return };
        if !text.is_empty() {
            turn.text = text.to_string();
        }
        out.push(self.event(&turn, TurnKind::Ended, end_ms));
    }

    /// End the open turn with its latest text.
    fn cut(&mut self, out: &mut Vec<TurnEvent>) {
        if let Some(turn) = self.open.take() {
            out.push(self.event(&turn, TurnKind::Ended, None));
        }
    }

    fn open_turn(&mut self, text: &str, start_ms: u64, confirmed: Option<usize>, out: &mut Vec<TurnEvent>) {
        let turn = OpenTurn {
            id: NEXT_TURN_ID.fetch_add(1, Ordering::Relaxed),
            start_ms,
            text: text.to_string(),
            eager: false,
            confirmed,
        };
        out.push(self.event(&turn, TurnKind::Started, None));
        self.open = Some(turn);
    }

    /// Store the open turn's text and report it.
    fn send_text(&mut self, kind: TurnKind, text: &str, end_ms: Option<u64>, out: &mut Vec<TurnEvent>) {
        let Some(mut turn) = self.open.take() else { return };
        turn.text = text.to_string();
        out.push(self.event(&turn, kind, end_ms));
        self.open = Some(turn);
    }

    fn event(&self, turn: &OpenTurn, kind: TurnKind, end_ms: Option<u64>) -> TurnEvent {
        TurnEvent {
            party: self.party,
            turn_id: turn.id,
            kind,
            text: turn.text.clone(),
            start_ms: turn.start_ms,
            end_ms,
            confirmed: turn.confirmed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TurnKind::*;

    fn started(text: &str, start_ms: u64) -> ProviderTurn {
        ProviderTurn::Started { text: text.into(), start_ms }
    }
    fn updated(text: &str, start_ms: u64) -> ProviderTurn {
        ProviderTurn::Updated { text: text.into(), start_ms, confirmed: None }
    }
    fn eager(text: &str, start_ms: u64) -> ProviderTurn {
        ProviderTurn::EagerEnd { text: text.into(), start_ms, end_ms: None }
    }
    fn ended(text: &str, start_ms: u64, end_ms: Option<u64>) -> ProviderTurn {
        ProviderTurn::Ended { text: text.into(), start_ms, end_ms }
    }

    fn run(reports: impl IntoIterator<Item = ProviderTurn>) -> Vec<TurnEvent> {
        let mut turns = TurnTracker::new(Party::Them);
        reports.into_iter().flat_map(|report| turns.apply(report)).collect()
    }

    fn kinds(events: &[TurnEvent]) -> Vec<(TurnKind, &str)> {
        events.iter().map(|e| (e.kind, e.text.as_str())).collect()
    }

    #[test]
    fn a_turn_keeps_one_id_and_ends_once() {
        let events = run([
            started("", 5),
            updated("Hi", 9),
            ended("Hi there", 9, Some(20)),
            ProviderTurn::Cut,
            ProviderTurn::Resumed,
        ]);
        assert_eq!(kinds(&events), [(Started, ""), (Updated, "Hi"), (Ended, "Hi there")]);
        assert!(events.iter().all(|e| e.turn_id == events[0].turn_id && e.start_ms == 5 && e.party == Party::Them));
        assert_eq!(events[2].end_ms, Some(20));
    }

    #[test]
    fn new_words_after_an_eager_end_resume_the_turn_first() {
        let events = run([
            eager("Why", 1),
            updated("Why", 1),
            updated("Why not", 1),
            ProviderTurn::Resumed,
            ended("Why not?", 1, None),
        ]);
        assert_eq!(
            kinds(&events),
            [(Started, "Why"), (EagerEnd, "Why"), (Resumed, "Why"), (Updated, "Why not"), (Ended, "Why not?")]
        );
    }

    #[test]
    fn a_cut_off_turn_ends_with_its_latest_text() {
        let events = run([
            started("One", 1),
            started("Two", 2),
            ended("", 2, None),
            updated("Three", 3),
            ProviderTurn::Cut,
        ]);
        assert_eq!(
            kinds(&events),
            [(Started, "One"), (Ended, "One"), (Started, "Two"), (Ended, "Two"), (Started, "Three"), (Ended, "Three")]
        );
    }

    #[test]
    fn silence_without_words_is_no_turn() {
        assert_eq!(run([updated("", 1), eager("", 1), ended("", 1, None)]), []);
    }
}
