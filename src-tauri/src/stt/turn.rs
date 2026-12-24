//! The turn events every speech-to-text source reports the same way, whether
//! the provider detects turns itself (Deepgram Flux, Cartesia) or not.
//!
//! They travel beside `TranscriptResult`, on their own channel. Adapters don't
//! build them: they report what happened to a [`TurnEmitter`], which keeps:
//! - every started turn ends exactly once, also when the stream breaks, the
//!   party is muted or the provider stops;
//! - after `EagerEnd` comes `Resumed` or `Ended`;
//! - nothing changes a turn after `Ended`.

use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::mpsc;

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
    pub party: String,
    /// Unique for the whole app run, so a restarted provider can't repeat it.
    pub turn_id: u64,
    pub kind: TurnKind,
    /// The whole turn so far; replaces what came before. May be empty.
    pub text: String,
    /// Epoch ms.
    pub start_ms: u64,
    /// End of speech (epoch ms), when the provider tells it.
    pub end_ms: Option<u64>,
}

/// Unbounded, so a slow reader never loses an `Ended`.
pub type TurnSender = mpsc::UnboundedSender<TurnEvent>;

static NEXT_TURN_ID: AtomicU64 = AtomicU64::new(1);

struct OpenTurn {
    id: u64,
    start_ms: u64,
    text: String,
    eager: bool,
}

/// One party's turns. Dropping it ends the open turn.
pub struct TurnEmitter {
    party: String,
    sink: Option<TurnSender>,
    open: Option<OpenTurn>,
}

impl TurnEmitter {
    pub fn new(party: &str, sink: Option<TurnSender>) -> Self {
        Self { party: party.to_string(), sink, open: None }
    }

    /// A new turn began. One still open is ended first.
    pub fn start(&mut self, text: &str, start_ms: u64) {
        self.finish();
        self.open_turn(text, start_ms);
    }

    /// The turn's text so far. Without an open turn, text starts one.
    pub fn update(&mut self, text: &str, start_ms: u64) {
        let Some(turn) = self.open.as_mut() else {
            if !text.is_empty() {
                self.open_turn(text, start_ms);
            }
            return;
        };
        if turn.eager {
            // The same words leave the eager end standing.
            if turn.text == text {
                return;
            }
            self.resume();
        }
        self.send_text(TurnKind::Updated, text);
    }

    pub fn eager_end(&mut self, text: &str, start_ms: u64) {
        if self.open.is_none() {
            if text.is_empty() {
                return;
            }
            self.open_turn(text, start_ms);
        }
        if let Some(turn) = self.open.as_mut() {
            turn.eager = true;
        }
        self.send_text(TurnKind::EagerEnd, text);
    }

    /// The speaker kept talking. Does nothing without an eager end.
    pub fn resume(&mut self) {
        let Some(turn) = self.open.as_mut() else { return };
        if !std::mem::take(&mut turn.eager) {
            return;
        }
        let text = turn.text.clone();
        self.send_text(TurnKind::Resumed, &text);
    }

    /// The turn is over. An empty `text` keeps the latest one: a heard word is
    /// better analysed than lost. Text for a turn never reported is its own turn.
    pub fn end(&mut self, text: &str, start_ms: u64, end_ms: Option<u64>) {
        if self.open.is_none() {
            if text.is_empty() {
                return;
            }
            self.open_turn(text, start_ms);
        }
        let Some(mut turn) = self.open.take() else { return };
        if !text.is_empty() {
            turn.text = text.to_string();
        }
        self.send(&turn, TurnKind::Ended, end_ms);
    }

    /// End the open turn with its latest text: the stream can't say how it ended.
    pub fn finish(&mut self) {
        if let Some(turn) = self.open.take() {
            self.send(&turn, TurnKind::Ended, None);
        }
    }

    fn open_turn(&mut self, text: &str, start_ms: u64) {
        let turn = OpenTurn {
            id: NEXT_TURN_ID.fetch_add(1, Ordering::Relaxed),
            start_ms,
            text: text.to_string(),
            eager: false,
        };
        self.send(&turn, TurnKind::Started, None);
        self.open = Some(turn);
    }

    /// Store the open turn's text and report it.
    fn send_text(&mut self, kind: TurnKind, text: &str) {
        let Some(mut turn) = self.open.take() else { return };
        turn.text = text.to_string();
        self.send(&turn, kind, None);
        self.open = Some(turn);
    }

    fn send(&self, turn: &OpenTurn, kind: TurnKind, end_ms: Option<u64>) {
        if let Some(sink) = &self.sink {
            // A closed channel means nobody listens any more.
            let _ = sink.send(TurnEvent {
                party: self.party.clone(),
                turn_id: turn.id,
                kind,
                text: turn.text.clone(),
                start_ms: turn.start_ms,
                end_ms,
            });
        }
    }
}

impl Drop for TurnEmitter {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use TurnKind::*;

    /// Everything sent so far, as (kind, text).
    pub(crate) fn drain(rx: &mut mpsc::UnboundedReceiver<TurnEvent>) -> Vec<(TurnKind, String)> {
        std::iter::from_fn(|| rx.try_recv().ok()).map(|e| (e.kind, e.text)).collect()
    }

    fn emitter() -> (TurnEmitter, mpsc::UnboundedReceiver<TurnEvent>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (TurnEmitter::new("Them", Some(tx)), rx)
    }

    fn got(list: &[(TurnKind, &str)]) -> Vec<(TurnKind, String)> {
        list.iter().map(|(k, t)| (*k, t.to_string())).collect()
    }

    #[test]
    fn a_turn_keeps_one_id_and_ends_once() {
        let (mut turns, mut rx) = emitter();
        turns.start("", 5);
        turns.update("Hi", 9);
        turns.end("Hi there", 9, Some(20));
        turns.finish();
        turns.resume();
        let events: Vec<TurnEvent> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(events.iter().map(|e| e.kind).collect::<Vec<_>>(), [Started, Updated, Ended]);
        assert!(events.iter().all(|e| e.turn_id == events[0].turn_id && e.start_ms == 5 && e.party == "Them"));
        assert_eq!((events[2].text.as_str(), events[2].end_ms), ("Hi there", Some(20)));
    }

    #[test]
    fn new_words_after_an_eager_end_resume_the_turn_first() {
        let (mut turns, mut rx) = emitter();
        turns.eager_end("Why", 1);
        turns.update("Why", 1);
        turns.update("Why not", 1);
        turns.resume();
        turns.end("Why not?", 1, None);
        assert_eq!(
            drain(&mut rx),
            got(&[(Started, "Why"), (EagerEnd, "Why"), (Resumed, "Why"), (Updated, "Why not"), (Ended, "Why not?")])
        );
    }

    #[test]
    fn a_cut_off_turn_ends_with_its_latest_text() {
        let (mut turns, mut rx) = emitter();
        turns.start("One", 1);
        turns.start("Two", 2);
        turns.end("", 2, None);
        turns.update("Three", 3);
        drop(turns);
        assert_eq!(
            drain(&mut rx),
            got(&[(Started, "One"), (Ended, "One"), (Started, "Two"), (Ended, "Two"), (Started, "Three"), (Ended, "Three")])
        );
    }

    #[test]
    fn silence_without_words_is_no_turn() {
        let (mut turns, mut rx) = emitter();
        turns.update("", 1);
        turns.eager_end("", 1);
        turns.end("", 1, None);
        assert_eq!(drain(&mut rx), got(&[]));
    }
}
