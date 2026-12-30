//! A voice note's text worked out while the person is still talking, with an engine on this PC, so
//! Save only has the last words left to do.
//!
//! A [`LiveSession`] is a thread that loads the model as the microphone opens and is handed the
//! take as it comes. The channel to it is unbounded: the recording thread must never wait for a
//! model, and dropping audio would corrupt the text, so audio the engine hasn't reached waits in
//! memory, which the longest take bounds (about 19 MB). The take itself is kept by the recording
//! thread as before, and is what is transcribed whole when a session fails, stalls or hears
//! nothing ([`super::text_of`]).
//!
//! A service is never sent anything before Save. What can be done ahead for one is done on this
//! PC: Deepgram's upload is encoded while the take is recorded ([`LiveSpec::Upload`], which has no
//! address or key to send with).
//!
//! The model on this PC decodes each stretch of speech once, when it ends ([`LiveClip`]).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::import::transcribe::FileProvider;
use crate::stt::local::clips::LiveClip;

/// 16 kHz mono.
const SECOND: usize = 16_000;
/// Audio handed to an engine per call (100 ms).
const FEED: usize = SECOND / 10;
/// How often a wait for a session looks for a cancel.
const POLL: Duration = Duration::from_millis(20);
/// A session that takes no audio and gives no text for this long (plus twice the audio still
/// waiting) is stuck.
pub const STALL: Duration = Duration::from_secs(60);
/// What a session listens with. Two equal specs hear a take the same way.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveSpec {
    Local { model_dir: PathBuf, language: String },
    /// Nothing is heard: the take is only encoded as Ogg Opus, ready to upload at Save.
    Upload,
}

impl LiveSpec {
    /// What to do with a take for `provider` while it is recorded. A service gets it once, after
    /// Save: it is only encoded meanwhile.
    pub fn of(provider: &FileProvider, language: &str) -> Self {
        match provider {
            FileProvider::Local { model_dir } => Self::Local { model_dir: model_dir.clone(), language: language.to_string() },
            FileProvider::Deepgram(_) => Self::Upload,
        }
    }

    /// Loads the engine. Blocking: on the session's thread.
    fn open(self, abort: Arc<AtomicBool>) -> Result<Box<dyn LiveEngine>, String> {
        Ok(match self {
            Self::Local { model_dir, language } => Box::new(LocalLive(LiveClip::start(&model_dir, &language, abort)?)),
            Self::Upload => Box::new(Encoding::start(abort)?),
        })
    }
}

/// What a session has ready when the take ends.
#[derive(Debug, PartialEq)]
pub enum Ready {
    /// The lines an engine on this PC heard (none, perhaps).
    Lines(Vec<String>),
    /// The take as Ogg Opus, not sent anywhere yet.
    Upload(Vec<u8>),
}

/// An engine fed as the person talks. It lives on the session's thread.
pub trait LiveEngine {
    /// More audio, 16 kHz mono. May take a while: it decodes what is ready.
    fn push(&mut self, samples: &[i16]) -> Result<(), String>;
    /// Does what is left.
    fn finish(self: Box<Self>) -> Result<Ready, String>;
}

/// The Opus encoder, which pulls its samples: on a thread of its own, fed by [`Self::push`].
struct Encoding {
    audio: std_mpsc::Sender<Vec<i16>>,
    thread: std::thread::JoinHandle<Result<Vec<u8>, String>>,
}

impl Encoding {
    fn start(abort: Arc<AtomicBool>) -> Result<Self, String> {
        let (audio, chunks) = std_mpsc::channel::<Vec<i16>>();
        let thread = std::thread::Builder::new()
            .name("nexq-voice-note-opus".into())
            .spawn(move || {
                let samples = chunks.into_iter().flatten().map(|s| if abort.load(Ordering::Relaxed) { Err("cancelled".to_string()) } else { Ok(s) });
                crate::audio::encoder::encode_mono_stream_to_opus(samples)
            })
            .map_err(|e| format!("Could not start the encoder: {e}"))?;
        Ok(Self { audio, thread })
    }
}

impl LiveEngine for Encoding {
    fn push(&mut self, samples: &[i16]) -> Result<(), String> {
        self.audio.send(samples.to_vec()).map_err(|_| "the encoder stopped".to_string())
    }
    fn finish(self: Box<Self>) -> Result<Ready, String> {
        let Self { audio, thread } = *self;
        drop(audio); // the end of the take
        thread.join().map_err(|_| "the encoder crashed".to_string())?.map(Ready::Upload)
    }
}

struct LocalLive(LiveClip);

impl LiveEngine for LocalLive {
    fn push(&mut self, samples: &[i16]) -> Result<(), String> {
        self.0.push(samples)
    }
    fn finish(self: Box<Self>) -> Result<Ready, String> {
        self.0.finish().map(Ready::Lines)
    }
}

/// How a session ended.
#[derive(Debug, PartialEq)]
pub enum Ended {
    Ready(Ready),
    /// It didn't start, failed, crashed or is stuck.
    Failed(String),
    Cancelled,
}

/// An engine hearing a take on its own thread. Dropping it stops the engine without waiting.
pub struct LiveSession {
    abort: Arc<AtomicBool>,
    /// Samples the engine has taken.
    taken: Arc<AtomicUsize>,
    done: std_mpsc::Receiver<Result<Ready, String>>,
}

impl LiveSession {
    /// Starts a thread that opens an engine and feeds it what is sent on the returned channel,
    /// which never blocks. The take ends when that sender is dropped. `None` when no thread can
    /// be started.
    pub fn start(
        open: impl FnOnce(Arc<AtomicBool>) -> Result<Box<dyn LiveEngine>, String> + Send + 'static,
    ) -> Option<(Self, std_mpsc::Sender<Vec<i16>>)> {
        let abort = Arc::new(AtomicBool::new(false));
        let taken = Arc::new(AtomicUsize::new(0));
        let (audio_tx, audio_rx) = std_mpsc::channel::<Vec<i16>>();
        let (done_tx, done) = std_mpsc::channel();
        let (thread_abort, thread_taken) = (abort.clone(), taken.clone());
        std::thread::Builder::new()
            .name("nexq-voice-note-live".into())
            .spawn(move || {
                let run = std::panic::AssertUnwindSafe(|| run(open, &audio_rx, &thread_abort, &thread_taken));
                let out = std::panic::catch_unwind(run).unwrap_or_else(|_| Err("the engine crashed".to_string()));
                if let (Err(why), false) = (&out, thread_abort.load(Ordering::SeqCst)) {
                    log::warn!("Voice note: the live session failed: {why}");
                }
                let _ = done_tx.send(out);
            })
            .map_err(|e| log::warn!("Voice note: no thread for a live session: {e}"))
            .ok()?;
        Some((Self { abort, taken, done }, audio_tx))
    }

    /// Samples of a take of `total` that the engine has not taken yet.
    pub fn behind(&self, total: usize) -> usize {
        total.saturating_sub(self.taken.load(Ordering::SeqCst))
    }

    /// Waits for what is ready of a take whose sender is gone. `current` turning false cancels; no
    /// audio taken for `stall` (and twice the audio still waiting) gives up.
    pub fn finish(self, total: usize, current: &dyn Fn() -> bool, stall: Duration) -> Ended {
        let mut taken = self.taken.load(Ordering::SeqCst);
        let allowed = stall + Duration::from_secs_f64(self.behind(total) as f64 / SECOND as f64 * 2.0);
        let mut moved = Instant::now();
        loop {
            match self.done.recv_timeout(POLL) {
                Ok(Ok(ready)) => return Ended::Ready(ready),
                Ok(Err(why)) => return Ended::Failed(why),
                Err(std_mpsc::RecvTimeoutError::Disconnected) => return Ended::Failed("the session ended".to_string()),
                Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            }
            if !current() {
                return Ended::Cancelled;
            }
            let now = self.taken.load(Ordering::SeqCst);
            if now != taken {
                taken = now;
                moved = Instant::now();
            } else if moved.elapsed() >= allowed {
                return Ended::Failed("the engine stopped answering".to_string());
            }
        }
    }
}

impl Drop for LiveSession {
    fn drop(&mut self) {
        self.abort.store(true, Ordering::SeqCst);
    }
}

fn run(
    open: impl FnOnce(Arc<AtomicBool>) -> Result<Box<dyn LiveEngine>, String>,
    audio: &std_mpsc::Receiver<Vec<i16>>,
    abort: &Arc<AtomicBool>,
    taken: &AtomicUsize,
) -> Result<Ready, String> {
    let cancelled = || abort.load(Ordering::SeqCst).then(|| "cancelled".to_string());
    let mut engine = open(abort.clone())?;
    while let Ok(chunk) = audio.recv() {
        for piece in chunk.chunks(FEED) {
            cancelled().map_or(Ok(()), Err)?;
            engine.push(piece)?;
            taken.fetch_add(piece.len(), Ordering::SeqCst);
        }
    }
    cancelled().map_or(Ok(()), Err)?;
    engine.finish()
}

/// A session for `spec`, with the channel its audio goes to.
pub fn open(spec: LiveSpec) -> Option<(LiveSession, std_mpsc::Sender<Vec<i16>>)> {
    LiveSession::start(move |abort| spec.open(abort))
}

/// Makes `live` hear the take as `spec` says. A session that already does is kept; another is
/// stopped and replaced, and the new one gets the take from its start: `tap` sends the take's
/// audio to the channel it is given, the part already recorded first.
pub fn retune<S: Clone + PartialEq>(
    live: &mut Option<(S, LiveSession)>,
    spec: S,
    open: impl FnOnce(S) -> Option<(LiveSession, std_mpsc::Sender<Vec<i16>>)>,
    tap: impl FnOnce(Option<std_mpsc::Sender<Vec<i16>>>),
) {
    if live.as_ref().is_some_and(|(s, _)| *s == spec) {
        return;
    }
    *live = None; // stops the old one
    match open(spec.clone()) {
        Some((session, audio)) => {
            *live = Some((spec, session));
            tap(Some(audio));
        }
        None => tap(None),
    }
}

#[cfg(test)]
#[path = "live_tests.rs"]
pub(super) mod tests;
