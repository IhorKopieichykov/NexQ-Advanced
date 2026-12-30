use tauri::{command, AppHandle, Manager};

use crate::user_error::UserError;
use crate::state::AppState;
use crate::stt::provider::STTProviderType;

/// Test whether a given STT provider is available and configured correctly.
#[command]
pub async fn test_stt_connection(app: AppHandle, provider: String) -> Result<bool, UserError> {
    let provider_type = STTProviderType::from_str(&provider)
        .ok_or_else(|| UserError::new("stt.unknownProvider").with("provider", provider.as_str()))?;
    let key = {
        let state = app.state::<AppState>();
        let credentials = state.credentials.as_ref().ok_or_else(UserError::not_ready)?;
        let credentials = credentials.lock().map_err(|_| UserError::busy())?;
        credentials.get_key(provider_type.as_str()).ok().flatten()
    };
    crate::stt::test_connection(&provider_type, key.as_deref()).await
}

/// Update the Deepgram model/feature configuration.
/// The config takes effect on the next Deepgram connection (not mid-stream).
#[command]
pub async fn update_deepgram_config(app: AppHandle, config_json: String) -> Result<(), UserError> {
    let config: crate::stt::cloud::deepgram::DeepgramConfig = serde_json::from_str(&config_json)
        .map_err(UserError::internal)?;

    let state = app.state::<AppState>();
    if let Some(ref stt_arc) = state.stt {
        let mut router = stt_arc
            .lock()
            .map_err(|_| UserError::busy())?;
        router.set_deepgram_config(config);
        log::info!("Deepgram config updated via IPC");
    }
    Ok(())
}

/// Set the recognition language for all STT providers.
/// Accepts BCP-47 codes (e.g., "es-ES", "en-US"). Takes effect on next connection.
#[command]
pub async fn set_stt_language(app: AppHandle, language: String) -> Result<(), UserError> {
    let state = app.state::<AppState>();

    if let Some(ref stt_arc) = state.stt {
        let mut router = stt_arc
            .lock()
            .map_err(|_| UserError::busy())?;
        router.set_language(&language);
        log::info!("STT language set to: {}", language);
    }
    Ok(())
}

/// Set the universal pause threshold for transcript line-breaking.
/// Takes effect immediately for system audio STT (the spawned task reads
/// the atomic value on each result). Value is in milliseconds.
#[command]
pub async fn set_pause_threshold(app: AppHandle, ms: u64) -> Result<(), UserError> {
    use std::sync::atomic::Ordering;
    let state = app.state::<AppState>();
    state.pause_threshold_ms.store(ms, Ordering::Relaxed);
    log::info!("Pause threshold updated to {}ms", ms);
    Ok(())
}

/// Get the current pause threshold (ms).
#[command]
pub async fn get_pause_threshold(app: AppHandle) -> Result<u64, UserError> {
    use std::sync::atomic::Ordering;
    let state = app.state::<AppState>();
    Ok(state.pause_threshold_ms.load(Ordering::Relaxed))
}

/// Estimate Deepgram cost for a given meeting duration.
/// Returns JSON: { "cost_usd": 0.46, "streams": 2, "rate_per_min": 0.0043 }
#[command]
pub async fn estimate_deepgram_cost(duration_minutes: f32) -> Result<String, UserError> {
    let streams = 2u32; // typically You + Them
    let (cost, rate) = crate::stt::cloud::deepgram::estimate_cost(duration_minutes, streams);
    let result = serde_json::json!({
        "cost_usd": (cost * 100.0).round() / 100.0,
        "streams": streams,
        "rate_per_min": rate,
    });
    serde_json::to_string(&result)
        .map_err(UserError::internal)
}
