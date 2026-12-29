// Live recognition with models that take a whole piece of audio (Parakeet TDT, Orukeet)
pub mod buffered;
pub mod gigaam;
pub mod deepgram;
pub mod deepgram_flux;
pub mod fbank;
pub mod lat_probe;
pub mod local_engines;
pub mod local_threads;
pub mod provider;
pub mod whisper_cpp;
pub mod windows_native;
pub mod word_diff;
// Sub-PRD 9: Additional providers
pub mod azure_mai_streaming;
pub mod azure_speech;
pub mod cartesia;
pub mod groq_whisper;
pub mod whisper_api;
// STT Engine Overhaul: New streaming providers
pub mod sherpa_sidecar;
pub mod sherpa_offline;
pub mod ort_streaming;
// Pause-based segment merging for all STT providers
pub mod segment_accumulator;
// Words of one Deepgram result cut into runs of one speaker
pub mod speaker_runs;
// Voice activity detection (Silero, adaptive energy fallback) for the local segmenters
pub mod vad;
#[cfg(test)]
mod eval_harness;

use provider::{STTProvider, STTProviderType};
use crate::user_error::UserError;

/// The error a provider returned as a `UserError`: the one it boxed (a coded message of the
/// provider), else its text (a known sentence gets its code there, anything else stays raw English).
pub fn user_error_of(error: &(dyn std::error::Error + 'static)) -> UserError {
    match error.downcast_ref::<UserError>() {
        Some(coded) => coded.clone(),
        None => UserError::from(error.to_string()),
    }
}

/// Like `user_error_of`, but an error without a code of its own becomes `code` with its text as the `{{reason}}`.
pub fn user_error_or(error: &(dyn std::error::Error + 'static), code: &str) -> UserError {
    let found = user_error_of(error);
    if found.code.is_empty() {
        UserError::because(code, found.message)
    } else {
        found
    }
}

/// A `stt_connection_status` payload (what the status indicators and the start toast read): the
/// provider, the side, the status and the message with its code and values.
pub fn status_json(provider: &str, party: &str, status: &str, error: &UserError) -> serde_json::Value {
    let mut payload = serde_json::json!({
        "provider": provider,
        "party": party,
        "status": status,
        "message": error.message,
    });
    if !error.code.is_empty() {
        payload["code"] = serde_json::json!(error.code);
        if !error.params.is_empty() {
            payload["params"] = serde_json::Value::Object(error.params.clone());
        }
    }
    payload
}

/// Emit an STT debug event to the frontend and log it.
/// Use this for pipeline diagnostics that should appear in the DevLog panel.
pub fn emit_stt_debug(app_handle: &tauri::AppHandle, level: &str, source: &str, message: &str) {
    emit_stt_debug_ex(app_handle, level, source, message, None);
}

/// Emit an STT debug event with optional replace_key for update-in-place entries.
/// When `replace_key` is Some, the frontend will update the last entry with that key
/// instead of appending a new log line. Use this for periodic stats that would spam the log.
pub fn emit_stt_debug_ex(
    app_handle: &tauri::AppHandle,
    level: &str,
    source: &str,
    message: &str,
    replace_key: Option<&str>,
) {
    match level {
        "error" => log::error!("[{}] {}", source, message),
        "warn" => log::warn!("[{}] {}", source, message),
        _ => log::info!("[{}] {}", source, message),
    }
    let mut payload = serde_json::json!({
        "level": level,
        "source": source,
        "message": message,
        "timestamp_ms": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
    });
    if let Some(key) = replace_key {
        payload["replace_key"] = serde_json::json!(key);
    }
    let _ = tauri::Emitter::emit(app_handle, "stt_debug", &payload);
}

/// The speech-to-text settings shared by every meeting: the selected provider,
/// the language, and each cloud provider's keys and options. It also runs the
/// connection test. Providers for a meeting are created per side (see
/// `commands::audio_commands`).
pub struct STTRouter {
    /// The provider type currently active
    active_type: Option<STTProviderType>,
    /// Language setting
    pub(crate) language: String,
    /// Deepgram API key (cached from credential store)
    pub(crate) deepgram_api_key: Option<String>,
    /// Deepgram feature/model configuration
    pub(crate) deepgram_config: deepgram::DeepgramConfig,
    /// OpenAI API key for Whisper API (cached from credential store)
    pub(crate) whisper_api_key: Option<String>,
    /// Optional API key for a custom Whisper endpoint (never the OpenAI key)
    pub(crate) whisper_api_custom_key: Option<String>,
    /// Optional custom OpenAI-compatible base URL for Whisper API (non-secret)
    pub(crate) whisper_api_base_url: Option<String>,
    /// Optional custom model name for Whisper API (non-secret)
    pub(crate) whisper_api_model: Option<String>,
    /// Azure Speech subscription key (cached from credential store)
    pub(crate) azure_speech_key: Option<String>,
    /// Azure Speech region (e.g., "eastus", "westeurope")
    pub(crate) azure_speech_region: Option<String>,
    /// Groq API key for Groq Whisper (cached from credential store)
    pub(crate) groq_whisper_api_key: Option<String>,
    /// Groq Whisper configuration (model, temperature, etc.)
    pub(crate) groq_config: groq_whisper::GroqConfig,
    /// Cartesia API key (cached from credential store)
    pub(crate) cartesia_api_key: Option<String>,
}

impl Default for STTRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl STTRouter {
    pub fn new() -> Self {
        Self {
            active_type: None,
            language: "en-US".to_string(),
            deepgram_api_key: None,
            deepgram_config: deepgram::DeepgramConfig::default(),
            whisper_api_key: None,
            whisper_api_custom_key: None,
            whisper_api_base_url: None,
            whisper_api_model: None,
            azure_speech_key: None,
            azure_speech_region: None,
            groq_whisper_api_key: None,
            groq_config: groq_whisper::GroqConfig::default(),
            cartesia_api_key: None,
        }
    }

    /// Remember which provider is selected.
    pub fn set_provider(&mut self, provider_type: STTProviderType) {
        log::info!("STTRouter: {} selected", provider_type.as_str());
        self.active_type = Some(provider_type);
    }

    /// Set the recognition language.
    pub fn set_language(&mut self, language: &str) {
        self.language = language.to_string();
    }

    /// Set the Deepgram API key.
    pub fn set_deepgram_api_key(&mut self, key: &str) {
        self.deepgram_api_key = Some(key.to_string());
    }

    /// Update the Deepgram feature/model config, used from the next connection.
    pub fn set_deepgram_config(&mut self, config: deepgram::DeepgramConfig) {
        self.deepgram_config = config;
    }

    /// Update the Groq Whisper configuration, used from the next connection.
    pub fn set_groq_config(&mut self, config: groq_whisper::GroqConfig) {
        self.groq_config = config;
    }

    /// Build a Whisper API provider from the cached key, endpoint and model.
    fn build_whisper_api(&self) -> whisper_api::WhisperApiSTT {
        whisper_api::WhisperApiSTT::from_settings(
            self.whisper_api_key.as_deref(),
            self.whisper_api_custom_key.as_deref(),
            self.whisper_api_base_url.as_deref(),
            self.whisper_api_model.as_deref(),
            &self.language,
        )
    }

    /// Cache the Whisper API settings (`None` clears a slot): the OpenAI key,
    /// the optional key for a custom endpoint, the custom base URL and model.
    pub fn set_whisper_api_config(
        &mut self,
        openai_key: Option<&str>,
        custom_key: Option<&str>,
        base_url: Option<&str>,
        model: Option<&str>,
    ) {
        self.whisper_api_key = openai_key.map(str::to_string);
        self.whisper_api_custom_key = custom_key.map(str::to_string);
        self.whisper_api_base_url = base_url.map(str::to_string);
        self.whisper_api_model = model.map(str::to_string);
    }

    /// Set the Azure Speech subscription key.
    pub fn set_azure_speech_key(&mut self, key: &str) {
        self.azure_speech_key = Some(key.to_string());
    }

    /// Set the Azure Speech region.
    pub fn set_azure_speech_region(&mut self, region: &str) {
        self.azure_speech_region = Some(region.to_string());
    }

    /// Set the Groq Whisper API key.
    pub fn set_groq_whisper_api_key(&mut self, key: &str) {
        self.groq_whisper_api_key = Some(key.to_string());
    }

    /// Set the Cartesia API key.
    pub fn set_cartesia_api_key(&mut self, key: &str) {
        self.cartesia_api_key = Some(key.to_string());
    }

    /// Test the connection for a given provider type.
    pub async fn test_provider_connection(
        &self,
        provider_type: &STTProviderType,
    ) -> Result<bool, UserError> {
        // A provider's own coded message (key refused, rate limited) shows as it is; any other failure
        // is "The connection test failed: <reason>".
        let failed = |e: Box<dyn std::error::Error + Send + Sync>| user_error_or(e.as_ref(), "stt.connectionTestFailed");
        let key_missing = |provider: &str| UserError::new("stt.keyMissing").with("provider", provider);
        match provider_type {
            STTProviderType::WebSpeech => {
                // WebSpeech is always available in Chromium-based WebView
                Ok(true)
            }
            STTProviderType::WhisperCpp => {
                // WhisperCpp engine is always available; model availability
                // is checked at capture time.
                Ok(true)
            }
            STTProviderType::WindowsNative => {
                let provider = windows_native::WindowsNativeSTT::new();
                provider
                    .test_connection()
                    .await
                    .map_err(failed)
            }
            STTProviderType::Deepgram => {
                let key = self
                    .deepgram_api_key
                    .as_deref()
                    .ok_or_else(|| key_missing("Deepgram"))?;
                let provider = deepgram::DeepgramSTT::with_api_key(key);
                provider
                    .test_connection()
                    .await
                    .map_err(failed)
            }
            STTProviderType::WhisperApi => {
                // The provider requires a key unless a custom endpoint is set, and
                // its messages are already user-readable (server down, key refused).
                let provider = self.build_whisper_api();
                provider
                    .test_connection()
                    .await
                    .map_err(|e| user_error_of(e.as_ref()))
            }
            STTProviderType::AzureSpeech => {
                let key = self
                    .azure_speech_key
                    .as_deref()
                    .ok_or_else(|| key_missing("Azure Speech"))?;
                let region = self
                    .azure_speech_region
                    .as_deref()
                    .ok_or_else(|| UserError::new("stt.regionMissing").with("provider", "Azure Speech"))?;
                let provider = azure_speech::AzureSpeechSTT::with_config(key, region);
                provider
                    .test_connection()
                    .await
                    .map_err(failed)
            }
            STTProviderType::AzureMaiStreaming => Err(UserError::internal(
                "Azure MAI Streaming connection tests require app-scoped credentials",
            )),
            STTProviderType::GroqWhisper => {
                let key = self
                    .groq_whisper_api_key
                    .as_deref()
                    .ok_or_else(|| key_missing("Groq"))?;
                let provider = groq_whisper::GroqWhisperSTT::with_api_key(key);
                provider
                    .test_connection()
                    .await
                    .map_err(failed)
            }
            STTProviderType::Cartesia => {
                let key = self
                    .cartesia_api_key
                    .as_deref()
                    .ok_or_else(|| key_missing("Cartesia"))?;
                let provider = cartesia::CartesiaSTT::with_api_key(key);
                provider
                    .test_connection()
                    .await
                    .map_err(failed)
            }
            STTProviderType::GigaAm => gigaam::GigaAmSTT::new().test_connection().await.map_err(|e| user_error_of(e.as_ref())),
            STTProviderType::SherpaOnnx | STTProviderType::OrtStreaming | STTProviderType::ParakeetTdt => {
                // Local engines — always "available" if a model is downloaded.
                // Model availability is checked at capture time in create_stt_provider_for_party.
                Ok(true)
            }
        }
    }

    /// Get the active provider type.
    pub fn active_provider_type(&self) -> Option<&STTProviderType> {
        self.active_type.as_ref()
    }

}

#[cfg(test)]
mod tests {
    use super::*;


    #[tokio::test]
    async fn mai_is_selected_without_caching_its_credentials_in_the_legacy_router() {
        let mut router = STTRouter::new();
        router.set_provider(STTProviderType::AzureMaiStreaming);

        assert_eq!(
            router.active_provider_type(),
            Some(&STTProviderType::AzureMaiStreaming)
        );
        assert!(router
            .test_provider_connection(&STTProviderType::AzureMaiStreaming)
            .await
            .is_err());
    }
}
