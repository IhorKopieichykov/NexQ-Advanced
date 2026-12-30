//! Models that take the audio as it comes and write as they go. What they wrote
//! they don't change any more.
//!
//! [`OrtStreamingSTT`] runs Nemotron and the Zipformers through ONNX Runtime on a
//! thread of its own; GigaAM has a provider of its own.

pub mod fbank;
pub mod gigaam;
mod nemotron;
mod zipformer;

use async_trait::async_trait;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::Arc;
use tauri::AppHandle;
use tokio::sync::mpsc;

use crate::audio::AudioChunk;
use crate::stt::provider::{STTProvider, STTProviderType, SttEvent};

use super::downloads::model_discovery::{discover_model_files, ModelFiles};
use super::runtime::onnx::{load_session, load_tokens};
use super::runtime::probe::ModelProbe;
use super::runtime::threads::{session_threads, LocalSession};
use super::runtime::worker::{AudioMessage, Worker};

pub struct OrtStreamingSTT {
    model_dir: PathBuf,
    language: String,
    /// The language setting as given ("pt-BR"), for models that take a locale prompt.
    prompt_language: String,
    is_streaming: bool,
    result_tx: Option<mpsc::Sender<SttEvent>>,
    stop_flag: Arc<AtomicBool>,
    audio_tx: Option<std::sync::mpsc::Sender<AudioMessage>>,
    inference_thread: Option<std::thread::JoinHandle<()>>,
    segment_counter: u64,
    app_handle: Option<AppHandle>,
    /// Counts this provider as a live local session (decides the thread count).
    _local_session: LocalSession,
    probe: Arc<ModelProbe>,
}

impl OrtStreamingSTT {
    pub fn new(model_dir: PathBuf) -> Self {
        Self {
            model_dir,
            language: "en".to_string(),
            prompt_language: "en".to_string(),
            is_streaming: false,
            result_tx: None,
            stop_flag: Arc::new(AtomicBool::new(false)),
            audio_tx: None,
            inference_thread: None,
            segment_counter: 0,
            app_handle: None,
            _local_session: LocalSession::register(),
            probe: Arc::new(ModelProbe::default()),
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
impl STTProvider for OrtStreamingSTT {
    fn provider_name(&self) -> &str {
        "ORT Streaming"
    }

    fn provider_type(&self) -> STTProviderType {
        STTProviderType::OrtStreaming
    }

    async fn start_stream(
        &mut self,
        result_tx: mpsc::Sender<SttEvent>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if self.is_streaming {
            return Err("Stream already active".into());
        }

        let files = discover_model_files(&self.model_dir)
            .map_err(|e| format!("Model discovery failed in {}: {}", self.model_dir.display(), e))?;
        log::info!(
            "OrtStreamingSTT: Discovered models in {} — encoder={}, decoder={}, joiner={}",
            self.model_dir.display(),
            files.encoder.file_name().unwrap_or_default().to_string_lossy(),
            files.decoder.file_name().unwrap_or_default().to_string_lossy(),
            files.joiner.file_name().unwrap_or_default().to_string_lossy(),
        );

        self.stop_flag.store(false, AtomicOrdering::SeqCst);

        let (audio_tx, audio_rx) = std::sync::mpsc::channel::<AudioMessage>();
        self.audio_tx = Some(audio_tx);
        self.result_tx = Some(result_tx.clone());

        self.probe.reset();
        let worker = Worker {
            language: self.language.clone(),
            prompt_language: self.prompt_language.clone(),
            stop: Arc::clone(&self.stop_flag),
            audio: audio_rx,
            results: result_tx,
            segment: self.segment_counter,
            app: self.app_handle.clone(),
            threads: session_threads(),
            probe: Arc::clone(&self.probe),
        };
        log::info!("OrtStreamingSTT: {} threads", worker.threads);

        let thread = std::thread::Builder::new()
            .name(format!("ort-stt-inference-{}", crate::stt::local::runtime::lat_probe::tag()))
            .spawn(move || {
                if let Err(error) = run(&files, &worker) {
                    worker.log("error", &error);
                }
            })?;

        self.inference_thread = Some(thread);
        self.is_streaming = true;

        log::info!("OrtStreamingSTT: Stream started");
        Ok(())
    }

    async fn feed_audio(
        &mut self,
        chunk: AudioChunk,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if !self.is_streaming {
            return Ok(());
        }

        if chunk.pcm_data.is_empty() {
            return Ok(());
        }

        if let Some(ref tx) = self.audio_tx {
            if tx.send(AudioMessage::samples(chunk.pcm_data)).is_err() {
                log::warn!("OrtStreamingSTT: Audio channel closed");
                self.is_streaming = false;
            }
        }

        Ok(())
    }

    async fn stop_stream(&mut self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if !self.is_streaming {
            return Ok(());
        }

        log::info!("OrtStreamingSTT: Stopping stream");

        self.stop_flag.store(true, AtomicOrdering::SeqCst);

        // Send stop signal and drop channel
        if let Some(tx) = self.audio_tx.take() {
            let _ = tx.send(AudioMessage::Stop);
        }

        // Wait for inference thread
        if let Some(thread) = self.inference_thread.take() {
            let _ = thread.join();
        }

        self.is_streaming = false;
        self.result_tx = None;

        log::info!("OrtStreamingSTT: Stream stopped");
        Ok(())
    }

    async fn test_connection(&self) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        match discover_model_files(&self.model_dir) {
            Ok(_) => Ok(true),
            Err(e) => Err(format!("Model files not found: {}", e).into()),
        }
    }

    fn set_language(&mut self, language: &str) {
        self.language = language
            .split('-')
            .next()
            .unwrap_or(language)
            .to_string();
        self.prompt_language = language.to_string();
        log::info!("OrtStreamingSTT: Language set to {}", self.language);
    }
}

/// Loads the model and runs it until stopped.
fn run(files: &ModelFiles, worker: &Worker) -> Result<(), String> {
    let threads = threads_for(&files.encoder, worker.threads);
    let encoder = load_session(&files.encoder, threads).map_err(|e| format!("Encoder load failed: {e}"))?;
    run_loaded(encoder, files, threads, worker)
}

/// The same for an encoder that had to be loaded to see what it is.
pub(super) fn run_loaded(
    mut encoder: ort::session::Session, files: &ModelFiles, threads: usize, worker: &Worker,
) -> Result<(), String> {
    let tokens = load_tokens(&files.tokens).map_err(|e| format!("Failed to load tokens: {e}"))?;
    worker.log("info", &format!("Loaded {} tokens", tokens.len()));
    let mut decoder = load_session(&files.decoder, threads).map_err(|e| format!("Decoder load failed: {e}"))?;
    let mut joiner = load_session(&files.joiner, threads).map_err(|e| format!("Joiner load failed: {e}"))?;

    // Every session is loaded; the guard marks the model gone when this thread ends.
    let _resident = worker.probe.mark_loaded();
    if encoder.inputs().iter().any(|input| input.name() == "cache_last_channel") {
        nemotron::run(&mut encoder, &mut decoder, &mut joiner, &tokens, worker)
            .map_err(|e| format!("Nemotron streaming inference failed: {e}"))
    } else {
        zipformer::run(&mut encoder, &mut decoder, &mut joiner, &tokens, worker)
    }
}

/// Intra-op threads for the models in `encoder_path`'s directory. Most models
/// use `session_threads` (4 for a lone session, 2 each when You and Them both run;
/// `NEXQ_ORT_THREADS` overrides). The 0.6B Nemotron streaming models are heavier:
/// each side gets half the cores (at most 4, at least 1).
pub(super) fn threads_for(encoder_path: &std::path::Path, session_threads: usize) -> usize {
    if std::env::var("NEXQ_ORT_THREADS").ok().and_then(|v| v.trim().parse::<usize>().ok()).is_some_and(|n| n > 0) {
        return session_threads;
    }
    let is_nemotron = encoder_path
        .parent()
        .and_then(|dir| dir.file_name())
        .is_some_and(|name| name.to_string_lossy().to_lowercase().contains("nemotron"));
    if !is_nemotron {
        return session_threads;
    }
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    (cores / 2).clamp(1, 4)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::AudioSource;
    use crate::stt::provider::ReceiveTranscripts;

    #[test]
    fn nemotron_gets_half_the_cores_and_the_other_models_keep_the_session_threads() {
        if std::env::var_os("NEXQ_ORT_THREADS").is_some() {
            return; // an override is in force
        }
        let zipformer = std::path::Path::new("models/sherpa-onnx-streaming-zipformer-en-2023-06-26/encoder.onnx");
        assert_eq!(threads_for(zipformer, 4), 4);
        assert_eq!(threads_for(zipformer, 2), 2, "two sides at once: the session count wins");
        let nemotron = std::path::Path::new("models/sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25/encoder.int8.onnx");
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        assert_eq!(threads_for(nemotron, 2), (cores / 2).clamp(1, 4));
    }

    /// Streams a 16 kHz mono WAV through the provider in 100 ms chunks, like a
    /// meeting does, and prints what comes back. Needs a downloaded streaming
    /// model (Zipformer, Nemotron):
    ///
    /// `NEXQ_STREAMING_DIR=<model dir> NEXQ_TEST_WAV=<wav> cargo test --lib transcribes_a_wav -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn transcribes_a_wav_like_a_meeting() {
        let dir = std::env::var("NEXQ_STREAMING_DIR").expect("set NEXQ_STREAMING_DIR");
        let wav = std::env::var("NEXQ_TEST_WAV").expect("set NEXQ_TEST_WAV");
        crate::ort_runtime::ensure_loaded().expect("ONNX Runtime");
        let samples: Vec<i16> = hound::WavReader::open(&wav)
            .expect("wav")
            .into_samples::<i16>()
            .map(|s| s.expect("sample"))
            .collect();

        let texts = tokio::runtime::Runtime::new().unwrap().block_on(async {
            let mut stt = OrtStreamingSTT::new(PathBuf::from(dir));
            // `NEXQ_STT_LANGUAGE=auto` checks that Auto-detect leaves the language tag empty.
            let language = std::env::var("NEXQ_STT_LANGUAGE").ok();
            if let Some(language) = &language {
                stt.set_language(language);
            }
            let (tx, mut rx) = mpsc::channel(256);
            stt.start_stream(tx).await.expect("start");
            for chunk in samples.chunks(1600) {
                let chunk = AudioChunk { pcm_data: chunk.to_vec(), source: AudioSource::System, timestamp_ms: 0, is_speech: true };
                stt.feed_audio(chunk).await.expect("feed");
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            // Let it see the pause, then stop (which flushes the rest).
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            stt.stop_stream().await.expect("stop");
            let mut texts = Vec::new();
            while let Ok(result) = rx.try_transcript() {
                println!("language tag: {:?}", result.language);
                if language.as_deref() == Some("auto") {
                    assert_eq!(result.language, None, "Auto-detect must not tag a line with a language");
                }
                texts.push(result.text);
            }
            texts
        });
        println!("{} results: {:#?}", texts.len(), texts);
        assert!(texts.iter().any(|t| !t.trim().is_empty()), "no transcript");
    }

    /// The text of `struct <name> { ... }` in a source file.
    fn struct_body<'a>(source: &'a str, header: &str) -> &'a str {
        let start = source.find(header).unwrap_or_else(|| panic!("no {header}"));
        let end = source[start..].find("\n}").unwrap() + start;
        &source[start..end]
    }

    /// The live models load when a meeting's stream starts and free when it stops because the
    /// providers do not own them: the sessions are created inside the inference thread, which
    /// ends (and drops them) when the stream stops. This pins that shape so nobody caches a
    /// model in the provider without noticing it would then stay loaded between meetings.
    #[test]
    fn live_providers_hold_no_model_between_meetings() {
        let ort = include_str!("mod.rs");
        // `LocalSession` only counts the provider as a live local session (for the thread count); it is no model.
        let provider = struct_body(ort, "pub struct OrtStreamingSTT {").replace("LocalSession", "");
        let provider = provider.as_str();
        for forbidden in ["Session", "Tensor", "EncoderStateManager"] {
            assert!(!provider.contains(forbidden), "OrtStreamingSTT holds {forbidden}");
        }
        let whisper = include_str!("../whisper_cpp/mod.rs");
        let provider = struct_body(whisper, "pub struct WhisperCppSTT {");
        for forbidden in ["WhisperContext", "WhisperState"] {
            assert!(!provider.contains(forbidden), "WhisperCppSTT holds {forbidden}");
        }
        // The voice detector is dropped with the stream, not kept by the provider.
        assert!(whisper.contains("self.tracker = None;"));
        // The thread is joined before stop_stream returns, so the model is gone by then.
        assert!(ort.contains("let _ = thread.join();"));
    }

    /// With a real model: it is in memory while the stream runs and gone when it stops.
    /// `NEXQ_NEMOTRON_DIR=<extracted archive> cargo test --lib a_real_model_loads -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "needs a downloaded model and the ONNX Runtime DLL"]
    async fn a_real_model_loads_per_stream_and_is_freed_when_the_stream_stops() {
        let dir = PathBuf::from(std::env::var("NEXQ_NEMOTRON_DIR").expect("set NEXQ_NEMOTRON_DIR"));
        let mut stt = OrtStreamingSTT::new(dir);
        let probe = stt.probe();
        assert!(!probe.is_resident(), "nothing is loaded before the meeting");
        let (tx, _rx) = mpsc::channel(64);
        stt.start_stream(tx).await.unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while !probe.is_resident() {
            assert!(std::time::Instant::now() < deadline, "the model did not load: {:?}", probe.error());
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        stt.stop_stream().await.unwrap();
        assert!(!probe.is_resident(), "stop_stream returns only after the model is freed");
        // The next meeting loads it again.
        let (tx, _rx) = mpsc::channel(64);
        stt.start_stream(tx).await.unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while !probe.is_resident() {
            assert!(std::time::Instant::now() < deadline, "the model did not reload");
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        stt.stop_stream().await.unwrap();
        assert!(!probe.is_resident());
    }
}
