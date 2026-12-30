//! Live speech-to-text with a model that recognizes a whole piece of audio at a
//! time (Parakeet TDT and CTC, Orukeet) and has no turn detection of its own.
//!
//! Two threads per side: the [`listener`] follows speech, pauses and the end of
//! the turn and never waits for the model; the [`transcriber`] recognizes the
//! open turn again and again and keeps its text. Only [`BufferedModel`] knows
//! which model it is.

mod listener;
mod smart_turn;
mod transcriber;
mod words;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc as std_mpsc, Arc};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tauri::AppHandle;
use tokio::sync::mpsc;

use crate::audio::AudioChunk;
use crate::stt::local::runtime::threads::{session_threads, LocalSession};
use crate::stt::local::ort_streaming::ModelProbe;
use crate::stt::provider::{reported_language, STTProvider, STTProviderType, SttEvent};
use crate::stt::vad::WINDOW;

use listener::Listener;
use smart_turn::{SmartTurn, TurnEnd};
use transcriber::Transcriber;

pub(crate) use crate::stt::local::ort_streaming::segmenter::looks_collapsed;

const SAMPLE_RATE: usize = 16_000;

/// Samples in `ms` milliseconds.
const fn ms(ms: usize) -> usize {
    SAMPLE_RATE / 1000 * ms
}

/// A word as the model wrote it, marks included. Its times are samples.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    pub start: usize,
    pub end: usize,
}

/// A model that recognizes a whole piece of audio at a time.
pub trait BufferedModel {
    /// The words in 16 kHz mono `audio`. `thorough` when the text is likely to
    /// stay and may take longer.
    fn recognize(&mut self, audio: &[f32], thorough: bool) -> Result<Vec<Word>, String>;
}

/// Loads the model, for the given number of threads.
pub type LoadModel = Arc<dyn Fn(usize) -> Result<Box<dyn BufferedModel>, String> + Send + Sync>;

/// With no audio arriving for this long (a mute), the open turn ends.
const IDLE: Duration = Duration::from_millis(800);
const POLL: Duration = Duration::from_millis(100);

/// Audio and when it arrived (epoch ms).
type Pcm = (Vec<i16>, u64);

pub struct BufferedStt {
    provider_type: STTProviderType,
    load: LoadModel,
    /// Whose speech it is ("You", "Them").
    side: String,
    language: String,
    app_handle: Option<AppHandle>,
    audio: Option<std_mpsc::Sender<Pcm>>,
    threads: Vec<std::thread::JoinHandle<()>>,
    stopping: Arc<AtomicBool>,
    probe: Arc<ModelProbe>,
    /// Counts this provider as a live local session (decides the thread count).
    _local_session: LocalSession,
}

impl BufferedStt {
    pub fn new(provider_type: STTProviderType, side: &str, load: LoadModel) -> Self {
        Self {
            provider_type,
            load,
            side: side.into(),
            language: "auto".into(),
            app_handle: None,
            audio: None,
            threads: Vec::new(),
            stopping: Arc::default(),
            probe: Arc::default(),
            _local_session: LocalSession::register(),
        }
    }

    /// Whether the model is in memory, and what went wrong if it could not load.
    pub fn probe(&self) -> Arc<ModelProbe> {
        Arc::clone(&self.probe)
    }

    pub fn set_app_handle(&mut self, handle: AppHandle) {
        self.app_handle = Some(handle);
    }
}

#[async_trait]
impl STTProvider for BufferedStt {
    fn provider_name(&self) -> &str {
        "Buffered STT"
    }

    fn provider_type(&self) -> STTProviderType {
        self.provider_type.clone()
    }

    fn reports_turns(&self) -> bool {
        true
    }

    async fn start_stream(&mut self, result_tx: mpsc::Sender<SttEvent>) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if self.audio.is_some() {
            return Err("Stream already active".into());
        }
        let (audio_tx, audio_rx) = std_mpsc::channel();
        let (cue_tx, cue_rx) = std_mpsc::channel();
        self.stopping.store(false, Ordering::SeqCst);
        self.probe.reset();

        let listen = std::thread::Builder::new().name(format!("stt-listen-{}", self.side)).spawn(move || {
            // Nobody takes the cues any more once the model has failed.
            listen(&audio_rx, &mut |cue| drop(cue_tx.send(cue)));
        })?;
        self.threads.push(listen);

        let (load, side, probe, app) = (Arc::clone(&self.load), self.side.clone(), Arc::clone(&self.probe), self.app_handle.clone());
        let (language, stopping, threads) = (reported_language(&self.language), Arc::clone(&self.stopping), session_threads());
        let transcribe = std::thread::Builder::new().name(format!("stt-transcribe-{}", self.side)).spawn(move || {
            let mut model = match load(threads) {
                Ok(model) => model,
                Err(error) => {
                    probe.fail(&error);
                    log::error!("[{side}] The speech model could not be loaded: {error}");
                    if let Some(app) = &app {
                        crate::stt::emit_stt_debug(app, "error", "stt", &format!("[{side}] The speech model could not be loaded: {error}"));
                    }
                    return;
                }
            };
            // The first run is slower than the rest.
            if let Err(error) = model.recognize(&vec![0.0; ms(500)], false) {
                log::warn!("[{side}] The speech model's warm-up failed: {error}");
            }
            let _resident = probe.mark_loaded();
            log::info!("[{side}] The speech model is ready ({threads} threads)");
            let mut transcriber = Transcriber::new(model, &side, language, |event| send(&result_tx, event));
            while let Ok(cue) = cue_rx.recv() {
                transcriber.take(cue);
                while let Ok(cue) = cue_rx.try_recv() {
                    transcriber.take(cue);
                }
                // While stopping only the end of the turn is worth a run.
                if !stopping.load(Ordering::SeqCst) {
                    transcriber.work();
                }
            }
        })?;
        self.threads.push(transcribe);
        self.audio = Some(audio_tx);
        Ok(())
    }

    async fn feed_audio(&mut self, chunk: AudioChunk) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if let Some(audio) = self.audio.as_ref().filter(|_| !chunk.pcm_data.is_empty()) {
            audio.send((chunk.pcm_data, epoch_ms())).map_err(|_| "the speech listener has stopped")?;
        }
        Ok(())
    }

    async fn stop_stream(&mut self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.stopping.store(true, Ordering::SeqCst);
        // The listener ends the open turn, and its cues end with it.
        self.audio = None;
        for thread in self.threads.drain(..) {
            if thread.join().is_err() {
                log::error!("[{}] A speech thread crashed", self.side);
            }
        }
        Ok(())
    }

    async fn test_connection(&self) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        Ok(true)
    }

    fn set_language(&mut self, language: &str) {
        self.language = language.to_string();
    }
}

/// An interim line is replaced by the next one, so a full channel only drops it.
fn send(results: &mpsc::Sender<SttEvent>, event: SttEvent) {
    let interim = matches!(&event, SttEvent::Transcript(result) if !result.is_final && !result.is_interim_clear());
    if interim {
        let _ = results.try_send(event);
    } else {
        let _ = results.blocking_send(event);
    }
}

/// The listener's thread: until the audio channel closes.
fn listen(audio: &std_mpsc::Receiver<Pcm>, cue: &mut impl FnMut(listener::Cue)) {
    let detector = match SmartTurn::load() {
        Ok(detector) => Some(Box::new(detector) as Box<dyn TurnEnd>),
        Err(error) => {
            log::warn!("Turn detector unavailable ({error}); turns end at pauses");
            None
        }
    };
    let vad = crate::stt::vad::create();
    log::info!("Listening with the {} voice activity detector, turn detector: {}", vad.name(), detector.is_some());
    let mut listener = Listener::new(vad, detector);
    let mut carry: Vec<f32> = Vec::with_capacity(WINDOW);
    let mut heard = Instant::now();
    loop {
        match audio.recv_timeout(POLL) {
            Ok((pcm, arrived_ms)) => {
                heard = Instant::now();
                let first_ms = arrived_ms.saturating_sub((pcm.len() / ms(1)) as u64);
                for (i, sample) in pcm.iter().enumerate() {
                    carry.push(*sample as f32 / 32768.0);
                    if carry.len() == WINDOW {
                        listener.window(&carry, first_ms + ((i + 1) / ms(1)) as u64, cue);
                        carry.clear();
                    }
                }
            }
            Err(std_mpsc::RecvTimeoutError::Timeout) => {
                if heard.elapsed() >= IDLE {
                    listener.finish("no more audio came", cue);
                }
            }
            Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                listener.finish("the recognizer was stopped", cue);
                return;
            }
        }
    }
}

fn epoch_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}
