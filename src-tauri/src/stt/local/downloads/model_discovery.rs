// Model file discovery for local STT engines.
//
// Scans a model directory to find encoder, decoder, joiner, and tokens
// files regardless of naming convention. Handles both canonical names
// (encoder.onnx) and epoch-based names (encoder-epoch-99-avg-1.onnx).

use crate::user_error::UserError;
use std::path::{Path, PathBuf};

/// Discovered model file paths.
#[derive(Debug, Clone)]
pub struct ModelFiles {
    pub encoder: PathBuf,
    pub decoder: PathBuf,
    pub joiner: PathBuf,
    pub tokens: PathBuf,
}

/// Scan a model directory for transducer model files.
///
/// Looks for files matching `*encoder*.onnx`, `*decoder*.onnx`, `*joiner*.onnx`,
/// and `tokens.txt`. Searches the top level first, then one directory deeper
/// (archives often have a nested subdirectory).
pub fn discover_model_files(model_dir: &Path) -> Result<ModelFiles, UserError> {
    if !model_dir.is_dir() {
        return Err(UserError::new("model.dirMissing").with("path", model_dir.display().to_string()));
    }

    let entries: Vec<_> = std::fs::read_dir(model_dir)
        .map_err(|e| UserError::because("model.dirUnreadable", e))?
        .filter_map(|e| e.ok())
        .collect();

    let mut encoder: Option<PathBuf> = None;
    let mut decoder: Option<PathBuf> = None;
    let mut joiner: Option<PathBuf> = None;
    let mut tokens: Option<PathBuf> = None;

    for entry in &entries {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let path = entry.path();

        if name.ends_with(".onnx") {
            if name.contains("encoder") && encoder.is_none() {
                encoder = Some(path);
            } else if name.contains("decoder") && decoder.is_none() {
                decoder = Some(path);
            } else if name.contains("joiner") && joiner.is_none() {
                joiner = Some(path);
            }
        } else if name == "tokens.txt" {
            tokens = Some(path);
        }
    }

    // If not found at top level, try one directory deeper
    if encoder.is_none() || decoder.is_none() || joiner.is_none() || tokens.is_none() {
        for entry in &entries {
            if entry.path().is_dir() {
                if let Ok(sub_entries) = std::fs::read_dir(entry.path()) {
                    for sub in sub_entries.filter_map(|e| e.ok()) {
                        let name = sub.file_name().to_string_lossy().to_lowercase();
                        let path = sub.path();

                        if name.ends_with(".onnx") {
                            if name.contains("encoder") && encoder.is_none() {
                                encoder = Some(path);
                            } else if name.contains("decoder") && decoder.is_none() {
                                decoder = Some(path);
                            } else if name.contains("joiner") && joiner.is_none() {
                                joiner = Some(path);
                            }
                        } else if name == "tokens.txt" && tokens.is_none() {
                            tokens = Some(path);
                        }
                    }
                }
            }
        }
    }

    Ok(ModelFiles {
        encoder: encoder.ok_or_else(|| UserError::new("model.noEncoderFile"))?,
        decoder: decoder.ok_or_else(|| UserError::new("model.noDecoderFile"))?,
        joiner: joiner.ok_or_else(|| UserError::new("model.noJoinerFile"))?,
        tokens: tokens.ok_or_else(|| UserError::new("model.noTokensFile"))?,
    })
}

/// Discovered model files for non-transducer models (SenseVoice, Parakeet CTC, etc.).
/// These have a single `model.onnx` (or `model.int8.onnx`) + `tokens.txt`.
#[derive(Debug, Clone)]
pub struct OfflineModelFiles {
    pub model: PathBuf,
    pub tokens: PathBuf,
}

/// Scan a model directory for non-transducer model files.
///
/// Looks for `model.int8.onnx` (preferred) or `model.onnx`, plus `tokens.txt`.
/// Used by SenseVoice, Parakeet TDT (NeMo CTC), and other non-streaming architectures.
pub fn discover_offline_model_files(model_dir: &Path) -> Result<OfflineModelFiles, UserError> {
    if !model_dir.is_dir() {
        return Err(UserError::new("model.dirMissing").with("path", model_dir.display().to_string()));
    }

    let mut model: Option<PathBuf> = None;
    let mut model_fp32: Option<PathBuf> = None;
    let mut tokens: Option<PathBuf> = None;

    // Search top-level and one directory deeper
    let search_dirs: Vec<PathBuf> = {
        let mut dirs = vec![model_dir.to_path_buf()];
        if let Ok(entries) = std::fs::read_dir(model_dir) {
            for entry in entries.filter_map(|e| e.ok()) {
                if entry.path().is_dir() {
                    dirs.push(entry.path());
                }
            }
        }
        dirs
    };

    for dir in &search_dirs {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.filter_map(|e| e.ok()) {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                let path = entry.path();

                if name == "model.int8.onnx" {
                    model = Some(path);
                } else if name == "model.onnx" && model.is_none() {
                    model_fp32 = Some(path);
                } else if name == "tokens.txt" && tokens.is_none() {
                    tokens = Some(path);
                }
            }
        }
        // Prefer int8 over fp32
        if model.is_none() {
            model = model_fp32.take();
        }
        if model.is_some() && tokens.is_some() {
            break;
        }
    }

    Ok(OfflineModelFiles {
        model: model.ok_or_else(|| UserError::new("model.noModelFile"))?,
        tokens: tokens.ok_or_else(|| UserError::new("model.noTokensFile"))?,
    })
}

/// The files of a transducer whose decoder and joiner are one graph.
#[derive(Debug, Clone)]
pub struct JointModelFiles {
    pub encoder: PathBuf,
    pub decoder_joint: PathBuf,
    pub tokens: PathBuf,
}

/// The names NexQ gives these files when it downloads them (see `model_registry`).
pub const JOINT_ENCODER: &str = "encoder.int8.onnx";
pub const JOINT_DECODER: &str = "decoder_joint.int8.onnx";
pub const JOINT_TOKENS: &str = "tokens.txt";

fn joint_model_files(model_dir: &Path) -> Option<JointModelFiles> {
    let file = |name: &str| Some(model_dir.join(name)).filter(|path| path.is_file());
    Some(JointModelFiles { encoder: file(JOINT_ENCODER)?, decoder_joint: file(JOINT_DECODER)?, tokens: file(JOINT_TOKENS)? })
}

/// Check if a directory contains the expected model files (transducer or non-transducer).
pub fn has_model_files(model_dir: &Path) -> bool {
    discover_model_files(model_dir).is_ok() || discover_offline_model_files(model_dir).is_ok()
}

/// Which model layout a model directory holds: a transducer (encoder +
/// decoder + joiner), one with decoder and joiner in one file, or a
/// single-file CTC encoder (no decoder/joiner).
pub enum DiscoveredModel {
    Transducer(ModelFiles),
    /// The models for the video card.
    Joint(JointModelFiles),
    Ctc(OfflineModelFiles),
}

pub fn discover(model_dir: &Path) -> Result<DiscoveredModel, String> {
    if let Some(files) = joint_model_files(model_dir) {
        return Ok(DiscoveredModel::Joint(files));
    }
    match discover_model_files(model_dir) {
        Ok(files) => Ok(DiscoveredModel::Transducer(files)),
        Err(transducer_err) => {
            discover_offline_model_files(model_dir)
                .map(DiscoveredModel::Ctc)
                .map_err(|ctc_err| format!("Model discovery failed in {}: {transducer_err}; {ctc_err}", model_dir.display()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh directory holding empty files with the given names.
    fn model_dir(name: &str, files: &[&str]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nexq-ort-discover-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for file in files {
            std::fs::write(dir.join(file), b"").unwrap();
        }
        dir
    }

    #[test]
    fn a_transducer_directory_is_discovered_as_a_transducer() {
        let dir = model_dir("transducer", &["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt"]);
        assert!(matches!(discover(&dir), Ok(DiscoveredModel::Transducer(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_decoder_and_joiner_in_one_file_are_discovered() {
        let dir = model_dir("joint", &[JOINT_ENCODER, JOINT_DECODER, JOINT_TOKENS]);
        assert!(matches!(discover(&dir), Ok(DiscoveredModel::Joint(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_single_file_directory_is_discovered_as_ctc() {
        let dir = model_dir("ctc", &["model.int8.onnx", "tokens.txt"]);
        assert!(matches!(discover(&dir), Ok(DiscoveredModel::Ctc(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_directory_reports_both_layouts() {
        let dir = model_dir("empty", &[]);
        let error = discover(&dir).err().expect("an empty directory has no model");
        assert!(error.contains("encoder"), "{error}");
        assert!(error.contains("model.onnx"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
