//! What is known about the providers and their models: what they are called, which one
//! a side gets without a choice, and whether it detects the language.
//!
//! The downloadable models with their languages are in `local::downloads::model_registry`;
//! nothing is guessed from a model's name here.

use super::local::downloads::custom_models::is_custom_id;
use super::local::downloads::model_registry::get_model;
use super::provider::STTProviderType;

/// The Parakeet model a side runs when none is chosen.
pub const DEFAULT_PARAKEET: &str = "parakeet-tdt-0.6b-v3-int8";

/// The Parakeet model a side runs: the chosen one, unless there is no such model (any more).
pub fn parakeet_model(chosen: Option<&str>) -> &str {
    match chosen {
        Some(id) if is_custom_id(id) || get_model(STTProviderType::ParakeetTdt.as_str(), id).is_some() => id,
        Some(id) => {
            log::warn!("Parakeet has no model '{id}', using its default");
            DEFAULT_PARAKEET
        }
        None => DEFAULT_PARAKEET,
    }
}

/// Whether `provider` + `model` can detect the spoken language on its own.
/// Mirrors `supportsSTTAutoDetection` in `src/lib/sttLanguages.ts`; both sides
/// check the same table (`src/lib/autoDetectCases.json`, tested on both sides).
pub fn detects_language(provider: &STTProviderType, model: &str) -> bool {
    match provider {
        STTProviderType::Deepgram => matches!(model, "nova-3" | "nova-3-general" | "flux-general-multi"),
        STTProviderType::Cartesia => true,
        // A Parakeet with more than one language finds out itself which it hears. The languages of a
        // model the user added are not known: they know what it is for.
        STTProviderType::ParakeetTdt => {
            is_custom_id(model)
                || get_model(provider.as_str(), model)
                    .and_then(|model| model.info.as_ref())
                    .is_some_and(|info| info.languages.len() > 1)
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_that_is_not_there_any_more_gives_way_to_the_default() {
        assert_eq!(parakeet_model(None), DEFAULT_PARAKEET);
        assert_eq!(parakeet_model(Some("small")), DEFAULT_PARAKEET);
        for id in ["parakeet-tdt-ctc-110m-int8", "orukeet-v0.1.0-int8", "custom-nemo-ctc-mine-abc123"] {
            assert_eq!(parakeet_model(Some(id)), id);
        }
        assert!(get_model(STTProviderType::ParakeetTdt.as_str(), DEFAULT_PARAKEET).is_some());
    }
}
