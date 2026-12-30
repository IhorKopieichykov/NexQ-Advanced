//! Makes the provider a side of a meeting runs, from its settings.

use tauri::AppHandle;

use crate::audio::PartyAudioConfig;
use crate::state::AppState;
use crate::user_error::UserError;

use super::provider::{STTProvider, STTProviderType};
use super::{catalog, cloud, emit_stt_debug, local, system};

/// Create an STT provider for a party based on their config.
/// Returns None if the party uses web_speech (frontend-only).
///
/// API keys are read directly from the credential store (not the STTRouter)
/// because per-party mode never calls set_stt_provider(), so the router's
/// cached keys are always None.
pub async fn create(
    config: &PartyAudioConfig,
    state: &AppState,
    app: &AppHandle,
    party_role: &str,
) -> Result<Option<Box<dyn STTProvider>>, UserError> {
    let stt_type = STTProviderType::from_str(&config.stt_provider)
        .ok_or_else(|| UserError::new("stt.unknownProvider").with("provider", config.stt_provider.as_str()))?;
    // This side's own language when it has one, else the shared transcription language.
    let stt_language = config.effective_language(&get_stt_language(state));
    let deepgram_config = matches!(&stt_type, STTProviderType::Deepgram)
        .then(|| get_deepgram_config(state));

    check_auto_language(
        &stt_language,
        &stt_type,
        config.local_model_id.as_deref(),
        deepgram_config.as_ref().map(|dg| dg.model.as_str()),
        party_role,
    )?;

    emit_stt_debug(app, "info", "stt",
        &format!("[{}] Creating provider: {} (lang: {}, model: {})",
            party_role, config.stt_provider,
            stt_language,
            config.local_model_id.as_deref().unwrap_or("n/a")));

    // Custom vocabulary of the running meeting's workspace, then the global one (read when
    // a provider starts, so a change applies to the next meeting). Only the providers that
    // take it ask for it: Azure Speech, Azure MAI, Cartesia, the local ONNX models, Web
    // Speech and Windows Speech have no way to use a list.
    let vocabulary = || crate::vocabulary::for_live_meeting(state);

    match &stt_type {
        STTProviderType::WebSpeech => Ok(None), // Frontend handles this
        STTProviderType::WhisperCpp => {
            let model_id = config.local_model_id.as_deref().unwrap_or_else(|| catalog::default_model(&stt_type));
            let model_result = get_local_model_path(state, "whisper_cpp", model_id)
                .or_else(|_| find_any_downloaded_model(state, "whisper_cpp"));
            match model_result {
                Ok(model_path) => {
                    if stt_language.eq_ignore_ascii_case("auto") {
                        let resolved_model = model_path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or_default();
                        if !catalog::detects_language(&stt_type, resolved_model) {
                            return Err(whisper_auto_refusal(resolved_model, party_role));
                        }
                    }
                    let lang = stt_language.clone();
                    let whisper_config = state.whisper_config.clone();
                    let mut p = local::whisper_cpp::WhisperCppSTT::new(model_path, whisper_config);
                    p.set_language(&lang);
                    p.set_vocabulary(vocabulary());
                    Ok(Some(Box::new(p)))
                }
                Err(e) => {
                    log::warn!(
                        "WhisperCpp: {} — no transcription for this party. \
                         Download the model in Settings.",
                        e
                    );
                    Ok(None)
                }
            }
        }
        STTProviderType::WindowsNative => {
            use system::windows_native::WindowsNativeSTT;
            let lang = stt_language.clone();
            let mut provider = if config.is_input_device {
                // IPolicyConfig already overrides system default to the selected device,
                // so DirectMic mode correctly captures from non-default devices too
                WindowsNativeSTT::for_mic()
            } else {
                // System audio: feed PCM from pipeline
                WindowsNativeSTT::for_custom_stream()
            };
            provider.set_language(&lang);
            provider.set_app_handle(app.clone());
            provider.set_party(party_role);
            Ok(Some(Box::new(provider)))
        }
        STTProviderType::Deepgram => {
            let lang = stt_language.clone();
            let key = get_credential_key(state, "deepgram");
            log::info!("Deepgram key for '{}': {}", party_role, if key.is_some() { "present" } else { "MISSING" });
            let mut dg_config = deepgram_config.unwrap_or_default();
            // Keyterms: the ones typed in the Deepgram settings, then the vocabulary (first 100).
            dg_config.keyterms = crate::vocabulary::deepgram_keyterms(&dg_config.model, &dg_config.keyterms, &vocabulary());
            let mut p = match key.as_deref() {
                Some(k) => cloud::deepgram::DeepgramSTT::with_api_key(k),
                None => cloud::deepgram::DeepgramSTT::new(),
            };
            p.set_language(&lang);
            p.set_config(dg_config);
            p.set_app_handle(app.clone());
            p.set_party(party_role);
            Ok(Some(Box::new(p)))
        }
        STTProviderType::WhisperApi => {
            let lang = stt_language.clone();
            let mut p = cloud::whisper_api::WhisperApiSTT::from_store(
                |k| get_credential_key(state, k),
                &lang,
            );
            p.set_vocabulary(vocabulary());
            p.set_app_handle(app.clone());
            p.set_party(party_role);
            Ok(Some(Box::new(p)))
        }
        STTProviderType::AzureSpeech => {
            let lang = stt_language.clone();
            let key = get_credential_key(state, "azure_speech");
            let region = get_credential_key(state, "azure_speech_region");
            log::info!("Azure key for '{}': {}, region: {}", party_role,
                if key.is_some() { "present" } else { "MISSING" },
                if region.is_some() { "present" } else { "MISSING" });
            let mut p = match (key.as_deref(), region.as_deref()) {
                (Some(k), Some(r)) => cloud::azure_speech::AzureSpeechSTT::with_config(k, r),
                _ => cloud::azure_speech::AzureSpeechSTT::new(),
            };
            p.set_language(&lang);
            Ok(Some(Box::new(p)))
        }
        STTProviderType::AzureMaiStreaming => {
            let key = get_credential_key(state, cloud::azure_mai_streaming::ID)
                .unwrap_or_default();
            let region = get_credential_key(state, cloud::azure_mai_streaming::REGION_KEY)
                .unwrap_or_default();
            log::info!(
                "Azure MAI key for '{}': {}, region: {}",
                party_role,
                if key.is_empty() { "MISSING" } else { "present" },
                if region.is_empty() { "MISSING" } else { "present" }
            );
            let mut p = cloud::azure_mai_streaming::AzureMaiSTT::new(
                app.clone(),
                key,
                region,
                party_role,
            );
            p.set_language(&stt_language);
            Ok(Some(Box::new(p)))
        }
        STTProviderType::GroqWhisper => {
            let lang = stt_language.clone();
            let key = get_credential_key(state, "groq_whisper");
            log::info!("Groq key for '{}': {}", party_role, if key.is_some() { "present" } else { "MISSING" });
            let mut p = match key.as_deref() {
                Some(k) => cloud::groq_whisper::GroqWhisperSTT::with_api_key(k),
                None => cloud::groq_whisper::GroqWhisperSTT::new(),
            };
            p.set_language(&lang);
            if let Some(own) = config.own_language() {
                p.pin_language(own);
            }
            // Use shared config Arc — provider reads latest config on each API call,
            // so settings changes take effect immediately without restarting.
            // A side with its own language keeps it (pinned above); the others follow the shared one.
            p.set_shared_config(state.shared_groq_config.clone());
            p.set_vocabulary(vocabulary());
            p.set_app_handle(app.clone());
            p.set_party(party_role);
            Ok(Some(Box::new(p)))
        }
        STTProviderType::Cartesia => {
            let lang = stt_language.clone();
            let key = get_credential_key(state, "cartesia");
            log::info!("Cartesia key for '{}': {}", party_role, if key.is_some() { "present" } else { "MISSING" });
            let mut p = match key.as_deref() {
                Some(k) => cloud::cartesia::CartesiaSTT::with_api_key(k),
                None => cloud::cartesia::CartesiaSTT::new(),
            };
            p.set_language(&lang);
            p.set_app_handle(app.clone());
            p.set_party(party_role);
            Ok(Some(Box::new(p)))
        }
        STTProviderType::GigaAm => {
            let mut p = local::streaming::gigaam::GigaAmSTT::with_context_ms(
                config.gigaam_context_ms.unwrap_or(local::streaming::gigaam::DEFAULT_CONTEXT_MS),
            );
            let dir = get_local_model_path(state, "gigaam", local::downloads::model_registry::GIGAAM_MODEL_ID)
                .map_err(|_| UserError::new("stt.gigaamNotInstalled").with("side", party_role))?;
            p.set_model_dir(dir);
            p.set_language(&stt_language);
            Ok(Some(Box::new(p)))
        }
        STTProviderType::SherpaOnnx => {
            let model_id = catalog::model_of(&stt_type, config.local_model_id.as_deref());
            let model_result = get_local_model_path(state, "sherpa_onnx", model_id);
            match model_result {
                Ok(model_dir) => {
                    let lang = stt_language.clone();
                    // Check if this is a non-transducer model (SenseVoice, etc.)
                    // by trying offline discovery first.
                    let offline_files = local::downloads::model_discovery::discover_offline_model_files(&model_dir);
                    if let Ok(offline) = offline_files {
                        // Non-transducer model → use the sherpa-onnx offline program
                        let binary = find_offline_binary_for_state(state);
                        match binary {
                            Some(binary_path) => {
                                emit_stt_debug(app, "info", "stt",
                                    &format!("[{}] SherpaOnnx offline model '{}' from {} (lang={})",
                                        party_role, model_id, model_dir.display(), lang));
                                // Detect model type from model_id
                                let model_type = if model_id.contains("sense-voice") {
                                    local::sherpa_offline::OfflineModelType::SenseVoice
                                } else {
                                    local::sherpa_offline::OfflineModelType::NemoCtc
                                };
                                let mut p = local::sherpa_offline::SherpaOfflineSTT::new(
                                    binary_path,
                                    offline.model,
                                    offline.tokens,
                                    model_type,
                                    STTProviderType::SherpaOnnx,
                                );
                                p.set_language(&lang);
                                p.set_app_handle(app.clone());
                                Ok(Some(Box::new(p)))
                            }
                            None => {
                                emit_stt_debug(app, "error", "stt",
                                    &format!("[{}] {}", party_role, missing_offline_binary(state)));
                                Ok(None)
                            }
                        }
                    } else {
                        // Transducer model → use in-process ORT engine
                        emit_stt_debug(app, "info", "stt",
                            &format!("[{}] SherpaOnnx loading model '{}' from {} (lang={})",
                                party_role, model_id, model_dir.display(), lang));
                        let mut p = local::streaming::OrtStreamingSTT::new(model_dir);
                        p.set_language(&lang);
                        p.set_app_handle(app.clone());
                        Ok(Some(Box::new(p)))
                    }
                }
                Err(e) => {
                    emit_stt_debug(app, "error", "stt",
                        &format!("[{}] SherpaOnnx model '{}' not found: {}. Download in Settings.",
                            party_role, model_id, e));
                    Ok(None)
                }
            }
        }
        STTProviderType::OrtStreaming => {
            let model_id = config.local_model_id.as_deref().unwrap_or_else(|| catalog::default_model(&stt_type));
            let model_result = get_local_model_path(state, "ort_streaming", model_id);
            match model_result {
                Ok(model_dir) => {
                    let lang = stt_language.clone();
                    emit_stt_debug(app, "info", "stt",
                        &format!("[{}] ORT loading model '{}' from {} (lang={})",
                            party_role, model_id, model_dir.display(), lang));
                    let mut p = local::streaming::OrtStreamingSTT::new(model_dir);
                    p.set_language(&lang);
                    p.set_app_handle(app.clone());
                    Ok(Some(Box::new(p)))
                }
                Err(e) => {
                    emit_stt_debug(app, "error", "stt",
                        &format!("[{}] ORT model '{}' not found: {}. Download in Settings.",
                            party_role, model_id, e));
                    Ok(None)
                }
            }
        }
        STTProviderType::ParakeetTdt => {
            let model_id = catalog::model_of(&stt_type, config.local_model_id.as_deref());
            emit_stt_debug(app, "info", "stt",
                &format!("[{}] Parakeet TDT: looking for model '{}' (local_model_id={:?})",
                    party_role, model_id, config.local_model_id));
            let model_result = get_local_model_path(state, "parakeet_tdt", model_id)
                .or_else(|_| find_any_downloaded_model(state, "parakeet_tdt"));
            match model_result {
                Ok(model_dir) => {
                    // The layout is discovered when the model loads: transducer (encoder/decoder/joiner, e.g. 0.6B v3) or
                    // a single-file CTC encoder (e.g. 110M) — both run natively,
                    // no external sherpa-onnx-offline program needed.
                    let lang = stt_language.clone();
                    // Auto-detect needs the multilingual transducer: a CTC folder can't do it,
                    // even when TDT v3 was asked for but only CTC is downloaded.
                    if stt_language.eq_ignore_ascii_case("auto")
                        && local::downloads::model_discovery::discover_model_files(&model_dir).is_err()
                    {
                        return Err(parakeet_ctc_auto_refusal(party_role));
                    }
                    emit_stt_debug(app, "info", "stt",
                        &format!("[{}] Parakeet model from {} (lang={})",
                            party_role, model_dir.display(), lang));
                    let load = move |threads| local::parakeet::load(&model_dir, threads);
                    let mut p = local::buffered::BufferedStt::new(STTProviderType::ParakeetTdt, party_role, std::sync::Arc::new(load));
                    p.set_language(&lang);
                    p.set_app_handle(app.clone());
                    Ok(Some(Box::new(p)))
                }
                Err(e) => {
                    emit_stt_debug(app, "error", "stt",
                        &format!("[{}] Parakeet model '{}' not found: {}. Download in Settings.",
                            party_role, model_id, e));
                    Ok(None)
                }
            }
        }
    }
}

/// Find the sherpa-onnx offline program from the ModelManager's models directory.
fn find_offline_binary_for_state(state: &AppState) -> Option<std::path::PathBuf> {
    let model_mgr = state.model_manager.as_ref()?;
    let mgr = model_mgr.lock().ok()?;
    local::sherpa_offline::find_offline_binary(mgr.models_dir())
}

/// Dev Log message for a model whose offline program is missing.
fn missing_offline_binary(state: &AppState) -> String {
    let models_dir = state
        .model_manager
        .as_ref()
        .and_then(|m| m.lock().ok().map(|mgr| mgr.models_dir().to_path_buf()))
        .unwrap_or_default();
    local::sherpa_offline::missing_binary_message(&models_dir)
}

/// Find any downloaded model for an engine (fallback when requested model isn't available).
fn find_any_downloaded_model(
    state: &AppState,
    engine: &str,
) -> Result<std::path::PathBuf, String> {
    let model_mgr = state
        .model_manager
        .as_ref()
        .ok_or("Model manager not initialized")?;
    let mgr = model_mgr
        .lock()
        .map_err(|_| "Model manager lock poisoned".to_string())?;
    let engines = mgr.list_engines_with_status();
    for eng in &engines {
        if eng.engine == engine {
            for m in &eng.models {
                if m.is_downloaded {
                    if let Some(path) = mgr.get_model_path(engine, &m.definition.model_id) {
                        log::info!(
                            "Using the downloaded model '{}': the chosen one is not there",
                            m.definition.model_id
                        );
                        return Ok(path);
                    }
                }
            }
        }
    }
    Err(format!("No {} models downloaded", engine))
}

/// Get the model path for a local STT engine from the ModelManager.
fn get_local_model_path(
    state: &AppState,
    engine: &str,
    model_id: &str,
) -> Result<std::path::PathBuf, String> {
    let model_mgr = state
        .model_manager
        .as_ref()
        .ok_or("Model manager not initialized")?;
    let mgr = model_mgr
        .lock()
        .map_err(|_| "Model manager lock poisoned".to_string())?;
    mgr.get_model_path(engine, model_id)
        .ok_or_else(|| format!("Model {}:{} not downloaded", engine, model_id))
}

/// Get the current STT language from the router.
pub fn get_stt_language(state: &AppState) -> String {
    state
        .stt
        .as_ref()
        .and_then(|stt| stt.lock().ok().map(|r| r.language.clone()))
        .unwrap_or_else(|| "en-US".to_string())
}

/// The Auto-detect check of one side: nothing unless `language` is Auto-detect,
/// else a refusal when the side's provider and model can't detect the language.
/// `local_model_id` is the side's own model, `deepgram_model` the shared Deepgram one.
pub fn check_auto_language(
    language: &str,
    provider: &STTProviderType,
    local_model_id: Option<&str>,
    deepgram_model: Option<&str>,
    party_role: &str,
) -> Result<(), UserError> {
    if !language.eq_ignore_ascii_case("auto") {
        return Ok(());
    }
    let model = match provider {
        STTProviderType::Deepgram => deepgram_model.unwrap_or_default().to_string(),
        STTProviderType::ParakeetTdt => catalog::model_of(provider, local_model_id).to_string(),
        STTProviderType::WhisperCpp | STTProviderType::OrtStreaming => {
            local_model_id.unwrap_or_else(|| catalog::default_model(provider)).to_string()
        }
        // The other providers don't depend on a model for Auto-detect.
        _ => String::new(),
    };
    validate_auto_language_provider(provider, &model, party_role)
}

/// Refuse Auto-detect for a side whose provider or model can't do it, in words
/// a user can act on. `party_role` is "You", "Them" or "Room" (Them in an in-person meeting).
fn validate_auto_language_provider(
    provider: &STTProviderType,
    model: &str,
    party_role: &str,
) -> Result<(), UserError> {
    if catalog::detects_language(provider, model) {
        return Ok(());
    }

    Err(match provider {
        STTProviderType::WhisperCpp => whisper_auto_refusal(model, party_role),
        STTProviderType::ParakeetTdt => parakeet_ctc_auto_refusal(party_role),
        STTProviderType::Deepgram => {
            auto_refusal(&format!("Deepgram {}", catalog::deepgram_model_label(model)), party_role)
        }
        STTProviderType::GigaAm => auto_refusal("GigaAM Streaming", party_role),
        STTProviderType::WebSpeech => auto_refusal("Web Speech", party_role),
        STTProviderType::WindowsNative => auto_refusal("Windows Speech", party_role),
        STTProviderType::AzureSpeech => auto_refusal("Azure Speech", party_role),
        STTProviderType::SherpaOnnx => auto_refusal("Sherpa-ONNX", party_role),
        STTProviderType::OrtStreaming => auto_refusal("ORT Streaming", party_role),
        // A provider added later that nobody listed here yet: its id is the best name there is.
        other => auto_refusal(other.as_str(), party_role),
    })
}

/// Auto-detect can't work with this provider or model: the refusal for one side. `name` is the
/// provider's own name (a brand name), `party_role` "You", "Them" or "Room". The window decides by the
/// code (`stt.autoDetect.refused*`) and by the `side` value, and shows the text in its language.
pub fn auto_refusal(name: &str, party_role: &str) -> UserError {
    UserError::new("stt.autoDetect.refused").with("name", name).with("side", party_role)
}

/// A Whisper.cpp model that can't detect the language ("ggml-base.en.bin", "distil-large-v3").
pub fn whisper_auto_refusal(model: &str, party_role: &str) -> UserError {
    let id = model.trim_start_matches("ggml-").trim_end_matches(".bin");
    UserError::new("stt.autoDetect.refusedWhisper").with("model", catalog::whisper_model_label(id)).with("side", party_role)
}

pub fn parakeet_ctc_auto_refusal(party_role: &str) -> UserError {
    auto_refusal("Parakeet CTC 110M", party_role)
}

/// Is this error the refusal of Auto-detect for a side (or for both)?
pub fn is_auto_refusal(error: &UserError) -> bool {
    error.code.starts_with("stt.autoDetect.refused")
}

/// Read an API key directly from the credential store (Windows Credential Manager).
/// This bypasses the STTRouter, which only has keys when set_stt_provider() was called.
/// Per-party mode never calls set_stt_provider(), so we read credentials directly.
fn get_credential_key(state: &AppState, provider: &str) -> Option<String> {
    state.credentials.as_ref()
        .and_then(|cred_arc| cred_arc.lock().ok())
        .and_then(|cred| cred.get_key(provider).ok().flatten())
}

/// Get the current Deepgram config from the STT router.
pub fn get_deepgram_config(state: &AppState) -> cloud::deepgram::DeepgramConfig {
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
        for (model, label) in table["whisperLabels"].as_object().unwrap() {
            assert_eq!(catalog::whisper_model_label(model), label.as_str().unwrap(), "{model}");
        }
        let cases = table["cases"].as_array().unwrap();
        assert!(cases.len() > 20);
        for case in cases {
            let provider = case["provider"].as_str().unwrap();
            let model = case["model"].as_str().unwrap();
            let expected = case["supported"].as_bool().unwrap();
            let kind = STTProviderType::from_str(provider).expect(provider);
            assert_eq!(catalog::detects_language(&kind, model), expected, "{provider} / {model}");
            let result = validate_auto_language_provider(&kind, model, "You");
            assert_eq!(result.is_ok(), expected, "{provider} / {model}");
            if let Err(error) = result {
                // A Whisper model is named by its model; any other provider by its own name.
                match case["whisperModel"].as_str() {
                    Some(label) => {
                        assert_eq!(error.code, "stt.autoDetect.refusedWhisper", "{provider} / {model}");
                        assert_eq!(error.params["model"], label);
                    }
                    None => {
                        assert_eq!(error.code, "stt.autoDetect.refused", "{provider}");
                        assert_eq!(error.params["name"], case["name"].as_str().unwrap());
                    }
                }
                assert_eq!(error.params["side"], "You");
            }
        }

        // Advice never points a failing Whisper model at "Whisper" in general: its own code has its own advice.
        let whisper = validate_auto_language_provider(&STTProviderType::WhisperCpp, "distil-large-v3", "Them")
            .unwrap_err();
        assert!(whisper.message.ends_with("Choose a multilingual Whisper model (Tiny, Base, Small, Medium or Large v3 Turbo), or pick a language."), "{whisper}");
        let web = validate_auto_language_provider(&STTProviderType::WebSpeech, "", "You").unwrap_err();
        assert!(web.message.ends_with("Choose Deepgram Nova-3, Parakeet TDT 0.6B v3, Groq Whisper or Whisper API for that side, or pick a language."), "{web}");
    }

    #[test]
    fn azure_mai_streaming_is_selectable_and_supports_auto_detect() {
        let provider = STTProviderType::from_str(crate::stt::cloud::azure_mai_streaming::ID).unwrap();
        assert_eq!(provider, STTProviderType::AzureMaiStreaming);
        assert_eq!(provider.as_str(), crate::stt::cloud::azure_mai_streaming::ID);
        assert!(catalog::detects_language(&provider, ""));
        assert!(check_auto_language("auto", &provider, None, None, "Them").is_ok());

        let selector_entry = catalog::list_available_providers()
            .into_iter()
            .find(|entry| entry.provider_type == crate::stt::cloud::azure_mai_streaming::ID)
            .expect("MAI provider is advertised to the provider selector");
        assert_eq!(selector_entry.name, "Azure MAI Streaming");
        assert!(selector_entry.requires_api_key);
        assert!(!selector_entry.is_local);
        assert!(selector_entry.supported_languages.iter().any(|language| language == "auto"));
    }

    #[test]
    fn the_auto_detect_check_looks_at_the_sides_model() {
        use STTProviderType as P;
        // Not Auto-detect: never a refusal, whatever the provider.
        assert!(check_auto_language("es-ES", &P::WebSpeech, None, None, "You").is_ok());
        // Deepgram depends on the shared model, Whisper and Parakeet on the side's own.
        assert!(check_auto_language("auto", &P::Deepgram, None, Some("nova-3"), "Them").is_ok());
        assert!(check_auto_language("AUTO", &P::Deepgram, None, Some("flux-general-en"), "Them").is_err());
        assert!(check_auto_language("auto", &P::WhisperCpp, Some("base.en"), None, "You").is_err());
        assert!(check_auto_language("auto", &P::WhisperCpp, Some("small"), None, "You").is_ok());
        assert!(check_auto_language("auto", &P::ParakeetTdt, None, None, "Room").is_ok());
        assert!(check_auto_language("auto", &P::ParakeetTdt, Some("parakeet-tdt-ctc-110m-int8"), None, "Room")
            .unwrap_err()
            .params["side"]
            == "Room");
    }

    #[test]
    fn ort_streaming_detects_the_language_only_with_the_multilingual_nemotron() {
        use STTProviderType as P;
        let multilingual = Some("nemotron-3.5-asr-streaming-0.6b-560ms");
        assert!(check_auto_language("auto", &P::OrtStreaming, multilingual, None, "You").is_ok());
        assert!(check_auto_language("auto", &P::OrtStreaming, Some("nemotron-speech-streaming-en-0.6b-560ms"), None, "You").is_err());
        assert!(check_auto_language("auto", &P::OrtStreaming, Some("zipformer-en-20M"), None, "You").is_err());
        // No model chosen yet: the default zipformer, which is English.
        assert!(check_auto_language("auto", &P::OrtStreaming, None, None, "Them").is_err());
        // A named language needs no detection.
        assert!(check_auto_language("es-ES", &P::OrtStreaming, Some("zipformer-en-20M"), None, "Them").is_ok());
    }

    #[test]
    fn every_auto_detect_refusal_has_a_refusal_code_and_a_side() {
        for error in [
            validate_auto_language_provider(&STTProviderType::AzureSpeech, "", "You")
                .unwrap_err(),
            whisper_auto_refusal("ggml-base.en.bin", "Them"),
            parakeet_ctc_auto_refusal("You"),
        ] {
            assert!(is_auto_refusal(&error), "{error}");
            assert!(error.params.contains_key("side"), "{error}");
        }
        let whisper = whisper_auto_refusal("ggml-base.en.bin", "Them");
        assert_eq!((whisper.code.as_str(), whisper.params["model"].as_str()), ("stt.autoDetect.refusedWhisper", Some("base.en")));
        assert!(whisper.message.contains("the base.en Whisper model, used for Them"));
        // Other failures are not refusals.
        assert!(!is_auto_refusal(&UserError::new("stt.notReady")));
        assert!(!is_auto_refusal(&UserError::raw("Deepgram key missing")));
    }
}
