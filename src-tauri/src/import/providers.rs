//! Which speech-to-text providers can take a file, which one is the default, and
//! turning the user's choice into something [`super::transcribe`] can run.
//!
//! Cartesia is left out: it only works live.
//!
//! What the PC has (keys, downloaded models) is read once into an [`Inventory`];
//! the choices below work on that, so they are tested without an app.

use std::path::PathBuf;

use serde::Serialize;
use serde_json::{Map, Value};

use super::cloud::{DeepgramRequest, DEEPGRAM_MODEL};
use super::transcribe::FileProvider;
use super::ProviderChoice;
use crate::state::AppState;
use crate::user_error::UserError;

pub const DEEPGRAM: &str = "deepgram";
pub const PARAKEET: &str = "parakeet_tdt";

/// A model on this PC.
#[derive(Debug, Clone)]
pub struct LocalModel {
    pub engine: String,
    pub model_id: String,
    pub display_name: String,
    pub accuracy: u8,
    pub speed: u8,
    pub size_bytes: u64,
    pub path: PathBuf,
}

/// What this PC has to transcribe with.
#[derive(Debug, Clone, Default)]
pub struct Inventory {
    pub deepgram_key: Option<String>,
    pub local_models: Vec<LocalModel>,
}

/// A provider as the dialog lists it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ImportProviderOption {
    pub id: String,
    pub model: Option<String>,
    pub label: String,
    /// One line under the name: what it is good for, and where the audio goes.
    pub detail: String,
    pub local: bool,
    /// The audio is sent to this provider's servers.
    pub uploads: bool,
    /// It tells speakers apart by itself.
    pub diarizes: bool,
    pub available: bool,
    pub unavailable_reason: Option<String>,
    pub is_default: bool,
}

/// A provider with the two texts of the list as coded messages (`ImportProviderOption` has them in English only).
#[derive(Debug, Clone)]
pub struct CodedOption {
    pub option: ImportProviderOption,
    pub detail: UserError,
    /// Why it can not be used now (set when `option.available` is false).
    pub unavailable: Option<UserError>,
}

/// What the dialog gets: the option, and the codes of its texts so the window shows them in its language.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ImportProviderListing {
    #[serde(flatten)]
    pub option: ImportProviderOption,
    pub detail_code: String,
    pub detail_params: Map<String, Value>,
    pub unavailable_code: Option<String>,
    pub unavailable_params: Option<Map<String, Value>>,
}

fn has(key: &Option<String>) -> bool {
    key.as_deref().map(str::trim).is_some_and(|k| !k.is_empty())
}

/// The name of a language as the language picker shows it ("ja" is "Japanese"); a code the picker
/// does not list is shown as it came.
pub(crate) fn language_name(code: &str) -> String {
    match code {
        "en" => "English",
        "es" => "Spanish",
        "fr" => "French",
        "de" => "German",
        "it" => "Italian",
        "pt" => "Portuguese",
        "ja" => "Japanese",
        "zh" => "Chinese",
        "ko" => "Korean",
        "nl" => "Dutch",
        "hi" => "Hindi",
        "ru" => "Russian",
        "uk" => "Ukrainian",
        "ar" => "Arabic",
        "tr" => "Turkish",
        "pl" => "Polish",
        "cs" => "Czech",
        "sv" => "Swedish",
        "vi" => "Vietnamese",
        other => return other.to_string(),
    }
    .to_string()
}

/// Whether a model on this PC can follow `language` ("en-US", "fr-FR", "auto"). The languages
/// come from the model registry, the data the model picker's language filter reads; a model
/// the user added is not in it and is trusted.
pub fn local_supports(engine: &str, model_id: &str, language: &str) -> Result<(), UserError> {
    let code = language.split('-').next().unwrap_or(language).to_ascii_lowercase();
    if code == "auto" || code.is_empty() {
        return Ok(());
    }
    let Some(info) = crate::stt::local::downloads::model_registry::get_model(engine, model_id).and_then(|m| m.info.as_ref()) else {
        return Ok(());
    };
    // Empty means English only (the picker reads it the same way).
    let languages: &[&str] = if info.languages.is_empty() { &["en"] } else { info.languages };
    // Norwegian is written "nb" or "no" depending on who lists it.
    let alias = match code.as_str() {
        "no" => "nb",
        "nb" => "no",
        _ => "",
    };
    if languages.iter().any(|l| *l == code || *l == alias) {
        return Ok(());
    }
    // The names are English; the window names the language itself from the codes (`languageCode`, `coversCode`).
    let asked = UserError::new("import.languageEnglishOnly");
    let asked_name = language_name(&code);
    Err(match languages {
        ["en"] => asked.with("language", asked_name).with("languageCode", code.as_str()),
        [one] => UserError::new("import.languageOne").with("language", asked_name).with("languageCode", code.as_str()).with("covers", language_name(one)).with("coversCode", *one),
        many => UserError::new("import.languageMany").with("language", asked_name).with("languageCode", code.as_str()).with("languages", many.len()),
    })
}

/// Every provider that can take a file, with whether it can be used now and why not.
pub fn options(inv: &Inventory, language: &str) -> Vec<ImportProviderOption> {
    coded_options(inv, language).into_iter().map(|c| c.option).collect()
}

/// [`options`] with the coded texts, marked with the default: what the dialog lists.
pub fn listing(inv: &Inventory, language: &str, preferred: Option<(&str, Option<&str>)>) -> Vec<ImportProviderListing> {
    let coded = coded_options(inv, language);
    let mut options: Vec<ImportProviderOption> = coded.iter().map(|c| c.option.clone()).collect();
    mark_default(&mut options, inv, preferred);
    options
        .into_iter()
        .zip(coded)
        .map(|(option, c)| ImportProviderListing {
            option,
            detail_code: c.detail.code,
            detail_params: c.detail.params,
            unavailable_code: c.unavailable.as_ref().map(|u| u.code.clone()),
            unavailable_params: c.unavailable.map(|u| u.params),
        })
        .collect()
}

/// [`options`] with the texts as coded messages.
pub fn coded_options(inv: &Inventory, language: &str) -> Vec<CodedOption> {
    let mut out = Vec::new();

    // Cloud
    out.push(cloud_option(
        DEEPGRAM,
        Some(DEEPGRAM_MODEL.to_string()),
        format!("Deepgram ({DEEPGRAM_MODEL})"),
        UserError::new("import.detailDeepgram").with("service", "Deepgram"),
        true,
        has(&inv.deepgram_key),
        UserError::new("import.needKey").with("service", "Deepgram"),
    ));
    // On this PC
    for m in &inv.local_models {
        let reason = local_supports(&m.engine, &m.model_id, language).err();
        let detail = size_note(m.size_bytes);
        out.push(CodedOption {
            option: ImportProviderOption {
                id: m.engine.clone(),
                model: Some(m.model_id.clone()),
                label: m.display_name.clone(),
                detail: detail.message.clone(),
                local: true,
                uploads: false,
                diarizes: false,
                available: reason.is_none(),
                unavailable_reason: reason.as_ref().map(|r| r.message.clone()),
                is_default: false,
            },
            detail,
            unavailable: reason,
        });
    }
    out
}

/// "Stays on this PC. 150 MB on disk."
fn size_note(bytes: u64) -> UserError {
    if bytes >= 1_000_000_000 {
        UserError::new("import.detailLocalGb").with("size", format!("{:.1}", bytes as f64 / 1e9))
    } else {
        UserError::new("import.detailLocalMb").with("size", bytes / 1_000_000)
    }
}

fn cloud_option(id: &str, model: Option<String>, label: String, detail: UserError, diarizes: bool, available: bool, reason: UserError) -> CodedOption {
    let unavailable = (!available).then_some(reason);
    CodedOption {
        option: ImportProviderOption {
            id: id.to_string(),
            model,
            label,
            detail: detail.message.clone(),
            local: false,
            uploads: true,
            diarizes,
            available,
            unavailable_reason: unavailable.as_ref().map(|r| r.message.clone()),
            is_default: false,
        },
        detail,
        unavailable,
    }
}

/// How good a local model is, for picking the best one: accuracy first, then speed.
fn local_rank(m: &LocalModel) -> (u8, u8, u64) {
    (m.accuracy, m.speed, m.size_bytes)
}

/// Marks the default: the provider of the "Them" side when it can take a file, else the best
/// model downloaded to this PC, else the first cloud one that is set up.
pub fn mark_default(options: &mut [ImportProviderOption], inv: &Inventory, preferred: Option<(&str, Option<&str>)>) {
    let matches_preferred = |o: &ImportProviderOption| match preferred {
        Some((id, model)) => o.id == id && (model.is_none() || o.model.as_deref() == model || !o.local),
        None => false,
    };
    let chosen = options
        .iter()
        .position(|o| o.available && matches_preferred(o))
        .or_else(|| {
            options
                .iter()
                .enumerate()
                .filter(|(_, o)| o.available && o.local)
                .max_by_key(|(_, o)| inv.local_models.iter().find(|m| m.engine == o.id && Some(&m.model_id) == o.model.as_ref()).map(local_rank).unwrap_or_default())
                .map(|(i, _)| i)
        })
        .or_else(|| options.iter().position(|o| o.available));
    if let Some(i) = chosen {
        options[i].is_default = true;
    }
}

/// The inventory of this app: the stored key and the downloaded models.
pub fn inventory(state: &AppState) -> Inventory {
    let deepgram_key = state.credentials.as_ref().and_then(|c| c.lock().ok()).and_then(|c| c.get_key(DEEPGRAM).ok().flatten());
    let mut local_models = Vec::new();
    if let Some(manager) = state.model_manager.as_ref().and_then(|m| m.lock().ok()) {
        for engine in manager.list_engines_with_status() {
            for m in engine.models.iter().filter(|m| m.is_downloaded) {
                if let Some(path) = manager.get_model_path(&engine.engine, &m.definition.model_id) {
                    local_models.push(LocalModel {
                        engine: engine.engine.clone(),
                        model_id: m.definition.model_id.to_string(),
                        display_name: m.definition.display_name.to_string(),
                        accuracy: m.definition.accuracy_rating,
                        speed: m.definition.speed_rating,
                        size_bytes: m.definition.size_bytes,
                        path,
                    });
                }
            }
        }
    }
    Inventory { deepgram_key, local_models }
}

/// The provider the user chose, ready to run. `Err` is a sentence for the dialog or the failed job.
pub fn resolve(inv: &Inventory, choice: &ProviderChoice, language: &str, vocabulary: &[String]) -> Result<FileProvider, UserError> {
    match choice.id.as_str() {
        DEEPGRAM => {
            let api_key = inv.deepgram_key.clone().filter(|k| !k.trim().is_empty()).ok_or_else(|| UserError::new("import.needKey").with("service", "Deepgram"))?;
            let keyterms = crate::vocabulary::deepgram_keyterms(DEEPGRAM_MODEL, &[], vocabulary);
            Ok(FileProvider::Deepgram(DeepgramRequest { base_url: "https://api.deepgram.com".to_string(), api_key, language: language.to_string(), keyterms }))
        }
        PARAKEET => {
            let wanted = choice.model.as_deref();
            let model = inv
                .local_models
                .iter()
                .filter(|m| m.engine == PARAKEET && wanted.is_none_or(|w| m.model_id == w))
                .max_by_key(|m| local_rank(m))
                .ok_or_else(|| UserError::new("model.notDownloaded").with("model", wanted.unwrap_or(PARAKEET)))?;
            local_supports(&model.engine, &model.model_id, language)?;
            Ok(FileProvider::Local { model_dir: model.path.clone() })
        }
        other => Err(UserError::new("import.cannotTakeFile").with("provider", other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const V3: &str = "parakeet-tdt-0.6b-v3-int8";
    const ENGLISH: &str = "parakeet-tdt-ctc-110m-int8";

    fn local(id: &str, accuracy: u8, speed: u8) -> LocalModel {
        LocalModel { engine: PARAKEET.into(), model_id: id.into(), display_name: id.into(), accuracy, speed, size_bytes: 150_000_000, path: PathBuf::from(format!("C:/models/{id}")) }
    }

    fn pc(key: Option<&str>, local_models: Vec<LocalModel>) -> Inventory {
        Inventory { deepgram_key: key.map(str::to_string), local_models }
    }

    /// The default of the list: its id and model.
    fn default_of(inventory: &Inventory, language: &str, preferred: Option<(&str, Option<&str>)>) -> Option<(String, Option<String>)> {
        let mut listed = options(inventory, language);
        mark_default(&mut listed, inventory, preferred);
        assert!(listed.iter().filter(|o| o.is_default).count() <= 1);
        listed.into_iter().find(|o| o.is_default).map(|o| (o.id, o.model))
    }

    #[test]
    fn deepgram_without_a_key_says_what_to_do_and_that_the_audio_is_sent() {
        let listed = options(&pc(None, vec![]), "en-US");
        assert_eq!(listed.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), [DEEPGRAM]);
        let deepgram = &listed[0];
        assert!(!deepgram.available && deepgram.unavailable_reason.as_deref().unwrap().contains("Settings, STT Providers"), "{deepgram:?}");
        assert!(deepgram.uploads && !deepgram.local && deepgram.diarizes);
        assert!(deepgram.detail.contains("Your audio is sent to"), "the privacy note is on the option: {}", deepgram.detail);
        assert!(options(&pc(Some("k"), vec![]), "en-US")[0].available);
    }

    #[test]
    fn downloaded_models_are_listed_as_staying_on_this_pc() {
        let listed = options(&pc(None, vec![local(V3, 5, 3)]), "en-US");
        let v3 = listed.iter().find(|o| o.model.as_deref() == Some(V3)).unwrap();
        assert!(v3.local && !v3.uploads && v3.available);
        assert!(v3.detail.starts_with("Stays on this PC"));
    }

    #[test]
    fn a_model_is_not_offered_for_a_language_it_does_not_cover() {
        let inventory = pc(None, vec![local(ENGLISH, 4, 5), local(V3, 5, 3)]);
        let available = |language: &str| options(&inventory, language).iter().filter(|o| o.local).map(|o| o.available).collect::<Vec<_>>();
        assert_eq!(available("en-US"), [true, true]);
        assert_eq!(available("de-DE"), [false, true]);
        assert_eq!(available("ja-JP"), [false, false]);
        assert_eq!(available("auto"), [true, true], "auto-detect does not rule models out");
        assert_eq!(local_supports(PARAKEET, ENGLISH, "ja-JP").unwrap_err().message, "Doesn't cover Japanese: this model is English only.");
        assert!(local_supports(PARAKEET, "custom-nemo-ctc-mine", "ja-JP").is_ok(), "a model the user added is trusted");
    }

    #[test]
    fn the_default_is_the_them_provider_when_it_can_take_a_file() {
        let inventory = pc(Some("k"), vec![local(ENGLISH, 4, 5), local(V3, 5, 3)]);
        assert_eq!(default_of(&inventory, "en-US", Some((DEEPGRAM, None))).unwrap().0, DEEPGRAM);
        assert_eq!(default_of(&inventory, "en-US", Some((PARAKEET, Some(ENGLISH)))), Some((PARAKEET.into(), Some(ENGLISH.into()))));
    }

    #[test]
    fn a_them_provider_that_cannot_take_a_file_gives_the_best_local_model_then_deepgram() {
        let models = || vec![local(ENGLISH, 4, 5), local(V3, 5, 3)];
        let best = Some((PARAKEET.to_string(), Some(V3.to_string())));
        assert_eq!(default_of(&pc(Some("k"), models()), "en-US", Some(("cartesia", None))), best);
        assert_eq!(default_of(&pc(None, models()), "en-US", Some((DEEPGRAM, None))), best, "no key");
        assert_eq!(default_of(&pc(None, models()), "de-DE", Some((PARAKEET, Some(ENGLISH)))), best, "the wrong language");
        assert_eq!(default_of(&pc(Some("k"), vec![]), "en-US", None).unwrap().0, DEEPGRAM);
        assert_eq!(default_of(&pc(None, vec![]), "en-US", None), None);
    }

    #[test]
    fn deepgram_is_built_with_the_key_the_model_and_the_vocabulary() {
        let vocabulary = vec!["NexQ".to_string(), "Kubernetes".to_string()];
        let choice = ProviderChoice { id: DEEPGRAM.into(), model: Some("nova-3".into()) };
        let FileProvider::Deepgram(req) = resolve(&pc(Some("dg"), vec![]), &choice, "en-US", &vocabulary).unwrap() else { panic!() };
        assert_eq!((req.api_key.as_str(), req.language.as_str()), ("dg", "en-US"));
        assert_eq!(req.keyterms, vocabulary);
        assert!(resolve(&pc(None, vec![]), &choice, "en-US", &[]).unwrap_err().message.contains("Deepgram key"));
    }

    #[test]
    fn a_local_model_resolves_to_its_folder_and_a_missing_one_says_to_download_it() {
        let inventory = pc(None, vec![local(ENGLISH, 4, 5), local(V3, 5, 3)]);
        let resolved = |model: Option<&str>, language: &str| {
            resolve(&inventory, &ProviderChoice { id: PARAKEET.into(), model: model.map(str::to_string) }, language, &[])
        };
        let FileProvider::Local { model_dir } = resolved(Some(ENGLISH), "en-US").unwrap() else { panic!() };
        assert_eq!(model_dir, PathBuf::from(format!("C:/models/{ENGLISH}")));
        let FileProvider::Local { model_dir } = resolved(None, "de-DE").unwrap() else { panic!() };
        assert_eq!(model_dir, PathBuf::from(format!("C:/models/{V3}")), "the best one");
        assert_eq!(resolved(Some("orukeet-v0.1.0-int8"), "en-US").unwrap_err().code, "model.notDownloaded");
        let wrong_language = resolved(None, "ja-JP").unwrap_err();
        assert_eq!(wrong_language.code, "import.languageMany");
        assert!(wrong_language.message.contains("Doesn't cover Japanese") && wrong_language.message.contains("covers 25 languages"), "{wrong_language}");
        assert_eq!(wrong_language.params["languageCode"], "ja");
    }

    #[test]
    fn providers_that_take_no_file_are_refused() {
        for id in ["cartesia", "nonsense"] {
            let err = resolve(&pc(None, vec![]), &ProviderChoice { id: id.into(), model: None }, "en", &[]).unwrap_err();
            assert!(err.message.contains("can not take a file"), "{id}: {err}");
        }
    }
}
