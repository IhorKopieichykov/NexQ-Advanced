//! Live speech-to-text with a model that recognizes a whole piece of audio at a
//! time (Parakeet TDT and CTC, Orukeet) and has no turn detection of its own.
//!
//! Two threads per side: the [`listener`] follows speech, pauses and the end of
//! the turn and never waits for the model; the [`transcriber`] recognizes the
//! open turn again and again and keeps its text. Only [`BufferedModel`] knows
//! which model it is.

mod change;
mod listener;
mod smart_turn;
mod transcriber;
mod words;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc as std_mpsc, Arc};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc;

use crate::audio::AudioChunk;
use crate::stt::local::runtime::threads::{speaking_threads, LocalSession};
use crate::stt::local::runtime::probe::ModelProbe;
use crate::stt::provider::{reported_language, STTProvider, STTProviderType, SttEvent};
use crate::stt::time::{epoch_ms, ms};
use crate::stt::vad::WINDOW;
use crate::user_error::UserError;

use listener::Listener;
use smart_turn::{SmartTurn, TurnEnd};
use transcriber::Transcriber;

pub use words::{looks_collapsed, text};

/// A word as the model wrote it, marks included. Its times are samples.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    pub start: usize,
    pub end: usize,
}

/// A model that recognizes a whole piece of audio at a time.
pub trait BufferedModel {
    /// The words in 16 kHz mono `audio`, of which `speech` samples are speech.
    /// `thorough` when the text is likely to stay and may take longer.
    fn recognize(&mut self, audio: &[f32], speech: usize, thorough: bool) -> Result<Vec<Word>, String>;
}

/// Loads the model, for the given number of threads.
pub type LoadModel = Arc<dyn Fn(usize) -> Result<Box<dyn BufferedModel>, String> + Send + Sync>;

/// With no audio arriving for this long, silence stands in for it while a turn is open:
/// Windows sends none while nothing plays.
const IDLE: Duration = Duration::from_millis(800);
const POLL: Duration = Duration::from_millis(100);

enum Input {
    /// Audio and when it arrived (epoch ms).
    Audio(Vec<i16>, u64),
    Muted,
}

pub struct BufferedStt {
    provider_type: STTProviderType,
    load: LoadModel,
    /// Whose speech it is ("You", "Them").
    side: String,
    language: String,
    app_handle: Option<AppHandle>,
    audio: Option<std_mpsc::Sender<Input>>,
    threads: Vec<std::thread::JoinHandle<()>>,
    stopping: Arc<AtomicBool>,
    probe: Arc<ModelProbe>,
    /// Counts this provider as a live local session (decides the thread count of the others).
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
        let (language, stopping, threads) = (reported_language(&self.language), Arc::clone(&self.stopping), speaking_threads());
        let provider = self.provider_type.as_str();
        let transcribe = std::thread::Builder::new().name(format!("stt-transcribe-{}", self.side)).spawn(move || {
            let mut model = match load(threads) {
                Ok(model) => model,
                Err(error) => {
                    probe.fail(&error);
                    log::error!("[{side}] The speech model could not be loaded: {error}");
                    if let Some(app) = &app {
                        crate::stt::emit_stt_debug(app, "error", "stt", &format!("[{side}] The speech model could not be loaded: {error}"));
                        let status = crate::stt::status_json(provider, &side, "error", &UserError::because("stt.startFailed", &error));
                        let _ = app.emit("stt_connection_status", status);
                    }
                    return;
                }
            };
            // The first run is slower than the rest.
            if let Err(error) = model.recognize(&vec![0.0; ms(500)], 0, false) {
                log::warn!("[{side}] The speech model's warm-up failed: {error}");
            }
            let _resident = probe.mark_loaded();
            log::info!("[{side}] The speech model is ready ({threads} threads)");
            let mut transcriber = Transcriber::new(model, &side, language, |event| send(&result_tx, event));
            while let Ok(cue) = cue_rx.recv() {
                transcriber.take(cue);
                cue_rx.try_iter().for_each(|cue| transcriber.take(cue));
                // While stopping only the end of the turn is worth a run.
                if !stopping.load(Ordering::SeqCst) {
                    transcriber.work();
                    // The run took a while: the speaker may have gone on by now.
                    cue_rx.try_iter().for_each(|cue| transcriber.take(cue));
                    transcriber.announce();
                }
            }
        })?;
        self.threads.push(transcribe);
        self.audio = Some(audio_tx);
        Ok(())
    }

    async fn feed_audio(&mut self, chunk: AudioChunk) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if let Some(audio) = self.audio.as_ref().filter(|_| !chunk.pcm_data.is_empty()) {
            audio.send(Input::Audio(chunk.pcm_data, epoch_ms())).map_err(|_| "the speech listener has stopped")?;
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

    fn set_muted(&mut self, muted: bool) {
        if let Some(audio) = self.audio.as_ref().filter(|_| muted) {
            let _ = audio.send(Input::Muted);
        }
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
fn listen(input: &std_mpsc::Receiver<Input>, cue: &mut impl FnMut(listener::Cue)) {
    let detector = match SmartTurn::load() {
        Ok(detector) => Some(Box::new(detector) as Box<dyn TurnEnd>),
        Err(error) => {
            log::warn!("Turn detector unavailable ({error}); turns end at pauses");
            None
        }
    };
    let vad = crate::stt::vad::create();
    log::info!("Listening with the {} voice activity detector, turn detector: {}", vad.name(), detector.is_some());
    follow(input, Listener::new(vad, detector), cue);
}

fn follow(input: &std_mpsc::Receiver<Input>, mut listener: Listener, cue: &mut impl FnMut(listener::Cue)) {
    let mut carry: Vec<f32> = Vec::with_capacity(WINDOW);
    // Up to when the listener has heard the side, and whether silence stands in for the audio.
    let (mut heard, mut standing_in) = (Instant::now(), false);
    loop {
        match input.recv_timeout(POLL) {
            Ok(Input::Audio(pcm, arrived_ms)) => {
                (heard, standing_in) = (Instant::now(), false);
                hear(&mut listener, &mut carry, &pcm, arrived_ms, cue);
            }
            Ok(Input::Muted) => {
                carry.clear();
                listener.finish("the side was muted", cue);
            }
            Err(std_mpsc::RecvTimeoutError::Timeout) => {
                let quiet = heard.elapsed();
                if listener.in_turn() && (standing_in || quiet >= IDLE) {
                    (heard, standing_in) = (Instant::now(), true);
                    hear(&mut listener, &mut carry, &vec![0; ms(quiet.as_millis() as usize)], epoch_ms(), cue);
                }
            }
            Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                listener.finish("the recognizer was stopped", cue);
                return;
            }
        }
    }
}

/// Hands the listener audio that ended at `end_ms` (epoch), window by window.
fn hear(listener: &mut Listener, carry: &mut Vec<f32>, pcm: &[i16], end_ms: u64, cue: &mut impl FnMut(listener::Cue)) {
    let first_ms = end_ms.saturating_sub((pcm.len() / ms(1)) as u64);
    for (i, sample) in pcm.iter().enumerate() {
        carry.push(*sample as f32 / 32768.0);
        if carry.len() == WINDOW {
            listener.window(carry, first_ms + ((i + 1) / ms(1)) as u64, cue);
            carry.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::listener::tests::{Loud, Says};
    use super::listener::Cue;
    use super::*;

    /// What the listener made of `play`, which sends it audio in real time.
    fn cues(verdicts: &[f32], play: impl FnOnce(&std_mpsc::Sender<Input>)) -> Vec<String> {
        let (tx, rx) = std_mpsc::channel();
        let says = Says(verdicts.iter().map(|probability| Ok(*probability)).collect());
        let listener = Listener::new(Box::new(Loud), Some(Box::new(says)));
        let thread = std::thread::spawn(move || {
            let mut out = Vec::new();
            follow(&rx, listener, &mut |cue| match cue {
                Cue::Audio { .. } => {}
                Cue::Start { .. } => out.push("start".into()),
                Cue::Pause => out.push("pause".into()),
                Cue::Verdict { probability, .. } => out.push(format!("verdict {probability}")),
                Cue::Resume { .. } => out.push("resume".into()),
                Cue::MayEnd => out.push("may end".into()),
                Cue::End(why) => out.push(format!("end: {why}")),
            });
            out
        });
        play(&tx);
        drop(tx);
        thread.join().unwrap()
    }

    fn speak(tx: &std_mpsc::Sender<Input>) {
        tx.send(Input::Audio(vec![1_000; WINDOW * 20], epoch_ms())).unwrap();
    }

    /// Windows sends no audio while nothing plays.
    #[test]
    fn audio_that_stops_coming_is_a_pause_like_any_other() {
        let heard = cues(&[0.1, 0.9], |tx| {
            speak(tx);
            std::thread::sleep(IDLE * 2);
            speak(tx);
            std::thread::sleep(IDLE * 2);
        });
        assert_eq!(
            heard,
            ["start", "pause", "verdict 0.1", "resume", "pause", "verdict 0.9", "may end", "end: the recognizer was stopped"]
        );
    }

    #[test]
    fn a_mute_ends_the_turn_at_once() {
        let heard = cues(&[], |tx| {
            speak(tx);
            tx.send(Input::Muted).unwrap();
        });
        assert_eq!(heard, ["start", "end: the side was muted"]);
    }
}
