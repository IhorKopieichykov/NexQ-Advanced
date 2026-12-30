//! What is known about the providers and their models: which there are, what they are
//! called, which one a side gets without a choice, and whether it detects the language.
//!
//! The downloadable models with their languages are in `local::downloads::model_registry`;
//! nothing is guessed from a model's name here.

use serde::{Deserialize, Serialize};

use super::local::downloads::custom_models::{is_custom_id, is_custom_multilingual_whisper};
use super::local::downloads::model_registry::{get_model, GIGAAM_MODEL_ID};
use super::provider::STTProviderType;

/// The model a side of a local engine runs when none is chosen.
pub fn default_model(engine: &STTProviderType) -> &'static str {
    match engine {
        STTProviderType::GigaAm => GIGAAM_MODEL_ID,
        STTProviderType::WhisperCpp => "base",
        STTProviderType::SherpaOnnx => "streaming-zipformer-en-20M",
        STTProviderType::OrtStreaming => "zipformer-en-20M",
        STTProviderType::ParakeetTdt => "parakeet-tdt-0.6b-v3-int8",
        _ => "",
    }
}

/// The model a side of `engine` runs: the chosen one, unless it is left over from another
/// engine (the setting keeps one model id for all of them).
pub fn model_of<'a>(engine: &STTProviderType, chosen: Option<&'a str>) -> &'a str {
    match chosen {
        Some(id) if is_custom_id(id) || get_model(engine.as_str(), id).is_some() => id,
        Some(id) => {
            log::warn!("{} has no model '{id}', using its default", engine.as_str());
            default_model(engine)
        }
        None => default_model(engine),
    }
}

/// Whether `provider` + `model` can detect the spoken language on its own.
/// Mirrors `supportsSTTAutoDetection` in `src/lib/sttLanguages.ts`; both sides
/// check the same table (`src/lib/autoDetectCases.json`, tested on both sides).
pub fn detects_language(provider: &STTProviderType, model: &str) -> bool {
    match provider {
        STTProviderType::Deepgram => matches!(model, "nova-3" | "nova-3-general" | "flux-general-multi"),
        STTProviderType::GroqWhisper
        | STTProviderType::WhisperApi
        | STTProviderType::Cartesia
        | STTProviderType::AzureMaiStreaming => true,
        // Of these engines every model with more than one language finds out itself which it hears.
        STTProviderType::WhisperCpp | STTProviderType::ParakeetTdt | STTProviderType::OrtStreaming => {
            // whisper.cpp names the file, "ggml-small.bin".
            let id = model.trim_start_matches("ggml-").trim_end_matches(".bin");
            is_custom_multilingual_whisper(model)
                || get_model(provider.as_str(), id)
                    .and_then(|model| model.info.as_ref())
                    .is_some_and(|info| info.languages.len() > 1)
        }
        _ => false,
    }
}

/// The Deepgram model's name as the STT Providers picker shows it.
pub fn deepgram_model_label(model: &str) -> &str {
    match model {
        "nova-3" | "nova-3-general" => "Nova 3",
        "flux-general-en" => "Flux",
        "flux-general-multi" => "Flux Multilingual",
        "nova-2" => "Nova 2",
        "nova" => "Nova",
        "enhanced" => "Enhanced",
        "base" => "Base",
        other => other,
    }
}

/// A Whisper.cpp model's name as people know it; other models show their id.
pub fn whisper_model_label(model: &str) -> &str {
    match model {
        "distil-large-v3" => "Distil Large v3",
        other => other,
    }
}

/// Provider info for the frontend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct STTProviderInfo {
    pub provider_type: String,
    pub name: String,
    pub requires_api_key: bool,
    pub is_local: bool,
    pub supported_languages: Vec<String>,
}

/// List of available providers with metadata.
pub fn list_available_providers() -> Vec<STTProviderInfo> {
    vec![
        STTProviderInfo { provider_type: "gigaam".into(), name: "GigaAM Streaming".into(), requires_api_key: false, is_local: true, supported_languages: vec!["ru-RU".into(), "en-US".into(), "en-GB".into()] },
        STTProviderInfo {
            provider_type: "web_speech".to_string(),
            name: "Web Speech API".to_string(),
            requires_api_key: false,
            is_local: false,
            supported_languages: vec![
                "en-US".to_string(),
                "en-GB".to_string(),
                "es-ES".to_string(),
                "fr-FR".to_string(),
                "de-DE".to_string(),
                "it-IT".to_string(),
                "pt-BR".to_string(),
                "ja-JP".to_string(),
                "zh-CN".to_string(),
                "cs-CZ".to_string(),
                "ko-KR".to_string(),
            ],
        },
        STTProviderInfo {
            provider_type: "whisper_cpp".to_string(),
            name: "Whisper.cpp (Local)".to_string(),
            requires_api_key: false,
            is_local: true,
            supported_languages: vec![
                "en-US".to_string(),
                "en-GB".to_string(),
                "es-ES".to_string(),
                "fr-FR".to_string(),
                "de-DE".to_string(),
                "it-IT".to_string(),
                "pt-BR".to_string(),
                "ja-JP".to_string(),
                "zh-CN".to_string(),
                "ko-KR".to_string(),
                "nl-NL".to_string(),
                "hi-IN".to_string(),
                "ru-RU".to_string(),
                "uk-UA".to_string(),
                "ar-SA".to_string(),
                "tr-TR".to_string(),
                "pl-PL".to_string(),
                "cs-CZ".to_string(),
                "sv-SE".to_string(),
                "vi-VN".to_string(),
            ],
        },
        STTProviderInfo {
            provider_type: "deepgram".to_string(),
            name: "Deepgram".to_string(),
            requires_api_key: true,
            is_local: false,
            supported_languages: vec![
                "en".to_string(),
                "en-US".to_string(),
                "en-GB".to_string(),
                "es".to_string(),
                "fr".to_string(),
                "de".to_string(),
                "it".to_string(),
                "pt".to_string(),
                "ja".to_string(),
                "zh".to_string(),
                "ko".to_string(),
                "nl".to_string(),
                "hi".to_string(),
                "cs".to_string(),
                "ru".to_string(),
                "uk".to_string(),
                "vi".to_string(),
            ],
        },
        STTProviderInfo {
            provider_type: "whisper_api".to_string(),
            name: "Whisper API (OpenAI)".to_string(),
            requires_api_key: true,
            is_local: false,
            supported_languages: vec![
                "en".to_string(),
                "es".to_string(),
                "fr".to_string(),
                "de".to_string(),
                "it".to_string(),
                "pt".to_string(),
                "ja".to_string(),
                "zh".to_string(),
                "ko".to_string(),
                "nl".to_string(),
                "hi".to_string(),
                "ru".to_string(),
                "uk".to_string(),
                "ar".to_string(),
                "tr".to_string(),
                "pl".to_string(),
                "cs".to_string(),
                "sv".to_string(),
                "vi".to_string(),
            ],
        },
        STTProviderInfo {
            provider_type: "azure_speech".to_string(),
            name: "Azure Speech".to_string(),
            requires_api_key: true,
            is_local: false,
            supported_languages: vec![
                "en-US".to_string(),
                "en-GB".to_string(),
                "es-ES".to_string(),
                "fr-FR".to_string(),
                "de-DE".to_string(),
                "it-IT".to_string(),
                "pt-BR".to_string(),
                "ja-JP".to_string(),
                "zh-CN".to_string(),
                "ko-KR".to_string(),
                "nl-NL".to_string(),
                "hi-IN".to_string(),
                "ru-RU".to_string(),
                "uk-UA".to_string(),
                "ar-SA".to_string(),
                "tr-TR".to_string(),
                "pl-PL".to_string(),
                "cs-CZ".to_string(),
                "sv-SE".to_string(),
                "vi-VN".to_string(),
            ],
        },
        STTProviderInfo {
            provider_type: super::cloud::azure_mai_streaming::ID.to_string(),
            name: "Azure MAI Streaming".to_string(),
            requires_api_key: true,
            is_local: false,
            supported_languages: "auto af ar as az bg bn bs ca cs da de el en es et fa fi fil fr gl gu he hi hu hy id is it ja kk kn ko lt lv mk ml mr ms nb ne nl or pa pl pt ro ru sk sl sv sw ta te th tr uk ur vi yue zh"
                .split_whitespace().map(str::to_string).collect(),
        },
        STTProviderInfo {
            provider_type: "groq_whisper".to_string(),
            name: "Groq Whisper".to_string(),
            requires_api_key: true,
            is_local: false,
            supported_languages: vec![
                "en".to_string(),
                "es".to_string(),
                "fr".to_string(),
                "de".to_string(),
                "it".to_string(),
                "pt".to_string(),
                "ja".to_string(),
                "zh".to_string(),
                "ko".to_string(),
                "nl".to_string(),
                "hi".to_string(),
                "ru".to_string(),
                "uk".to_string(),
                "ar".to_string(),
                "tr".to_string(),
                "pl".to_string(),
                "cs".to_string(),
                "sv".to_string(),
                "vi".to_string(),
            ],
        },
        STTProviderInfo {
            provider_type: "cartesia".to_string(),
            name: "Cartesia".to_string(),
            requires_api_key: true,
            is_local: false,
            supported_languages: crate::stt::cloud::cartesia::SUPPORTED_LANGUAGES
                .iter()
                .map(|l| l.to_string())
                .collect(),
        },
        STTProviderInfo {
            provider_type: "sherpa_onnx".to_string(),
            name: "Sherpa-ONNX (Local, Streaming)".to_string(),
            requires_api_key: false,
            is_local: true,
            supported_languages: vec![
                "en".to_string(),
                "zh".to_string(),
                "de".to_string(),
                "es".to_string(),
                "fr".to_string(),
                "ja".to_string(),
                "ko".to_string(),
                "ru".to_string(),
            ],
        },
        STTProviderInfo {
            provider_type: "ort_streaming".to_string(),
            name: "ORT Streaming (Local)".to_string(),
            requires_api_key: false,
            is_local: true,
            supported_languages: vec![
                "en".to_string(),
                "zh".to_string(),
                "de".to_string(),
                "es".to_string(),
                "fr".to_string(),
                "ja".to_string(),
                "ko".to_string(),
                "ru".to_string(),
            ],
        },
        STTProviderInfo {
            provider_type: "parakeet_tdt".to_string(),
            name: "Parakeet TDT (Best Local)".to_string(),
            requires_api_key: false,
            is_local: true,
            supported_languages: vec![
                "bg".to_string(),
                "hr".to_string(),
                "cs".to_string(),
                "da".to_string(),
                "nl".to_string(),
                "en".to_string(),
                "et".to_string(),
                "fi".to_string(),
                "fr".to_string(),
                "de".to_string(),
                "el".to_string(),
                "hu".to_string(),
                "it".to_string(),
                "lv".to_string(),
                "lt".to_string(),
                "mt".to_string(),
                "pl".to_string(),
                "pt".to_string(),
                "ro".to_string(),
                "sk".to_string(),
                "sl".to_string(),
                "es".to_string(),
                "sv".to_string(),
                "ru".to_string(),
                "uk".to_string(),
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whisper_auto_support_includes_multilingual_models_only() {
        assert!(detects_language(&STTProviderType::WhisperCpp, "tiny"));
        assert!(detects_language(&STTProviderType::WhisperCpp, "ggml-small.bin"));
        assert!(detects_language(&STTProviderType::WhisperCpp, "large-v3-turbo"));
        assert!(!detects_language(&STTProviderType::WhisperCpp, "distil-large-v3"));
        assert!(!detects_language(&STTProviderType::WhisperCpp, "ggml-distil-large-v3.bin"));
        assert!(!detects_language(&STTProviderType::WhisperCpp, "ggml-base.en.bin"));
    }

    #[test]
    fn a_model_left_over_from_another_engine_gives_way_to_the_default() {
        use STTProviderType::*;
        assert_eq!(model_of(&ParakeetTdt, None), "parakeet-tdt-0.6b-v3-int8");
        assert_eq!(model_of(&ParakeetTdt, Some("small")), "parakeet-tdt-0.6b-v3-int8");
        assert_eq!(model_of(&SherpaOnnx, Some("parakeet-tdt-0.6b-v3-int8")), "streaming-zipformer-en-20M");
        for (engine, id) in [
            (ParakeetTdt, "parakeet-tdt-ctc-110m-int8"),
            (ParakeetTdt, "orukeet-v0.1.0-int8"),
            (ParakeetTdt, "custom-nemo-ctc-mine-abc123"),
            (SherpaOnnx, "sense-voice-small"),
        ] {
            assert_eq!(model_of(&engine, Some(id)), id);
        }
    }

    #[test]
    fn every_default_is_a_model_of_its_engine() {
        use STTProviderType::*;
        for engine in [GigaAm, WhisperCpp, SherpaOnnx, OrtStreaming, ParakeetTdt] {
            assert!(get_model(engine.as_str(), default_model(&engine)).is_some(), "{engine:?}");
        }
    }
}
