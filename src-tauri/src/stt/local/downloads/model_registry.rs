// Static metadata for all downloadable local STT models.

use serde::Serialize;

use super::model_discovery::{JOINT_DECODER, JOINT_ENCODER, JOINT_TOKENS};

#[derive(Debug, Clone, Serialize)]
pub struct ModelDefinition {
    pub engine: &'static str,
    pub model_id: &'static str,
    pub display_name: &'static str,
    pub size_bytes: u64,
    pub download: Download,
    pub accuracy_rating: u8,
    pub speed_rating: u8,
    /// The file or folder it becomes in the models folder.
    pub filename: &'static str,
    /// What the model picker shows besides the ratings; `None` for models that predate it.
    pub info: Option<ModelInfo>,
}

/// What is downloaded for a model.
#[derive(Debug, Clone, Copy, Serialize)]
pub enum Download {
    /// A .tar.bz2 archive with the model's folder in it.
    Archive(RemoteFile),
    File(RemoteFile),
    /// The files of the model's folder, one by one.
    Folder(&'static [RemoteFile]),
}

impl Download {
    pub fn files(&self) -> &[RemoteFile] {
        match self {
            Self::Archive(file) | Self::File(file) => std::slice::from_ref(file),
            Self::Folder(files) => files,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct RemoteFile {
    /// What it is called in the model's folder; not used for an archive or a lone file.
    pub name: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
}

/// Picker details for a model: what it costs to run.
#[derive(Debug, Clone, Serialize)]
pub struct ModelInfo {
    /// Licence name as the model's own page gives it.
    pub license: &'static str,
    pub license_url: &'static str,
    /// Memory one running copy needs, in MB (peak working set measured on the CPU). Each
    /// side of a meeting runs its own copy.
    pub ram_mb: u32,
    /// It runs on the video card: `ram_mb` is video memory, and both sides share one copy.
    pub video_card: bool,
    /// Languages it transcribes (two-letter codes); empty means English only.
    pub languages: &'static [&'static str],
    /// Where `ram_mb` comes from, for the tooltip next to it.
    pub ram_source: &'static str,
    /// Accuracy numbers its makers (or a public leaderboard) published. Only what a source
    /// states; empty means nothing was published for this exact model.
    pub benchmarks: &'static [PublishedWer],
}

/// One published error rate: what was measured, on which dataset, and where it is written.
#[derive(Debug, Clone, Serialize)]
pub struct PublishedWer {
    /// "WER" or "CER" (Chinese is scored per character).
    pub metric: &'static str,
    /// The dataset and split, as the source names them.
    pub dataset: &'static str,
    pub percent: f32,
    /// Decoding or chunk detail the number depends on ("greedy decoding"); may be empty.
    pub note: &'static str,
    /// Name of the page or paper that states the number.
    pub source: &'static str,
    pub source_url: &'static str,
}


const RAM_MEASURED: &str = "Peak working set measured on the CPU";
const RAM_ESTIMATED: &str = "Estimated from the model files (about 1.3 times their size), not measured";

const VRAM_MEASURED: &str = "Video memory measured on an RTX 3060 after hundreds of runs over up to 15 s of audio; one copy serves both sides";

const LIC_APACHE: (&str, &str) = ("Apache-2.0", "https://www.apache.org/licenses/LICENSE-2.0");
const LIC_CC_BY: (&str, &str) = ("CC-BY-4.0", "https://creativecommons.org/licenses/by/4.0/");
const LIC_CC_BY_SA: (&str, &str) = ("CC-BY-SA-4.0", "https://creativecommons.org/licenses/by-sa/4.0/");

const PARAKEET_V3_URL: &str = "https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3";
const PARAKEET_110M_URL: &str = "https://huggingface.co/nvidia/parakeet-tdt_ctc-110m";
/// The 25 European languages of Parakeet TDT 0.6B v3.
pub const PARAKEET_V3_LANGUAGES: &[&str] = &[
    "bg", "hr", "cs", "da", "nl", "en", "et", "fi", "fr", "de", "el", "hu", "it", "lv", "lt", "mt",
    "pl", "pt", "ro", "sk", "sl", "es", "sv", "ru", "uk",
];

const fn wer(dataset: &'static str, percent: f32, note: &'static str, source: &'static str, source_url: &'static str) -> PublishedWer {
    PublishedWer { metric: "WER", dataset, percent, note, source, source_url }
}

static PARAKEET_V3_WER: &[PublishedWer] = &[
    wer("LibriSpeech test-clean", 1.93, "", "Model card", PARAKEET_V3_URL),
    wer("LibriSpeech test-other", 3.59, "", "Model card", PARAKEET_V3_URL),
];
static PARAKEET_110M_WER: &[PublishedWer] = &[
    wer("LibriSpeech test-clean", 2.4, "transducer decoder, greedy", "Model card", PARAKEET_110M_URL),
    wer("LibriSpeech test-other", 5.2, "transducer decoder, greedy", "Model card", PARAKEET_110M_URL),
];
const ORUKEET_URL: &str = "https://huggingface.co/oruk/orukeet";
static ORUKEET_WER: &[PublishedWer] = &[
    wer("FLEURS test, 25 languages pooled", 9.85, "self-reported, not independently verified", "Model card", ORUKEET_URL),
    wer("FLEURS English (en_us) test", 3.82, "self-reported, not independently verified", "Model card", ORUKEET_URL),
];
const PSY2_URL: &str = "https://huggingface.co/qvac/TranscribePsy2-0.6B-ggufs";
static PSY2_WER: &[PublishedWer] = &[
    wer("Open ASR Leaderboard, 7 English test sets, average", 5.5, "original weights, self-reported", "Model card", PSY2_URL),
    wer("Common Voice 25.0, 24 languages, average", 13.18, "original weights, self-reported", "Model card", PSY2_URL),
];
const ULTRA_URL: &str = "https://huggingface.co/Olicorne/parakeet-tdt-0.6b-v3-ultra-onnx";
static ULTRA_WER: &[PublishedWer] = &[
    wer("FLEURS validation, 25 languages, average", 10.95, "this int8 file, self-reported", "Model card", ULTRA_URL),
];

/// NVIDIA Parakeet TDT models — CTC/TDT architecture, ONNX format.
/// #1 on Open ASR Leaderboard (~6% WER).
static PARAKEET_TDT_MODELS: &[ModelDefinition] = &[
    ModelDefinition {
        engine: "parakeet_tdt",
        model_id: "parakeet-tdt-0.6b-v3-int8",
        display_name: "Parakeet TDT 0.6B v3 (int8, best accuracy)",
        // 466 MB. sherpa-onnx replaced this release asset on 2026-12-14 (PR 4510, keeps 29 FP32
        // convolutions to reduce dropped words); the size and checksum are those of the new file,
        // as GitHub reports them (`scripts/check-model-downloads.mjs` compares them before a release).
        size_bytes: 488_251_891,
        download: Download::Archive(RemoteFile {
            name: "",
            url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2",
            sha256: "a2bc508667e1016024d4a335627c1f3d866a0b9e70a2279fed299b18e756e3d1",
        }),
        accuracy_rating: 5,
        speed_rating: 3,
        filename: "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8",
        info: Some(ModelInfo {
            license: LIC_CC_BY.0,
            license_url: LIC_CC_BY.1,
            // Peak working set of the real pipeline over a 17 minute meeting, 4 threads (1197 MB, rounded).
            ram_mb: 1200,
            video_card: false,
            languages: PARAKEET_V3_LANGUAGES,
            ram_source: RAM_MEASURED,
            benchmarks: PARAKEET_V3_WER,
        }),
    },
    // For the video card (`parakeet::one_copy`): int8 exports for ONNX Runtime's WebGPU provider with
    // decoder and joiner in one file. Each URL is pinned to a full commit. The same files run on the
    // processor when the card fails.
    // Tether's fine-tune of Parakeet v3, exported by konstbet.
    ModelDefinition {
        engine: "parakeet_tdt",
        model_id: "transcribepsy2-0.6b-gpu-int8",
        display_name: "TranscribePsy2 0.6B (video card)",
        size_bytes: 708_470_026,
        download: Download::Folder(&[
            RemoteFile {
                name: JOINT_ENCODER,
                url: "https://huggingface.co/konstbet/transcribepsy2-0.6b-onnx/resolve/c785f69a3210491ee38973c7856fa55e23a9c21d/int8/encoder-model.int8.onnx",
                sha256: "bce2a294606ee408ece417107a1ebdbf7d31869e9f59ea7194ac3503cec0b354",
            },
            RemoteFile {
                name: JOINT_DECODER,
                url: "https://huggingface.co/konstbet/transcribepsy2-0.6b-onnx/resolve/c785f69a3210491ee38973c7856fa55e23a9c21d/int8/decoder_joint-model.int8.onnx",
                sha256: "4a3db420d594f178c5fc71576090b0e7b6bb24dce65d92c02618a9c1c2362258",
            },
            RemoteFile {
                name: JOINT_TOKENS,
                url: "https://huggingface.co/konstbet/transcribepsy2-0.6b-onnx/resolve/c785f69a3210491ee38973c7856fa55e23a9c21d/vocab.txt",
                sha256: "8b1f78a464db18e0e11411882908a3062526d0fe742e8a41c6e9ac6f834b1811",
            },
        ]),
        accuracy_rating: 5,
        speed_rating: 5,
        filename: "transcribepsy2-0.6b-gpu-int8",
        info: Some(ModelInfo {
            license: LIC_APACHE.0,
            license_url: LIC_APACHE.1,
            ram_mb: 1500,
            video_card: true,
            languages: PARAKEET_V3_LANGUAGES,
            ram_source: VRAM_MEASURED,
            benchmarks: PSY2_WER,
        }),
    },
    // Moondream's post-trained Parakeet v3, exported by Olicorne.
    ModelDefinition {
        engine: "parakeet_tdt",
        model_id: "parakeet-ultra-0.6b-gpu-int8",
        display_name: "Parakeet Ultra 0.6B (video card)",
        size_bytes: 667_729_022,
        download: Download::Folder(&[
            RemoteFile {
                name: JOINT_ENCODER,
                url: "https://huggingface.co/Olicorne/parakeet-tdt-0.6b-v3-ultra-onnx/resolve/1024c48eabd5238be40858ec784ddd2c67ab0a5a/int8/encoder-model.int8.onnx",
                sha256: "714047d70be4b612dce02e0ab2f9e0d6552f78adc421f408d154070796bc2dcf",
            },
            RemoteFile {
                name: JOINT_DECODER,
                url: "https://huggingface.co/Olicorne/parakeet-tdt-0.6b-v3-ultra-onnx/resolve/1024c48eabd5238be40858ec784ddd2c67ab0a5a/int8/decoder_joint-model.int8.onnx",
                sha256: "667ffde2242a560923cba6bc7f69ef03d736f8a36ca9588f2e6f9fa818cf2fc1",
            },
            RemoteFile {
                name: JOINT_TOKENS,
                url: "https://huggingface.co/Olicorne/parakeet-tdt-0.6b-v3-ultra-onnx/resolve/1024c48eabd5238be40858ec784ddd2c67ab0a5a/vocab.txt",
                sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
            },
        ]),
        accuracy_rating: 5,
        speed_rating: 5,
        filename: "parakeet-ultra-0.6b-gpu-int8",
        info: Some(ModelInfo {
            license: LIC_CC_BY.0,
            license_url: LIC_CC_BY.1,
            ram_mb: 2000,
            video_card: true,
            languages: PARAKEET_V3_LANGUAGES,
            ram_source: VRAM_MEASURED,
            benchmarks: ULTRA_WER,
        }),
    },
    // The same Parakeet v3 as above, exported by Olicorne.
    ModelDefinition {
        engine: "parakeet_tdt",
        model_id: "parakeet-tdt-0.6b-v3-gpu-int8",
        display_name: "Parakeet TDT 0.6B v3 (video card)",
        size_bytes: 667_821_431,
        download: Download::Folder(&[
            RemoteFile {
                name: JOINT_ENCODER,
                url: "https://huggingface.co/Olicorne/parakeet-tdt-0.6b-v3-optimized-onnx/resolve/f005869a3306b471d234799717199cc0dfcf297e/int8/encoder-model.int8.onnx",
                sha256: "019f798a42be5eee029d8591116308df8e8adf1f55a6292c15f1bd5583f04af4",
            },
            RemoteFile {
                name: JOINT_DECODER,
                url: "https://huggingface.co/Olicorne/parakeet-tdt-0.6b-v3-optimized-onnx/resolve/f005869a3306b471d234799717199cc0dfcf297e/int8/decoder_joint-model.int8.onnx",
                sha256: "e21a2ce74fb391c4463fd6972b68e2d5b0dedee3f026fdd88100f268f9f37ff7",
            },
            RemoteFile {
                name: JOINT_TOKENS,
                url: "https://huggingface.co/Olicorne/parakeet-tdt-0.6b-v3-optimized-onnx/resolve/f005869a3306b471d234799717199cc0dfcf297e/vocab.txt",
                sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
            },
        ]),
        accuracy_rating: 5,
        speed_rating: 5,
        filename: "parakeet-tdt-0.6b-v3-gpu-int8",
        info: Some(ModelInfo {
            license: LIC_CC_BY.0,
            license_url: LIC_CC_BY.1,
            ram_mb: 2000,
            video_card: true,
            languages: PARAKEET_V3_LANGUAGES,
            ram_source: VRAM_MEASURED,
            benchmarks: PARAKEET_V3_WER,
        }),
    },
    // Orukeet: Oruk's multilingual fine-tune of Parakeet TDT 0.6B v3 (same
    // 25 languages, same sherpa-onnx transducer layout). Weights are
    // CC-BY-SA-4.0, see https://huggingface.co/oruk/orukeet. The URL is
    // pinned to a full commit and the archive to its SHA-256 (the value the
    // repository's own manifest and Hugging Face's LFS record also give).
    ModelDefinition {
        engine: "parakeet_tdt",
        model_id: "orukeet-v0.1.0-int8",
        display_name: "Orukeet v0.1.0 (int8, Parakeet fine-tune)",
        size_bytes: 486_807_585, // 464 MB
        download: Download::Archive(RemoteFile {
            name: "",
            url: "https://huggingface.co/oruk/orukeet/resolve/55a984d46f68323301837194ce647c702f55facc/onnx/sherpa-onnx-orukeet-v0.1.0-int8.tar.bz2",
            sha256: "f9191f30178cc9122ce2f023bf9fefafc822028307b0efa4caff645ba3fe8d0a",
        }),
        accuracy_rating: 5,
        speed_rating: 3,
        filename: "sherpa-onnx-orukeet-v0.1.0-int8",
        info: Some(ModelInfo {
            license: LIC_CC_BY_SA.0,
            license_url: LIC_CC_BY_SA.1,
            // Peak working set of the real pipeline over a 17 minute meeting, 4 threads (1194 MB, rounded).
            ram_mb: 1200,
            video_card: false,
            languages: PARAKEET_V3_LANGUAGES,
            ram_source: RAM_MEASURED,
            benchmarks: ORUKEET_WER,
        }),
    },
    ModelDefinition {
        engine: "parakeet_tdt",
        model_id: "parakeet-tdt-ctc-110m-int8",
        display_name: "Parakeet CTC 110M (int8, fast & lightweight)",
        size_bytes: 104_857_600, // 100 MB
        download: Download::Archive(RemoteFile {
            name: "",
            url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet_tdt_ctc_110m-en-36000-int8.tar.bz2",
            sha256: "17f945007b52ccd8b7200ffc7c5652e9e8e961dfdf479cefcabd06cf5703630b",
        }),
        accuracy_rating: 4,
        speed_rating: 5,
        filename: "sherpa-onnx-nemo-parakeet_tdt_ctc_110m-en-36000-int8",
        info: Some(ModelInfo {
            license: LIC_CC_BY.0,
            license_url: LIC_CC_BY.1,
            ram_mb: 250,
            video_card: false,
            languages: &[],
            ram_source: RAM_ESTIMATED,
            benchmarks: PARAKEET_110M_WER,
        }),
    },
];

/// Engine name of the speaker model. Not in `get_engines()`: it is not a
/// speech recognizer and must not appear in the speech model pickers; it is
/// downloaded through the same commands from its own setting.
pub const SPEAKER_ENGINE: &str = "diarization";
/// The speaker model "Tell speakers apart on this PC" uses.
pub const SPEAKER_MODEL_ID: &str = "campplus-en-voxceleb";

/// 3D-Speaker CAM++ speaker embedding (Apache-2.0), ONNX export from the
/// sherpa-onnx speaker-recognition release.
static SPEAKER_MODELS: &[ModelDefinition] = &[ModelDefinition {
    engine: SPEAKER_ENGINE,
    model_id: SPEAKER_MODEL_ID,
    display_name: "Speaker model (CAM++, 28 MB)",
    size_bytes: 29_596_979,
    download: Download::File(RemoteFile {
        name: "",
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx",
        sha256: "98daf9bcf1c8abf3db374fec4c27a5eda7c58705bb3f180d057b085a72a88bb5",
    }),
    accuracy_rating: 4,
    speed_rating: 5,
    filename: "3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx",
    info: None,
}];

/// Get all model definitions for a given engine.
pub fn get_models_for_engine(engine: &str) -> &'static [ModelDefinition] {
    match engine {
        SPEAKER_ENGINE => SPEAKER_MODELS,
        "parakeet_tdt" => PARAKEET_TDT_MODELS,
        _ => &[],
    }
}

/// Get a specific model definition by engine and model_id.
pub fn get_model(engine: &str, model_id: &str) -> Option<&'static ModelDefinition> {
    get_models_for_engine(engine)
        .iter()
        .find(|m| m.model_id == model_id)
}

/// Engine metadata for the frontend.
#[derive(Debug, Clone, Serialize)]
pub struct EngineInfo {
    pub engine: &'static str,
    pub name: &'static str,
    pub description: &'static str,
}

/// Get all available engine metadata.
pub fn get_engines() -> Vec<EngineInfo> {
    vec![
        EngineInfo {
            engine: "parakeet_tdt",
            name: "Parakeet TDT",
            description: "NVIDIA Parakeet TDT 0.6B — #1 on Open ASR Leaderboard (~6% WER). CTC/TDT architecture via ONNX Runtime.",
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_archive_model_extracts_into_the_folder_named_by_its_url() {
        for model in every_model() {
            let Download::Archive(archive) = model.download else { continue };
            let stem = archive.url.rsplit('/').next().unwrap().trim_end_matches(".tar.bz2");
            assert_eq!(model.filename, stem, "{}", model.model_id);
        }
    }

    #[test]
    fn model_ids_are_unique() {
        let models = every_model();
        for (i, a) in models.iter().enumerate() {
            assert!(models[i + 1..].iter().all(|b| b.model_id != a.model_id), "{}", a.model_id);
        }
    }

    fn every_model() -> Vec<&'static ModelDefinition> {
        get_engines().iter().flat_map(|e| get_models_for_engine(e.engine)).collect()
    }

    /// They come from repositories NexQ does not control, so the URL names one 40-character
    /// commit: a branch or a short hash could change under us.
    #[test]
    fn a_hugging_face_download_is_pinned_to_a_commit() {
        for file in every_model().iter().flat_map(|model| model.download.files()).filter(|file| file.url.starts_with("https://huggingface.co/")) {
            let commit = file.url.split("/resolve/").nth(1).and_then(|rest| rest.split('/').next()).unwrap_or("");
            assert!(commit.len() == 40 && commit.chars().all(|c| c.is_ascii_hexdigit()), "{}", file.url);
        }
    }

    #[test]
    fn a_model_for_the_video_card_has_the_files_it_is_recognized_by() {
        for model in every_model() {
            let names: Vec<_> = model.download.files().iter().map(|file| file.name).collect();
            let joint = names == [JOINT_ENCODER, JOINT_DECODER, JOINT_TOKENS];
            assert_eq!(model.info.as_ref().unwrap().video_card, joint, "{}", model.model_id);
        }
    }

    #[test]
    fn orukeet_says_its_licence_languages_and_numbers() {
        let oruk = get_model("parakeet_tdt", "orukeet-v0.1.0-int8").unwrap();
        let info = oruk.info.as_ref().unwrap();
        assert_eq!(info.license, "CC-BY-SA-4.0", "share-alike: the licence has to be said");
        assert_eq!(info.languages, PARAKEET_V3_LANGUAGES);
        assert!(!info.benchmarks.is_empty() && info.benchmarks.iter().all(|b| b.note.contains("self-reported")));
    }

    #[test]
    fn every_download_has_a_sha256_that_agrees_for_a_shared_download() {
        let files: Vec<_> = every_model().iter().flat_map(|model| model.download.files().to_vec()).collect();
        for file in &files {
            let sha = file.sha256;
            assert!(
                sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "{}: not a lowercase SHA-256: {sha:?}",
                file.url
            );
            for other in files.iter().filter(|other| other.url == file.url) {
                assert_eq!(other.sha256, sha, "{}", file.url);
            }
        }
    }

    #[test]
    fn every_model_says_its_licence_and_memory() {
        for model in every_model() {
            let info = model.info.as_ref().unwrap_or_else(|| panic!("{} has no details", model.model_id));
            assert!(!info.license.is_empty() && info.license_url.starts_with("https://"), "{}", model.model_id);
            assert!(info.ram_mb >= 100, "{} RAM {}", model.model_id, info.ram_mb);
            assert!(!info.ram_source.is_empty(), "{}", model.model_id);
        }
    }

    #[test]
    fn published_numbers_name_their_dataset_and_link_their_source() {
        for model in every_model() {
            let info = model.info.as_ref().unwrap();
            assert!(!info.benchmarks.is_empty(), "{}", model.model_id);
            for wer in info.benchmarks {
                assert!(wer.metric == "WER" || wer.metric == "CER", "{}", model.model_id);
                assert!(!wer.dataset.is_empty() && !wer.source.is_empty(), "{}", model.model_id);
                assert!(wer.source_url.starts_with("https://"), "{}: {}", model.model_id, wer.source_url);
                assert!(wer.percent > 0.0 && wer.percent < 60.0, "{}: {}", model.model_id, wer.percent);
            }
        }
    }

    #[test]
    fn the_frontend_fixture_of_every_models_published_numbers_is_current() {
        // The model manager's test (src/settings/ModelDetails.test.tsx) lays out every registry model's
        // numbers from this file, to prove that no model shows the same link twice. If the registry
        // changes, `NEXQ_UPDATE_FIXTURES=1 cargo test --lib frontend_fixture` rewrites it.
        // The percent is written with the two decimals the sources state (an f32 would print as 1.9299999...).
        let two_decimals = |p: f32| format!("{p:.2}").parse::<f64>().unwrap();
        let current: std::collections::BTreeMap<String, serde_json::Value> = every_model()
            .into_iter()
            .map(|m| {
                let numbers: Vec<serde_json::Value> = m
                    .info
                    .as_ref()
                    .unwrap()
                    .benchmarks
                    .iter()
                    .map(|b| serde_json::json!({ "metric": b.metric, "dataset": b.dataset, "percent": two_decimals(b.percent), "note": b.note, "source": b.source, "source_url": b.source_url }))
                    .collect();
                (format!("{}/{}", m.engine, m.model_id), serde_json::Value::Array(numbers))
            })
            .collect();
        let current = serde_json::to_value(&current).unwrap();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("src").join("settings").join("__fixtures__").join("registry-benchmarks.json");
        if std::env::var("NEXQ_UPDATE_FIXTURES").is_ok_and(|v| v == "1") {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, serde_json::to_string_pretty(&current).unwrap() + "\n").unwrap();
        }
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("the fixture exists")).unwrap();
        assert_eq!(saved, current, "src/settings/__fixtures__/registry-benchmarks.json is out of date: run with NEXQ_UPDATE_FIXTURES=1");
    }

    #[test]
    fn the_numbers_are_the_ones_the_sources_state() {
        let wer = |engine, id, dataset: &str| -> f32 {
            get_model(engine, id).unwrap().info.as_ref().unwrap().benchmarks.iter().find(|b| b.dataset == dataset).unwrap().percent
        };
        assert_eq!(wer("parakeet_tdt", "parakeet-tdt-0.6b-v3-int8", "LibriSpeech test-clean"), 1.93);
    }

    #[test]
    fn languages_are_listed_for_the_multilingual_models_only() {
        let langs = |engine, id| get_model(engine, id).unwrap().info.as_ref().unwrap().languages;
        assert_eq!(langs("parakeet_tdt", "parakeet-tdt-0.6b-v3-int8").len(), 25);
        assert!(langs("parakeet_tdt", "parakeet-tdt-ctc-110m-int8").is_empty());
    }
}

#[cfg(test)]
mod speaker_model_tests {
    use super::*;

    #[test]
    fn the_speaker_model_downloads_like_any_model_but_is_not_a_speech_engine() {
        let model = get_model(SPEAKER_ENGINE, SPEAKER_MODEL_ID).expect("registered");
        let Download::File(file) = model.download else { panic!("not a lone file") };
        assert_eq!(file.sha256.len(), 64, "the download is verified");
        assert!(file.url.starts_with("https://github.com/k2-fsa/sherpa-onnx/releases/"));
        assert!(model.size_bytes < 40_000_000);
        assert!(
            get_engines().iter().all(|e| e.engine != SPEAKER_ENGINE),
            "it must not appear in the speech model pickers"
        );
    }
}
