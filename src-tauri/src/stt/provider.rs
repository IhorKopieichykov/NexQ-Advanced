// Sub-PRD 4: STT Provider trait and types

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::audio::AudioChunk;

/// What a provider sends on its one channel, in the order it happened.
#[derive(Debug)]
pub enum SttEvent {
    Transcript(TranscriptResult),
    Turn(ProviderTurn),
    /// The speaker tags that follow are counted anew (a new connection): "S2"
    /// may be someone else than before.
    SpeakersRenumbered,
}

impl From<TranscriptResult> for SttEvent {
    fn from(result: TranscriptResult) -> Self {
        SttEvent::Transcript(result)
    }
}

impl From<ProviderTurn> for SttEvent {
    fn from(turn: ProviderTurn) -> Self {
        SttEvent::Turn(turn)
    }
}

impl SttEvent {
    /// The transcript, for a reader that has no use for turns.
    pub fn transcript(self) -> Option<TranscriptResult> {
        match self {
            SttEvent::Transcript(result) => Some(result),
            SttEvent::Turn(_) | SttEvent::SpeakersRenumbered => None,
        }
    }
}

/// Reading only the transcripts off a provider's channel.
#[cfg(test)]
pub(crate) trait ReceiveTranscripts {
    fn try_transcript(&mut self) -> Result<TranscriptResult, mpsc::error::TryRecvError>;
    async fn recv_transcript(&mut self) -> Option<TranscriptResult>;
}

#[cfg(test)]
impl ReceiveTranscripts for mpsc::Receiver<SttEvent> {
    fn try_transcript(&mut self) -> Result<TranscriptResult, mpsc::error::TryRecvError> {
        loop {
            if let SttEvent::Transcript(result) = self.try_recv()? {
                return Ok(result);
            }
        }
    }

    async fn recv_transcript(&mut self) -> Option<TranscriptResult> {
        loop {
            if let SttEvent::Transcript(result) = self.recv().await? {
                return Some(result);
            }
        }
    }
}

/// What a provider that finds the turns itself (Deepgram Flux, Cartesia, `BufferedStt`) says
/// about the speaker's turn. It only reports; `pipeline::side::turns` keeps the
/// turn. Texts are the whole turn so far and may be empty; times are epoch ms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderTurn {
    Started { text: String, start_ms: u64 },
    /// `confirmed`: how many bytes of the text will not change any more, from a
    /// provider that tells. Only sentences in that part are complete.
    Updated { text: String, start_ms: u64, confirmed: Option<usize> },
    /// The speaker has probably finished; `Resumed` may withdraw it.
    EagerEnd { text: String, start_ms: u64, end_ms: Option<u64> },
    Resumed,
    Ended { text: String, start_ms: u64, end_ms: Option<u64> },
    /// The stream can't say how the open turn ended.
    Cut,
}

/// Result emitted by an STT provider for each recognition event. A final result
/// is a piece of text that stays, not the end of a thought.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptResult {
    pub text: String,
    pub is_final: bool,
    pub confidence: f32,
    pub timestamp_ms: u64,
    pub speaker: Option<String>,
    pub language: Option<String>,
    /// Optional segment ID — when set, the IPC layer uses this directly
    /// instead of generating one from a counter. Used by dual-pass whisper.cpp.
    #[serde(skip)]
    pub segment_id: Option<String>,
    /// How long the recognized speech lasts (ms from `timestamp_ms`), when
    /// the provider reports it (Deepgram). Used to measure pauses from the
    /// end of a final rather than its start.
    #[serde(default)]
    pub duration_ms: Option<u64>,
    /// Diarization tag of the dominant speaker ("S1", "S2"...), when the
    /// provider separates speakers. `speaker` stays the party label.
    #[serde(default)]
    pub speaker_tag: Option<String>,
}

impl TranscriptResult {
    /// Withdraw an unconfirmed hypothesis (without promoting it on a swap).
    pub fn clear_interim() -> Self {
        Self {
            text: String::new(),
            is_final: false,
            confidence: 0.0,
            timestamp_ms: 0,
            speaker: None,
            language: None,
            segment_id: Some("clear_interim".into()),
            duration_ms: None,
            speaker_tag: None,
        }
    }

    pub fn is_interim_clear(&self) -> bool {
        !self.is_final && self.segment_id.as_deref() == Some("clear_interim")
    }
}

/// The in-person speaker id ("speaker_0") of a diarization tag ("S1").
pub fn diarized_speaker_id(tag: &str) -> Option<String> {
    let n: u32 = tag.strip_prefix('S')?.parse().ok()?;
    Some(format!("speaker_{}", n.checked_sub(1)?))
}

/// Runtime configuration for whisper.cpp dual-pass transcription.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DualPassConfig {
    /// Fast-pass chunk duration in seconds (default 1.0)
    pub short_chunk_secs: f32,
    /// Correction-pass chunk duration in seconds (default 3.0)
    pub long_chunk_secs: f32,
    /// Silence duration before finalizing a line (default 1.5)
    pub pause_secs: f32,
}

impl Default for DualPassConfig {
    fn default() -> Self {
        Self {
            short_chunk_secs: 1.0,
            long_chunk_secs: 3.0,
            pause_secs: 1.5,
        }
    }
}

/// Configuration common to all STT providers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct STTProviderConfig {
    pub language: String,
    pub api_key: Option<String>,
}

impl Default for STTProviderConfig {
    fn default() -> Self {
        Self {
            language: "en-US".to_string(),
            api_key: None,
        }
    }
}

/// Supported STT provider types.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum STTProviderType {
    WindowsNative,
    GigaAm,
    Deepgram,
    /// Sub-PRD 9: OpenAI Whisper REST API
    WhisperApi,
    /// Sub-PRD 9: Azure Cognitive Services
    AzureSpeech,
    /// Microsoft's MAI-Transcribe-2-Streaming via the Speech SDK.
    AzureMaiStreaming,
    /// Sub-PRD 9: Groq Whisper
    GroqWhisper,
    /// Frontend-only Web Speech API — never instantiated in Rust.
    /// Exists so per-party config can reference it as a valid STT choice.
    WebSpeech,
    /// Local Whisper.cpp engine — runs inference on a dedicated thread.
    WhisperCpp,
    /// Sherpa-ONNX models: Zipformer in-process, SenseVoice through the sherpa-onnx offline program.
    SherpaOnnx,
    /// Streaming transducers (Nemotron, Zipformer) in-process on ONNX Runtime.
    OrtStreaming,
    /// The Parakeet models (TDT v3, Orukeet, CTC 110M) in-process on ONNX Runtime. They take a
    /// whole piece of audio at a time; `local::buffered` runs them in a meeting.
    ParakeetTdt,
    /// Cartesia ink-preview over WebSocket, with Cartesia's own turn detection.
    Cartesia,
}

impl STTProviderType {
    pub fn as_str(&self) -> &str {
        match self {
            STTProviderType::WindowsNative => "windows_native",
            STTProviderType::GigaAm => "gigaam",
            STTProviderType::Deepgram => "deepgram",
            STTProviderType::WhisperApi => "whisper_api",
            STTProviderType::AzureSpeech => "azure_speech",
            STTProviderType::AzureMaiStreaming => super::cloud::azure_mai_streaming::ID,
            STTProviderType::GroqWhisper => "groq_whisper",
            STTProviderType::WebSpeech => "web_speech",
            STTProviderType::WhisperCpp => "whisper_cpp",
            STTProviderType::SherpaOnnx => "sherpa_onnx",
            STTProviderType::OrtStreaming => "ort_streaming",
            STTProviderType::ParakeetTdt => "parakeet_tdt",
            STTProviderType::Cartesia => "cartesia",
        }
    }

    // Returns an `Option`, not a `Result`, so it cannot be a `FromStr` impl without changing every caller.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "windows_native" => Some(STTProviderType::WindowsNative),
            "gigaam" => Some(STTProviderType::GigaAm),
            "whisper_cpp" => Some(STTProviderType::WhisperCpp),
            "deepgram" => Some(STTProviderType::Deepgram),
            "whisper_api" => Some(STTProviderType::WhisperApi),
            "azure_speech" => Some(STTProviderType::AzureSpeech),
            super::cloud::azure_mai_streaming::ID => Some(STTProviderType::AzureMaiStreaming),
            "groq_whisper" => Some(STTProviderType::GroqWhisper),
            "web_speech" => Some(STTProviderType::WebSpeech),
            "sherpa_onnx" => Some(STTProviderType::SherpaOnnx),
            "ort_streaming" => Some(STTProviderType::OrtStreaming),
            "parakeet_tdt" => Some(STTProviderType::ParakeetTdt),
            "cartesia" => Some(STTProviderType::Cartesia),
            _ => None,
        }
    }
}

/// Trait that all STT providers implement.
/// Each provider receives audio chunks and emits transcript results.
#[async_trait]
pub trait STTProvider: Send + Sync {
    /// Human-readable name for this provider.
    fn provider_name(&self) -> &str;

    /// The provider type identifier.
    fn provider_type(&self) -> STTProviderType;

    /// Start the recognition stream.
    /// `result_tx` is the channel where the provider's events will be sent.
    async fn start_stream(
        &mut self,
        result_tx: mpsc::Sender<SttEvent>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>>;

    /// Feed an audio chunk to the provider for recognition.
    async fn feed_audio(
        &mut self,
        chunk: AudioChunk,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>>;

    /// Stop the recognition stream and clean up resources.
    async fn stop_stream(&mut self) -> Result<(), Box<dyn std::error::Error + Send + Sync>>;

    /// Test whether the provider is available/configured correctly.
    async fn test_connection(&self) -> Result<bool, Box<dyn std::error::Error + Send + Sync>>;

    /// Set the recognition language (e.g., "en-US", "es-ES").
    fn set_language(&mut self, language: &str);

    /// The party was muted or unmuted. A provider that bills for an open
    /// stream can close it while muted. Must not block: the audio loop calls it.
    fn set_muted(&mut self, _muted: bool) {}

    /// Whether the provider sends `ProviderTurn`s itself. For one that
    /// doesn't, turns are made from its results.
    fn reports_turns(&self) -> bool {
        false
    }
}

/// The language to put on a transcript line: the one the user picked, or
/// `None` while Auto-detect is on (the provider didn't report one).
pub fn reported_language(language: &str) -> Option<String> {
    (!language.eq_ignore_ascii_case("auto")).then(|| language.to_string())
}

/// Record a party's mute flag: true when it differs from the state last
/// passed to its provider (`applied`), which is then updated.
pub fn mute_changed(applied: &mut bool, muted: bool) -> bool {
    if *applied == muted {
        return false;
    }
    *applied = muted;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The audio loop tells a provider about mute only when the flag changes.
    #[test]
    fn mute_changes_are_reported_once() {
        let mut applied = false;
        assert!(!mute_changed(&mut applied, false));
        assert!(mute_changed(&mut applied, true));
        assert!(applied);
        assert!(!mute_changed(&mut applied, true));
        assert!(mute_changed(&mut applied, false));
        assert!(!applied);
    }
}
