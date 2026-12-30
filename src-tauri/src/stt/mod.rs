//! Speech-to-text. Everything outside works with [`provider`]: a side of a meeting
//! gives a provider audio and gets events back, whatever recognizes the speech.
//!
//! - `local`: models that run on this computer, and what they need to run;
//! - `cloud`: services that need a key.

pub mod catalog;
pub mod cloud;
#[cfg(test)]
mod eval;
pub mod factory;
pub mod local;
pub mod provider;
pub mod time;
// Voice activity detection (Silero, adaptive energy fallback)
pub mod vad;

use cloud::{cartesia, deepgram};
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

/// The speech-to-text settings shared by every meeting: the language and the cloud
/// services' keys and options. It also runs the connection test. Providers for a
/// meeting are created per side (see `factory::create`).
pub struct STTRouter {
    /// Language setting
    pub(crate) language: String,
    /// Deepgram feature/model configuration
    pub(crate) deepgram_config: deepgram::DeepgramConfig,
}

impl Default for STTRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl STTRouter {
    pub fn new() -> Self {
        Self {
            language: "en-US".to_string(),
            deepgram_config: deepgram::DeepgramConfig::default(),
        }
    }

    /// Set the recognition language.
    pub fn set_language(&mut self, language: &str) {
        self.language = language.to_string();
    }

    /// Update the Deepgram feature/model config, used from the next connection.
    pub fn set_deepgram_config(&mut self, config: deepgram::DeepgramConfig) {
        self.deepgram_config = config;
    }
}

/// Whether `provider_type` can be used: a service answers with `key`. A model on this PC
/// needs no connection; whether it is downloaded is checked when a meeting starts.
pub async fn test_connection(provider_type: &STTProviderType, key: Option<&str>) -> Result<bool, UserError> {
    let key_missing = |name: &str| UserError::new("stt.keyMissing").with("provider", name);
    let provider: Box<dyn STTProvider> = match provider_type {
        STTProviderType::ParakeetTdt => return Ok(true),
        STTProviderType::Deepgram => Box::new(deepgram::DeepgramSTT::with_api_key(key.ok_or_else(|| key_missing("Deepgram"))?)),
        STTProviderType::Cartesia => Box::new(cartesia::CartesiaSTT::with_api_key(key.ok_or_else(|| key_missing("Cartesia"))?)),
    };
    // A provider's own coded message (key refused, rate limited) shows as it is; any other failure
    // is "The connection test failed: <reason>".
    provider.test_connection().await.map_err(|e| user_error_or(e.as_ref(), "stt.connectionTestFailed"))
}
