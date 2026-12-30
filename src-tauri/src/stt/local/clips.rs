//! Whole recordings through a local ONNX model: voice notes, imports, and the check
//! of a model on this PC. Speech is cut at its pauses and each piece is recognized;
//! nobody waits for a turn or a sentence here, as they do in a meeting.

use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::Arc;

use tokio::sync::mpsc;

use crate::stt::provider::{SttEvent, TranscriptResult};
use crate::stt::time::SAMPLE_RATE;

use super::buffered::{self, BufferedModel};
use super::downloads::model_discovery::{discover, DiscoveredModel};
use super::parakeet::{ctc::Ctc, tdt};
use super::runtime::onnx::load_session;
use super::runtime::probe::ModelProbe;
use super::runtime::threads::session_threads;
use super::runtime::worker::{AudioMessage, Worker, SYNCED};
use super::segmenter::{segment_loop, SegmenterConfig};
use super::streaming;

/// The clip's thread: loads the model and runs it over the audio. `partials` also decodes
/// each piece while it grows, as a live side would.
fn run(model: DiscoveredModel, worker: &Worker, partials: bool) {
    if let Err(error) = run_model(model, worker, partials) {
        worker.log("error", &error);
    }
}

fn run_model(model: DiscoveredModel, worker: &Worker, partials: bool) -> Result<(), String> {
    let mut model: Box<dyn BufferedModel> = match model {
        DiscoveredModel::Ctc(files) => Box::new(Ctc::load(&files, worker.threads)?),
        DiscoveredModel::Transducer(files) => {
            let threads = streaming::threads_for(&files.encoder, worker.threads);
            let encoder = load_session(&files.encoder, threads).map_err(|e| format!("Encoder load failed: {e}"))?;
            if !tdt::is_tdt(&encoder) {
                return streaming::run_loaded(encoder, &files, threads, worker);
            }
            Box::new(tdt::Tdt::with_encoder(encoder, &files, threads)?)
        }
    };
    let _resident = worker.probe.mark_loaded();
    let cfg = SegmenterConfig { partials, redecode_collapsed_partial: true, ..SegmenterConfig::default() };
    segment_loop(&worker.stop, &worker.audio, &worker.results, worker.segment, &worker.language, cfg, |audio, last| {
        Ok(buffered::text(&model.recognize(audio, audio.len(), last)?))
    })
}

/// Runs a whole clip through the model in one go, the way a meeting would feed it but as
/// fast as the model can take it, and measures how long loading and decoding took. Used to
/// check a model on import and to time it on this PC. Blocks until the clip is done.
pub fn transcribe_clip(
    model_dir: &std::path::Path,
    language: &str,
    samples: &[i16],
) -> Result<super::downloads::validate::ClipRun, String> {
    let run = transcribe_clip_results(model_dir, language, samples)?;
    let mut lines = ClipLines::default();
    run.results.iter().for_each(|result| lines.take(result));
    Ok(super::downloads::validate::ClipRun {
        text: lines.finish().join(" "),
        load_secs: run.load_secs,
        decode_secs: run.decode_secs,
        audio_secs: run.audio_secs,
    })
}

/// The lines of a clip, gathered from everything the engine sends.
#[derive(Default)]
struct ClipLines {
    finals: Vec<String>,
    /// The line still being worked out: kept if no final replaces it.
    interim: String,
}

impl ClipLines {
    fn take_event(&mut self, event: SttEvent) {
        if let Some(result) = event.transcript() {
            self.take(&result);
        }
    }

    fn take(&mut self, result: &TranscriptResult) {
        let text = result.text.trim();
        if result.is_interim_clear() {
            self.interim.clear();
        } else if result.is_final {
            if !text.is_empty() {
                self.finals.push(text.to_string());
            }
            self.interim.clear();
        } else if !text.is_empty() {
            self.interim = text.to_string();
        }
    }

    fn finish(mut self) -> Vec<String> {
        if !self.interim.is_empty() {
            self.finals.push(self.interim);
        }
        self.finals
    }
}

/// Silence fed after the last audio of a live clip: the transducer loop works in whole chunks, so
/// this pushes the last words through it.
const LIVE_CLOSING_SILENCE: usize = SAMPLE_RATE;
/// Pieces of audio (100 ms each from [`LiveClip::push`]) the engine may have waiting. `push` waits
/// past that, so its caller knows how far behind the engine is.
const LIVE_QUEUE: usize = 10;

/// A clip decoded while it is still being recorded: audio goes in as it comes, and the lines come
/// out after the last of it. Unlike [`STTProvider::stop_stream`], which drops what is still queued,
/// [`LiveClip::finish`] decodes every sample. Not counted as a live local session: a meeting that
/// starts while a voice note is finishing keeps its threads.
pub(crate) struct LiveClip {
    abort: Arc<AtomicBool>,
    audio: std::sync::mpsc::SyncSender<AudioMessage>,
    results: mpsc::Receiver<SttEvent>,
    thread: std::thread::JoinHandle<()>,
    probe: Arc<ModelProbe>,
    lines: ClipLines,
}

impl LiveClip {
    /// Starts loading the model on a thread of its own and returns at once. Setting `abort` drops
    /// what is queued and ends the thread.
    pub(crate) fn start(model_dir: &std::path::Path, language: &str, abort: Arc<AtomicBool>) -> Result<Self, String> {
        let discovered = discover(model_dir).map_err(|e| format!("Model discovery failed in {}: {}", model_dir.display(), e))?;
        let (audio, audio_rx) = std::sync::mpsc::sync_channel::<AudioMessage>(LIVE_QUEUE);
        let (result_tx, results) = mpsc::channel::<SttEvent>(1_024);
        let probe = Arc::new(ModelProbe::default());
        let worker = Worker {
            language: language.split('-').next().unwrap_or(language).to_string(),
            prompt_language: language.to_string(),
            stop: Arc::clone(&abort),
            audio: audio_rx,
            results: result_tx,
            segment: 0,
            app: None,
            threads: session_threads(),
            probe: Arc::clone(&probe),
        };
        let thread = std::thread::Builder::new()
            .name("ort-live-clip".to_string())
            .spawn(move || {
                run(discovered, &worker, false);
            })
            .map_err(|e| format!("Could not start the speech engine: {e}"))?;
        Ok(Self { abort, audio, results, thread, probe, lines: ClipLines::default() })
    }

    /// Hands the engine more audio; waits while it is about a second behind. Fails when the
    /// engine has stopped (its model didn't load, say).
    pub(crate) fn push(&mut self, samples: &[i16]) -> Result<(), String> {
        // Taken as they come: a full channel would block the engine on its next line.
        while let Ok(event) = self.results.try_recv() {
            self.lines.take_event(event);
        }
        self.audio.send(AudioMessage::samples(samples.to_vec())).map_err(|_| self.why_stopped())
    }

    /// Decodes what is still queued, closes the last line and gives the lines.
    pub(crate) fn finish(mut self) -> Result<Vec<String>, String> {
        for piece in vec![0i16; LIVE_CLOSING_SILENCE].chunks(1_600) {
            self.push(piece)?;
        }
        self.audio.send(AudioMessage::Stop).map_err(|_| self.why_stopped())?;
        // The lines of the tail, while the thread works through it.
        while let Some(event) = self.results.blocking_recv() {
            self.lines.take_event(event);
        }
        self.thread.join().map_err(|_| "The speech model crashed".to_string())?;
        match self.probe.error() {
            Some(error) => Err(error),
            None if self.probe.loaded_at().is_none() => Err("The model could not be loaded".to_string()),
            None => Ok(self.lines.finish()),
        }
    }

    /// Like [`LiveClip::push`] without waiting: false while the engine has no room.
    pub(crate) fn try_push(&mut self, samples: &[i16]) -> Result<bool, String> {
        self.try_send(AudioMessage::samples(samples.to_vec()))
    }

    /// Marks the end of a stretch of the clip, whose lines [`LiveClip::try_lines`] then gives;
    /// false while there is no room. One mark at a time.
    pub(crate) fn try_mark(&mut self) -> Result<bool, String> {
        self.try_send(AudioMessage::Sync)
    }

    fn try_send(&mut self, message: AudioMessage) -> Result<bool, String> {
        // No mark is waiting for its answer while audio is being sent.
        while let Ok(event) = self.results.try_recv() {
            self.lines.take_event(event);
        }
        match self.audio.try_send(message) {
            Ok(()) => Ok(true),
            Err(std::sync::mpsc::TrySendError::Full(_)) => Ok(false),
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => Err(self.why_stopped()),
        }
    }

    /// The lines since the last mark, once every sample before this one is decoded.
    pub(crate) fn try_lines(&mut self) -> Result<Option<Vec<String>>, String> {
        loop {
            match self.results.try_recv().map(SttEvent::transcript) {
                Ok(None) => {}
                Ok(Some(result)) if result.segment_id.as_deref() == Some(SYNCED) => return Ok(Some(std::mem::take(&mut self.lines).finish())),
                Ok(Some(result)) => self.lines.take(&result),
                Err(mpsc::error::TryRecvError::Empty) => return Ok(None),
                Err(mpsc::error::TryRecvError::Disconnected) => return Err(self.why_stopped()),
            }
        }
    }

    /// Whether the model was loaded.
    pub(crate) fn loaded(&self) -> bool {
        self.probe.loaded_at().is_some()
    }

    /// Drops what is queued and waits for the engine to let go of the model.
    pub(crate) fn stop(self) {
        let Self { abort, audio, results, thread, .. } = self;
        abort.store(true, AtomicOrdering::SeqCst);
        drop(audio);
        drop(results); // a line it is sending must not wait for a reader
        let _ = thread.join();
    }

    fn why_stopped(&self) -> String {
        self.probe.error().unwrap_or_else(|| "The speech model stopped".to_string())
    }
}

/// What the segmenter did with each segment of the last clip (test builds only).
#[cfg(test)]
pub(crate) fn take_segment_trace() -> Vec<super::segmenter::trace::Entry> {
    super::segmenter::trace::take()
}

/// Everything the engine sent while it worked through a clip, in order, and the timings.
pub(crate) struct ClipResults {
    pub results: Vec<TranscriptResult>,
    pub load_secs: f64,
    pub decode_secs: f64,
    pub audio_secs: f64,
}

/// `transcribe_clip`, but returning every result (interim lines, finals and clears) instead of
/// one text, so a test can look at the segments.
pub(crate) fn transcribe_clip_results(
    model_dir: &std::path::Path,
    language: &str,
    samples: &[i16],
) -> Result<ClipResults, String> {
    let discovered = discover(model_dir)
        .map_err(|e| format!("Model discovery failed in {}: {}", model_dir.display(), e))?;

    // Everything is queued first, with Stop last: the thread works through all of it
    // (the stop flag, which drops queued audio, stays unset).
    let (audio_tx, audio_rx) = std::sync::mpsc::channel::<AudioMessage>();
    for chunk in samples.chunks(1_600) {
        audio_tx.send(AudioMessage::samples(chunk.to_vec())).map_err(|e| e.to_string())?;
    }
    audio_tx.send(AudioMessage::Stop).map_err(|e| e.to_string())?;
    let (result_tx, mut result_rx) = mpsc::channel::<SttEvent>(8_192);

    let probe = Arc::new(ModelProbe::default());
    let worker = Worker {
        language: language.to_string(),
        prompt_language: language.to_string(),
        stop: Arc::new(AtomicBool::new(false)),
        audio: audio_rx,
        results: result_tx,
        segment: 0,
        app: None,
        threads: session_threads(),
        probe: Arc::clone(&probe),
    };
    let started = std::time::Instant::now();
    let thread = std::thread::Builder::new()
        .name("ort-clip-check".to_string())
        .spawn(move || run(discovered, &worker, true))
        .map_err(|e| format!("Could not start the check: {e}"))?;
    thread.join().map_err(|_| "The model crashed while it was being checked".to_string())?;
    let finished = std::time::Instant::now();

    let loaded_at = probe.loaded_at().ok_or_else(|| {
        probe.error().unwrap_or_else(|| "The model could not be loaded".to_string())
    })?;
    if let Some(error) = probe.error() {
        return Err(error);
    }

    let mut results = Vec::new();
    while let Ok(event) = result_rx.try_recv() {
        results.extend(event.transcript());
    }
    Ok(ClipResults {
        results,
        load_secs: loaded_at.duration_since(started).as_secs_f64(),
        decode_secs: finished.duration_since(loaded_at).as_secs_f64(),
        audio_secs: samples.len() as f64 / SAMPLE_RATE as f64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stt::local::downloads::custom_models::test_support::*;

    #[test]
    fn a_model_that_cannot_run_fails_with_a_message_and_leaves_nothing_loaded() {
        let root = temp_dir("clip-fail");
        single_dir(&root.join("m"), &["audio_signal", "length"]);
        let error = transcribe_clip(&root.join("m"), "en", &vec![0i16; 16_000]).unwrap_err();
        assert!(!error.trim().is_empty(), "{error}");
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(transcribe_clip(&empty, "en", &[0i16; 160]).unwrap_err().contains("discovery failed"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// With a real model: the import check decodes the bundled clip, and the speed check times it.
    #[test]
    #[ignore = "needs a downloaded model and the ONNX Runtime DLL"]
    fn a_real_model_passes_the_import_check_and_gets_a_speed() {
        use crate::stt::local::downloads::validate;
        let dir = std::path::PathBuf::from(std::env::var("NEXQ_NEMOTRON_DIR").expect("set NEXQ_NEMOTRON_DIR"));
        let run = validate::check_decodes(&dir).expect("decodes the validation clip");
        println!("import check text: {}", run.text);
        assert!(run.text.to_lowercase().contains("lamps"), "{}", run.text);
        let timed = validate::run_clip(&dir, &validate::speed_clip()).unwrap();
        let check = validate::SpeedCheck::from_run("ort_streaming", "nemotron", true, &timed).unwrap();
        println!("speed text: {}\nrtf {:.3} load {:.1}s decode {:.1}s -> {:?}", timed.text, check.rtf, check.load_secs, check.decode_secs, check.verdict);
        assert!(timed.text.to_lowercase().contains("hester") || timed.text.to_lowercase().contains("consequence"), "{}", timed.text);
    }
}
