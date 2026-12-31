//! Makes the provider a side of a meeting runs, from its settings.

use std::path::PathBuf;
use std::sync::Arc;

use tauri::AppHandle;

use crate::audio::PartyAudioConfig;
use crate::state::AppState;
use crate::user_error::UserError;

use super::local::parakeet::one_copy::OnMoved;
use super::provider::{STTProvider, STTProviderType};
use super::status::{Listener, StatusTeller};
use super::{catalog, cloud, emit_stt_debug, local};

/// Create an STT provider for a party based on their config.
/// Returns None when the side has no model to run. `listener` hears how the provider is doing.
pub async fn create(
    config: &PartyAudioConfig,
    state: &AppState,
    app: &AppHandle,
    party_role: &str,
    listener: Listener,
) -> Result<Option<Box<dyn STTProvider>>, UserError> {
    let stt_type = STTProviderType::from_str(&config.stt_provider)
        .ok_or_else(|| UserError::new("stt.unknownProvider").with("provider", config.stt_provider.as_str()))?;
    // This side's own language when it has one, else the shared transcription language.
    let language = config.effective_language(&get_stt_language(state));
    let model = match &stt_type {
        STTProviderType::Deepgram => get_deepgram_config(state).model,
        STTProviderType::ParakeetTdt => catalog::parakeet_model(config.local_model_id.as_deref()).to_string(),
        STTProviderType::Cartesia => String::new(),
    };
    check_auto_language(&language, &stt_type, &model, party_role)?;

    emit_stt_debug(app, "info", "stt",
        &format!("[{party_role}] Creating provider: {} (lang: {language}, model: {model})", config.stt_provider));

    let status = StatusTeller::new(stt_type.as_str(), party_role, listener);
    match &stt_type {
        STTProviderType::Deepgram => {
            let mut dg_config = get_deepgram_config(state);
            // Keyterms: the ones typed in the Deepgram settings, then the vocabulary of the running
            // meeting (its workspace's, then the global one).
            let vocabulary = crate::vocabulary::for_live_meeting(state);
            dg_config.keyterms = crate::vocabulary::deepgram_keyterms(&dg_config.keyterms, &vocabulary);
            let mut p = match service_key(state, &stt_type, party_role) {
                Some(key) => cloud::deepgram::DeepgramSTT::with_api_key(&key),
                None => cloud::deepgram::DeepgramSTT::new(),
            };
            p.set_language(&language);
            p.set_config(dg_config);
            p.set_status(status);
            p.set_party(party_role);
            Ok(Some(Box::new(p)))
        }
        STTProviderType::Cartesia => {
            let mut p = match service_key(state, &stt_type, party_role) {
                Some(key) => cloud::cartesia::CartesiaSTT::with_api_key(&key),
                None => cloud::cartesia::CartesiaSTT::new(),
            };
            p.set_language(&language);
            p.set_status(status);
            p.set_party(party_role);
            Ok(Some(Box::new(p)))
        }
        STTProviderType::ParakeetTdt => {
            let Some((model_id, model_dir)) = downloaded_parakeet(state, &model) else {
                emit_stt_debug(app, "error", "stt",
                    &format!("[{party_role}] No Parakeet model is downloaded (wanted '{model}'). Download one in Settings."));
                return Ok(None);
            };
            // The model found may be another one, which can't detect the language.
            check_auto_language(&language, &stt_type, &model_id, party_role)?;
            emit_stt_debug(app, "info", "stt",
                &format!("[{party_role}] Parakeet model from {} (lang={language})", model_dir.display()));
            let moved = moved_to_the_processor(app.clone(), status.clone(), party_role);
            let load = move |threads| local::parakeet::load(&model_dir, threads, moved.clone());
            let mut p = local::buffered::BufferedStt::new(stt_type, party_role, Arc::new(load));
            p.set_language(&language);
            p.set_status(status);
            Ok(Some(Box::new(p)))
        }
    }
}

/// Tells the person that the video card can't run the model and the processor does. It is said
/// once per meeting, by the side that noticed: both sides share the model.
fn moved_to_the_processor(app: AppHandle, status: StatusTeller, party_role: &str) -> OnMoved {
    let party = party_role.to_string();
    Arc::new(move |why| {
        emit_stt_debug(&app, "warn", "stt", &format!("[{party}] The video card can't run the speech model, the processor does: {why}"));
        status.coded("on_processor", &UserError::new("stt.onProcessor"));
    })
}

/// The Parakeet model to run and its folder: the wanted one, else any that is downloaded.
fn downloaded_parakeet(state: &AppState, wanted: &str) -> Option<(String, PathBuf)> {
    let manager = state.model_manager.as_ref()?.lock().ok()?;
    let engine = STTProviderType::ParakeetTdt;
    let others = manager.list_engines_with_status().into_iter().filter(|e| e.engine == engine.as_str()).flat_map(|e| e.models);
    std::iter::once(wanted.to_string())
        .chain(others.map(|m| m.definition.model_id))
        .find_map(|id| manager.get_model_path(engine.as_str(), &id).map(|path| (id, path)))
}

/// The key of a cloud service, straight from the credential store.
fn service_key(state: &AppState, service: &STTProviderType, party_role: &str) -> Option<String> {
    let key = state.credentials.as_ref()?.lock().ok()?.get_key(service.as_str()).ok().flatten();
    log::info!("{} key for '{party_role}': {}", service.as_str(), if key.is_some() { "present" } else { "MISSING" });
    key
}

/// Get the current STT language from the router.
pub fn get_stt_language(state: &AppState) -> String {
    state
        .stt
        .as_ref()
        .and_then(|stt| stt.lock().ok().map(|r| r.language.clone()))
        .unwrap_or_else(|| "en-US".to_string())
}

/// The Auto-detect check of one side: nothing unless `language` is Auto-detect, else a refusal,
/// in words a user can act on, when the side's provider and `model` can't detect the language.
/// `party_role` is "You", "Them" or "Room" (Them in an in-person meeting).
pub fn check_auto_language(language: &str, provider: &STTProviderType, model: &str, party_role: &str) -> Result<(), UserError> {
    if !language.eq_ignore_ascii_case("auto") || catalog::detects_language(provider, model) {
        return Ok(());
    }
    Err(match provider {
        STTProviderType::Deepgram => auto_refusal(&format!("Deepgram {}", catalog::deepgram_model_label(model)), party_role),
        STTProviderType::ParakeetTdt => parakeet_ctc_auto_refusal(party_role),
        STTProviderType::Cartesia => auto_refusal("Cartesia", party_role),
    })
}

/// Auto-detect can't work with this provider or model: the refusal for one side. `name` is the
/// provider's own name (a brand name), `party_role` "You", "Them" or "Room". The window decides by the
/// code (`stt.autoDetect.refused*`) and by the `side` value, and shows the text in its language.
pub fn auto_refusal(name: &str, party_role: &str) -> UserError {
    UserError::new("stt.autoDetect.refused").with("name", name).with("side", party_role)
}

/// The one Parakeet model that can't detect the language.
pub fn parakeet_ctc_auto_refusal(party_role: &str) -> UserError {
    auto_refusal("Parakeet CTC 110M", party_role)
}

/// Is this error the refusal of Auto-detect for a side (or for both)?
pub fn is_auto_refusal(error: &UserError) -> bool {
    error.code.starts_with("stt.autoDetect.refused")
}

/// Get the current Deepgram config from the STT router.
fn get_deepgram_config(state: &AppState) -> cloud::deepgram::DeepgramConfig {
    state
        .stt
        .as_ref()
        .and_then(|stt| stt.lock().ok().map(|r| r.deepgram_config.clone()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_language_detection_is_limited_to_compatible_providers_and_models() {
        // The same table src/lib/sttLanguages.test.ts reads.
        let table: serde_json::Value =
            serde_json::from_str(include_str!("../../../src/lib/autoDetectCases.json")).unwrap();
        for (model, label) in table["deepgramLabels"].as_object().unwrap() {
            assert_eq!(catalog::deepgram_model_label(model), label.as_str().unwrap(), "{model}");
        }
        let cases = table["cases"].as_array().unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let provider = case["provider"].as_str().unwrap();
            let model = case["model"].as_str().unwrap();
            let expected = case["supported"].as_bool().unwrap();
            let kind = STTProviderType::from_str(provider).expect(provider);
            assert_eq!(catalog::detects_language(&kind, model), expected, "{provider} / {model}");
            // A named language needs no detection; "auto" in any case does.
            assert!(check_auto_language("es-ES", &kind, model, "You").is_ok());
            let result = check_auto_language("AUTO", &kind, model, "You");
            assert_eq!(result.is_ok(), expected, "{provider} / {model}");
            if let Err(error) = result {
                assert!(is_auto_refusal(&error), "{error}");
                assert_eq!(error.params["name"], case["name"].as_str().unwrap());
                assert_eq!(error.params["side"], "You");
            }
        }
        let flux = check_auto_language("auto", &STTProviderType::Deepgram, "flux-general-en", "You").unwrap_err();
        assert!(flux.message.ends_with("Choose Parakeet TDT 0.6B v3, Deepgram Flux Multilingual or Cartesia for that side, or pick a language."), "{flux}");
    }

    #[test]
    fn other_failures_are_not_auto_detect_refusals() {
        assert!(!is_auto_refusal(&UserError::new("stt.notReady")));
        assert!(!is_auto_refusal(&UserError::raw("Deepgram key missing")));
    }
}
