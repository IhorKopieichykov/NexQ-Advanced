//! One side of a running meeting: its speech-to-text provider, its mute state
//! and the channel its results go to (see `lines` for what happens to them).

pub mod drain;
pub mod events;
pub mod lines;
// Merges results into paragraphs at pauses
pub mod segment_accumulator;
pub mod subscribers;
pub mod swap;
pub mod turn_rule;
pub mod turns;
pub mod voice_numbers;
pub mod web_speech;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::audio::{AudioChunk, AudioSource};
use crate::stt::provider::{ProviderTurn, STTProvider};

use swap::{SideSwapMsg, SideTx, SwapSignal, Tagged};

/// Who speaks on a side. "Them" is the room in an in-person meeting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Party {
    You,
    Them,
}

impl Party {
    pub fn parse(party: &str) -> Option<Party> {
        match party.trim().to_ascii_lowercase().as_str() {
            "you" => Some(Party::You),
            "them" => Some(Party::Them),
            _ => None,
        }
    }

    /// Index into the per-side state arrays (You, Them).
    pub fn index(self) -> usize {
        match self {
            Party::You => 0,
            Party::Them => 1,
        }
    }

    /// The side's name in statuses and logs.
    pub fn label(self) -> &'static str {
        match self {
            Party::You => "You",
            Party::Them => "Them",
        }
    }

    /// The speaker of the side's transcript lines.
    pub fn speaker(self) -> &'static str {
        match self {
            Party::You => "User",
            Party::Them => "Them",
        }
    }

    fn id_prefix(self) -> &'static str {
        match self {
            Party::You => "you",
            Party::Them => "them",
        }
    }
}

/// How long after a mute the provider still gets to send the final of what was
/// said before it: no more audio reaches it, so it may never come.
const MUTED_FINAL_WAIT: Duration = Duration::from_secs(2);

/// A side as the audio loop owns it.
pub struct Side {
    party: Party,
    provider_id: String,
    provider: Option<Box<dyn STTProvider>>,
    muted: Arc<AtomicBool>,
    /// The mute state last passed to the provider.
    muted_applied: bool,
    /// Kept for the provider swapped in; the transcript task reads the other end.
    tx: SideTx,
    signal: Arc<SwapSignal>,
    feed_error_reported: bool,
    /// Ends the turn a mute left open, once `MUTED_FINAL_WAIT` has passed.
    muted_cut: Option<JoinHandle<()>>,
}

impl Side {
    /// The side and the results its provider will send, tagged with the
    /// generation of the provider that made them.
    pub fn new(
        party: Party,
        provider_id: &str,
        provider: Option<Box<dyn STTProvider>>,
        muted: Arc<AtomicBool>,
    ) -> (Self, mpsc::Receiver<Tagged>) {
        let (tx, rx) = mpsc::channel::<Tagged>(256);
        let muted_applied = muted.load(Ordering::Relaxed);
        let side = Self {
            party,
            provider_id: provider_id.to_string(),
            provider,
            muted,
            muted_applied,
            tx,
            signal: Arc::new(SwapSignal::default()),
            feed_error_reported: false,
            muted_cut: None,
        };
        (side, rx)
    }

    /// Start the provider. A side whose provider can't start goes without STT.
    pub async fn start(&mut self, app: &AppHandle) {
        let (label, id) = (self.party.label(), self.provider_id.clone());
        let Some(provider) = self.provider.as_mut() else { return };
        crate::stt::emit_stt_debug(app, "info", "stt", &format!("Starting '{label}' STT ({id})"));
        // A side that's already muted (hot-swap, in-person) starts muted, so a
        // provider that bills for an open stream doesn't connect until unmute.
        provider.set_muted(self.muted_applied);
        let results = self.signal.attach(&self.tx, provider.reports_turns());
        match provider.start_stream(results).await {
            Ok(()) => {
                log::info!("'{label}' party STT started ({id})");
                crate::stt::emit_stt_debug(app, "info", "stt", &format!("'{label}' STT started: {id}"));
            }
            Err(e) => {
                log::warn!("Failed to start '{label}' STT: {e}");
                crate::stt::emit_stt_debug(app, "error", "stt", &format!("'{label}' STT failed to start: {e}"));
                let _ = app.emit("stt_connection_status", start_failed_event(&id, label, e.as_ref()));
                self.provider = None;
            }
        }
    }

    pub fn has_provider(&self) -> bool {
        self.provider.is_some()
    }

    /// A muted side's audio is still metered and recorded, but not transcribed.
    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    /// What the transcript task needs to follow provider swaps.
    pub fn signal(&self) -> Arc<SwapSignal> {
        self.signal.clone()
    }

    /// Pass the mute flag on to the provider when it changed.
    pub fn sync_mute(&mut self) {
        if crate::stt::provider::mute_changed(&mut self.muted_applied, self.muted.load(Ordering::Relaxed)) {
            if let Some(provider) = self.provider.as_mut() {
                provider.set_muted(self.muted_applied);
            }
            self.cancel_muted_cut();
            if self.muted_applied {
                self.muted_cut = Some(cut_turn_later(self.tx.clone(), self.signal.clone()));
            }
        }
    }

    fn cancel_muted_cut(&mut self) {
        if let Some(cut) = self.muted_cut.take() {
            cut.abort();
        }
    }

    /// Give the provider audio, unless the side is muted.
    pub async fn feed(&mut self, app: &AppHandle, chunk: AudioChunk) {
        if self.is_muted() {
            return;
        }
        let Some(provider) = self.provider.as_mut() else { return };
        let role = if chunk.source == AudioSource::Room { "Room" } else { self.party.label() };
        if let Err(e) = provider.feed_audio(chunk).await {
            // Once, not every chunk.
            if !self.feed_error_reported {
                crate::stt::emit_stt_debug(app, "error", "stt", &format!("'{role}' feed_audio error: {e}"));
                self.feed_error_reported = true;
            }
        }
    }

    /// Hand the provider over to a swap, or take the new one.
    pub fn handle_swap(&mut self, message: SideSwapMsg<Box<dyn STTProvider>>) {
        match message {
            SideSwapMsg::Take { reply, .. } => swap::handle_take(&mut self.provider, Some(&self.tx), &self.signal, reply),
            SideSwapMsg::Put { provider, muted, .. } => {
                swap::handle_put(&mut self.provider, &mut self.muted_applied, provider, muted)
            }
        }
    }

    pub async fn stop(&mut self) {
        // It holds the side's channel open, and the end of the stream cuts the turn anyway.
        self.cancel_muted_cut();
        if let Some(provider) = self.provider.as_mut() {
            let _ = provider.stop_stream().await;
        }
    }
}

fn cut_turn_later(tx: SideTx, signal: Arc<SwapSignal>) -> JoinHandle<()> {
    tokio::spawn(async move {
        tokio::time::sleep(MUTED_FINAL_WAIT).await;
        let cut = Tagged { generation: signal.generation(), event: ProviderTurn::Cut.into() };
        let _ = tx.send(cut).await;
    })
}

/// The `stt_connection_status` event of a side whose speech-to-text did not start. A reason NexQ
/// words itself (the provider's coded error) keeps its own code; any other goes inside
/// "Couldn't start speech-to-text: ...".
fn start_failed_event(provider: &str, party: &str, error: &(dyn std::error::Error + 'static)) -> serde_json::Value {
    crate::stt::status_json(provider, party, "error", &crate::stt::user_error_or(error, "stt.startFailed"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stt::provider::SttEvent;

    #[tokio::test(start_paused = true)]
    async fn a_mute_cuts_the_open_turn_after_the_wait_unless_unmuted_first() {
        let muted = Arc::new(AtomicBool::new(false));
        let (mut side, mut rx) = Side::new(Party::Them, "test", None, muted.clone());
        let toggle = |side: &mut Side, on: bool| {
            muted.store(on, Ordering::Relaxed);
            side.sync_mute();
        };

        toggle(&mut side, true);
        tokio::time::sleep(MUTED_FINAL_WAIT / 2).await;
        toggle(&mut side, false);
        tokio::time::sleep(MUTED_FINAL_WAIT * 2).await;
        assert!(rx.try_recv().is_err(), "unmuted in time");

        toggle(&mut side, true);
        tokio::time::sleep(MUTED_FINAL_WAIT / 2).await;
        assert!(rx.try_recv().is_err(), "the final can still come");
        tokio::time::sleep(MUTED_FINAL_WAIT).await;
        let cut = rx.try_recv().expect("a cut").event;
        assert!(matches!(cut, SttEvent::Turn(ProviderTurn::Cut)));
    }

    #[test]
    fn sides_parse_from_the_party_names() {
        assert_eq!(Party::parse("you"), Some(Party::You));
        assert_eq!(Party::parse(" Them "), Some(Party::Them));
        assert_eq!(Party::parse("room"), None);
    }
}
