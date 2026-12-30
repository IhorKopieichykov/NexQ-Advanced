//! Turns decoded audio into lines with whichever provider the user picked.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use tokio::runtime::Handle;

use super::chunking::{speech_spans, speech_windows};
use super::cloud::{self, DeepgramRequest};
use super::local;
use super::{Check, FileSegment};
use crate::jobs::engine::JobError;
use crate::user_error::UserError;

/// A provider, ready to take a file.
#[derive(Debug)]
pub enum FileProvider {
    /// A Parakeet model on this PC.
    Local { model_dir: PathBuf },
    Deepgram(DeepgramRequest),
}

impl FileProvider {
    /// The audio leaves this PC.
    pub fn sends_audio_away(&self) -> bool {
        matches!(self, FileProvider::Deepgram(_))
    }

    /// The provider tells the speakers apart by itself.
    pub fn tells_speakers_apart(&self) -> bool {
        matches!(self, FileProvider::Deepgram(_))
    }
}

/// The transcript of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcribed {
    pub lines: Vec<FileSegment>,
    /// The speakers in `lines` come from the provider.
    pub diarized: bool,
}

/// The stretches of speech of `samples`, found with the voice detector (the energy one when Silero does not load).
fn spans_of(samples: &[i16], check: Check<'_>) -> Result<Vec<super::chunking::Span>, JobError> {
    check()?;
    let mut vad = crate::stt::vad::create();
    let flags = speech_windows(samples, vad.as_mut());
    check()?;
    Ok(speech_spans(samples, &flags))
}

/// Transcribes `samples` (16 kHz mono). Blocking: it waits on `handle`'s runtime for the
/// network and the engines, so call it from a blocking thread.
pub fn transcribe(
    handle: &Handle,
    provider: &FileProvider,
    samples: &[i16],
    language: &str,
    check: Check<'_>,
    progress: &(dyn Fn(f64) + Sync),
) -> Result<Transcribed, JobError> {
    match provider {
        FileProvider::Local { model_dir } => {
            let spans = spans_of(samples, check)?;
            let engine = crate::stt::local::clips::LiveClip::start(model_dir, language, Arc::new(AtomicBool::new(false)))
                .map_err(|e| JobError::Failed(UserError::because("import.modelStartFailed", e)))?;
            let lines = local::drive(Box::new(engine), samples, &spans, local::STALL, check, progress)?;
            Ok(Transcribed { lines, diarized: false })
        }
        FileProvider::Deepgram(request) => {
            let client = crate::net::client();
            // Ogg Opus, not a WAV: the upload is a tenth of the size and no second copy of the audio is held.
            let opus = crate::audio::encoder::encode_mono_samples_to_opus(samples).map_err(|e| JobError::Failed(UserError::because("import.uploadPrepareFailed", e)))?;
            let lines = handle.block_on(cloud::deepgram(&client, request, opus, check, progress))?;
            Ok(Transcribed { lines, diarized: true })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::mock_http::{serve, Reply};
    use super::*;

    fn tone(secs: f64) -> Vec<i16> {
        (0..(16_000.0 * secs) as usize).map(|n| ((n as f64 * 0.3).sin() * 5000.0) as i16).collect()
    }

    async fn run(provider: FileProvider, samples: Vec<i16>) -> Result<Transcribed, JobError> {
        let handle = Handle::current();
        tokio::task::spawn_blocking(move || transcribe(&handle, &provider, &samples, "en-US", &|| Ok(()), &|_| {})).await.unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn deepgram_is_called_once_and_its_speakers_are_kept() {
        let mock = serve(|_, _| Reply::json(200, r#"{"results":{"utterances":[{"start":0.0,"end":1.0,"transcript":"Hi","speaker":0},{"start":1.0,"end":2.0,"transcript":"Hello","speaker":1}]}}"#)).await;
        let provider = FileProvider::Deepgram(DeepgramRequest { base_url: mock.base.clone(), api_key: "k".into(), language: "en-US".into(), keyterms: vec![] });
        assert!(provider.sends_audio_away() && provider.tells_speakers_apart());
        let out = run(provider, tone(2.0)).await.unwrap();
        // The upload is Ogg Opus, far smaller than the WAV of the same audio.
        let sent = mock.request(0);
        assert_eq!(sent.headers.get("content-type").map(String::as_str), Some("audio/ogg"));
        assert_eq!(&sent.body[..4], b"OggS");
        assert!(sent.body.windows(8).any(|w| w == b"OpusHead"));
        assert!(sent.body.len() < tone(2.0).len() * 2 / 4, "{} bytes", sent.body.len());
        assert!(out.diarized);
        assert_eq!(out.lines.iter().map(|l| l.speaker).collect::<Vec<_>>(), [Some(1), Some(2)]);
        assert_eq!(mock.count(), 1);
    }

    #[test]
    fn a_local_model_keeps_the_audio_on_this_pc() {
        assert!(!FileProvider::Local { model_dir: PathBuf::new() }.sends_audio_away());
    }
}
