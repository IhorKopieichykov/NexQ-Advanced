pub mod custom_models;
pub mod downloader;
pub mod model_discovery;
pub mod model_registry;
pub mod validate;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use custom_models::{CustomModel, CustomModels};
use crate::user_error::UserError;
use model_registry::{get_engines, get_model, get_models_for_engine, Download, ModelDefinition, ModelInfo, PublishedWer, RemoteFile};
use downloader::{Part, Report};

/// The error for an engine and model the registry does not list.
fn unknown_model(engine: &str, model_id: &str) -> UserError {
    UserError::new("model.unknown").with("model", format!("{engine}:{model_id}"))
}

/// Manages local STT model downloads, verification, and storage.
///
/// Storage layout: `{app_data_dir}/models/{engine}/{filename}`
/// For archive models, `filename` is a directory after extraction.
pub struct ModelManager {
    models_dir: PathBuf,
    active_downloads: HashMap<String, Arc<AtomicBool>>,
    /// Models the user added from their own files.
    custom: CustomModels,
}

impl ModelManager {
    pub fn new(models_dir: PathBuf) -> Self {
        if let Err(e) = std::fs::create_dir_all(&models_dir) {
            log::error!("Failed to create models directory: {}", e);
        }
        let custom = CustomModels::load(&models_dir);
        Self {
            models_dir,
            active_downloads: HashMap::new(),
            custom,
        }
    }

    /// Get the base models directory path.
    pub fn models_dir(&self) -> &std::path::Path {
        &self.models_dir
    }

    /// Get the path where a model file/directory would be stored.
    fn model_file_path(&self, engine: &str, filename: &str) -> PathBuf {
        self.models_dir.join(engine).join(filename)
    }

    /// Check if a model is downloaded and exists on disk.
    pub fn is_model_downloaded(&self, engine: &str, model_id: &str) -> bool {
        if self.custom.get(engine, model_id).is_some() {
            return true;
        }
        if let Some(def) = get_model(engine, model_id) {
            is_there(def, &self.model_file_path(engine, def.filename))
        } else {
            false
        }
    }

    /// Get the path to a downloaded model file/directory, if it exists.
    pub fn get_model_path(&self, engine: &str, model_id: &str) -> Option<PathBuf> {
        if let Some(path) = self.custom.path_of(engine, model_id) {
            return Some(path);
        }
        let def = get_model(engine, model_id)?;
        let path = self.model_file_path(engine, def.filename);
        is_there(def, &path).then_some(path)
    }

    /// Start downloading a model. Spawns an async task that emits progress events.
    /// For archive models, automatically extracts after download.
    pub fn download_model(
        &mut self,
        engine: &str,
        model_id: &str,
        app_handle: AppHandle,
    ) -> Result<(), UserError> {
        let def = get_model(engine, model_id)
            .ok_or_else(|| unknown_model(engine, model_id))?;

        // Ensure engine subdirectory exists
        let engine_dir = self.models_dir.join(engine);
        std::fs::create_dir_all(&engine_dir)
            .map_err(|e| UserError::because("model.folderFailed", e))?;

        let download_key = format!("{}:{}", engine, model_id);
        if self.active_downloads.contains_key(&download_key) {
            // Still downloading (the unfinished file or folder exists) or unpacking (the archive exists)
            if unfinished(def, &engine_dir).exists() {
                return Err(UserError::new("model.downloadRunning"));
            }
            if matches!(def.download, Download::Archive(_)) && archive_path(def, &engine_dir).exists() {
                return Err(UserError::new("model.unpackRunning"));
            }
            // Stale entry — previous download finished, clean up
            self.active_downloads.remove(&download_key);
        }

        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.active_downloads
            .insert(download_key, Arc::clone(&cancel_flag));

        tokio::spawn(async move {
            let progress = |percent: f32, status: &str| downloader::DownloadProgress {
                engine: def.engine.to_string(),
                model_id: def.model_id.to_string(),
                downloaded_bytes: 0,
                total_bytes: 0,
                percent,
                status: status.to_string(),
            };
            const EVENT: &str = "model_download_progress";
            let window = app_handle.clone();
            let report: Report = Arc::new(move |progress| drop(window.emit(EVENT, &progress)));
            match fetch(def, &engine_dir, cancel_flag, report, || {
                let _ = app_handle.emit(EVENT, &progress(100.0, "extracting"));
            })
            .await
            {
                Ok(()) => {
                    let _ = app_handle.emit(EVENT, &progress(100.0, "complete"));
                }
                Err(error) => {
                    log::error!("Model download failed ({}:{}): {error}", def.engine, def.model_id);
                    let progress = progress(0.0, "error");
                    // Cancelling is what the person asked for: the event has no text to show.
                    if error.is("model.downloadCancelled") {
                        let _ = app_handle.emit(EVENT, &progress);
                    } else {
                        let _ = app_handle.emit(EVENT, &downloader::DownloadFailure { progress, error });
                    }
                }
            }
        });

        Ok(())
    }

    /// Cancel an active download.
    pub fn cancel_download(&mut self, engine: &str, model_id: &str) {
        let key = format!("{}:{}", engine, model_id);
        if let Some(flag) = self.active_downloads.remove(&key) {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            log::info!("Cancelled download for {}:{}", engine, model_id);
        }
    }

    /// Delete a downloaded model from disk (handles both files and directories).
    pub fn delete_model(&mut self, engine: &str, model_id: &str) -> Result<(), UserError> {
        // A model the user added: delete the copy and forget it.
        if self.custom.get(engine, model_id).is_some() {
            return self.custom.remove(engine, model_id);
        }
        let def = get_model(engine, model_id)
            .ok_or_else(|| unknown_model(engine, model_id))?;

        let path = self.model_file_path(engine, def.filename);
        if path.is_dir() {
            std::fs::remove_dir_all(&path)
                .map_err(|e| UserError::because("model.deleteFolderFailed", e))?;
        } else if path.is_file() {
            std::fs::remove_file(&path)
                .map_err(|e| UserError::because("model.deleteFileFailed", e))?;
        }
        log::info!(
            "Deleted model: {}:{} from {}",
            engine,
            model_id,
            path.display()
        );
        Ok(())
    }

    /// List all engines with their models and download status. The models the user added
    /// follow the built-in ones of the engine they run under.
    pub fn list_engines_with_status(&self) -> Vec<EngineWithStatus> {
        get_engines()
            .into_iter()
            .map(|eng| {
                let mut models: Vec<ModelWithStatus> = get_models_for_engine(eng.engine)
                    .iter()
                    .map(|m| ModelWithStatus {
                        definition: ModelDefinitionView::from_registry(m),
                        is_downloaded: self.is_model_downloaded(m.engine, m.model_id),
                    })
                    .collect();
                models.extend(
                    self.custom
                        .all()
                        .iter()
                        .filter(|m| m.engine == eng.engine)
                        .map(|m| ModelWithStatus { definition: ModelDefinitionView::from_custom(m), is_downloaded: true }),
                );
                EngineWithStatus {
                    engine: eng.engine.to_string(),
                    name: eng.name.to_string(),
                    description: eng.description.to_string(),
                    models,
                }
            })
            .collect()
    }

    /// Records a model that passed its check and was copied in.
    pub fn add_custom(&mut self, model: CustomModel) -> Result<(), UserError> {
        self.custom.add(model)
    }
}

/// Whether the model is at `path`, where it belongs.
fn is_there(def: &ModelDefinition, path: &Path) -> bool {
    match def.download {
        Download::File(_) => path.exists(),
        Download::Archive(_) | Download::Folder(_) => path.is_dir(),
    }
}

fn archive_path(def: &ModelDefinition, engine_dir: &Path) -> PathBuf {
    engine_dir.join(format!("{}.tar.bz2", def.filename))
}

/// What exists while a download of the model runs.
fn unfinished(def: &ModelDefinition, engine_dir: &Path) -> PathBuf {
    match def.download {
        Download::Archive(_) => archive_path(def, engine_dir).with_extension("download"),
        Download::File(_) => engine_dir.join(def.filename).with_extension("download"),
        Download::Folder(_) => engine_dir.join(format!("{}.download", def.filename)),
    }
}

/// Downloads the model and puts it where it belongs. `unpacking` is called when an archive arrived.
async fn fetch(
    def: &ModelDefinition, engine_dir: &Path, cancel: Arc<AtomicBool>, report: Report, unpacking: impl FnOnce(),
) -> Result<(), UserError> {
    let get = |file: &RemoteFile, to: PathBuf, part: Part| {
        let (url, sha256, cancel, report) = (file.url, file.sha256, Arc::clone(&cancel), Arc::clone(&report));
        async move { downloader::download_file(url, &to, sha256, def.engine, def.model_id, part, cancel, report).await }
    };
    match &def.download {
        Download::File(file) => get(file, engine_dir.join(def.filename), Part::default()).await,
        Download::Archive(file) => {
            let archive = archive_path(def, engine_dir);
            get(file, archive.clone(), Part::default()).await?;
            unpacking();
            unpack(archive, engine_dir.join(def.filename)).await
        }
        Download::Folder(files) => {
            // The folder gets its name when every file is there.
            let folder = unfinished(def, engine_dir);
            let result = async {
                let _ = tokio::fs::remove_dir_all(&folder).await;
                tokio::fs::create_dir_all(&folder).await.map_err(|e| UserError::because("model.folderFailed", e))?;
                let mut part = Part { before: 0, of: Some(def.size_bytes) };
                for file in *files {
                    let to = folder.join(file.name);
                    get(file, to.clone(), part).await?;
                    part.before += tokio::fs::metadata(&to).await.map_or(0, |file| file.len());
                }
                tokio::fs::rename(&folder, engine_dir.join(def.filename)).await.map_err(|e| UserError::because("model.downloadFinishFailed", e))
            }
            .await;
            if result.is_err() {
                let _ = tokio::fs::remove_dir_all(&folder).await;
            }
            result
        }
    }
}

/// Unpacks the archive, which makes `model_dir`, and deletes it.
async fn unpack(archive: PathBuf, model_dir: PathBuf) -> Result<(), UserError> {
    // An older version left the raw archive under the folder's name.
    if model_dir.is_file() {
        log::info!("Removing stale raw archive file at: {}", model_dir.display());
        let _ = tokio::fs::remove_file(&model_dir).await;
    }
    let (from, to) = (archive.clone(), model_dir.parent().map(Path::to_path_buf).unwrap_or_default());
    let dir = tokio::task::spawn_blocking(move || downloader::extract_tar_bz2(&from, &to))
        .await
        .map_err(|e| UserError::because("model.unpackStopped", e))??;
    let _ = tokio::fs::remove_file(&archive).await;
    log::info!("Model extracted to: {}", dir.display());
    Ok(())
}

/// A model as the settings page gets it: the built-in registry entries and the models the user
/// added share this shape.
#[derive(Debug, Clone, Serialize)]
pub struct ModelDefinitionView {
    pub engine: String,
    pub model_id: String,
    pub display_name: String,
    pub size_bytes: u64,
    pub accuracy_rating: u8,
    pub speed_rating: u8,
    pub info: Option<ModelInfoView>,
    /// Added by the user from their own file (can be removed, has no published numbers).
    pub custom: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelInfoView {
    pub license: String,
    pub license_url: String,
    pub ram_mb: u32,
    /// It runs on the video card: `ram_mb` is video memory, once for both sides.
    pub video_card: bool,
    pub ram_source: String,
    pub languages: Vec<String>,
    /// False for a model the user added: its languages are not known.
    pub languages_known: bool,
    pub benchmarks: Vec<PublishedWer>,
}

impl ModelInfoView {
    fn from_registry(info: &ModelInfo) -> Self {
        Self {
            license: info.license.to_string(),
            license_url: info.license_url.to_string(),
            ram_mb: info.ram_mb,
            video_card: info.video_card,
            ram_source: info.ram_source.to_string(),
            languages: info.languages.iter().map(|l| l.to_string()).collect(),
            languages_known: true,
            benchmarks: info.benchmarks.to_vec(),
        }
    }
}

impl ModelDefinitionView {
    fn from_registry(def: &ModelDefinition) -> Self {
        Self {
            engine: def.engine.to_string(),
            model_id: def.model_id.to_string(),
            display_name: def.display_name.to_string(),
            size_bytes: def.size_bytes,
            accuracy_rating: def.accuracy_rating,
            speed_rating: def.speed_rating,
            info: def.info.as_ref().map(ModelInfoView::from_registry),
            custom: false,
        }
    }

    fn from_custom(model: &CustomModel) -> Self {
        let mb = (model.size_bytes / (1024 * 1024)) as f64;
        Self {
            engine: model.engine.clone(),
            model_id: model.id.clone(),
            display_name: model.name.clone(),
            size_bytes: model.size_bytes,
            accuracy_rating: 0,
            speed_rating: 0,
            info: Some(ModelInfoView {
                license: "Unknown".to_string(),
                license_url: String::new(),
                ram_mb: (mb * 1.3).ceil() as u32,
                video_card: false,
                ram_source: "Estimated from the model files (about 1.3 times their size), not measured".to_string(),
                languages: model.languages.clone(),
                languages_known: false,
                benchmarks: Vec::new(),
            }),
            custom: true,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelWithStatus {
    pub definition: ModelDefinitionView,
    pub is_downloaded: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct EngineWithStatus {
    pub engine: String,
    pub name: String,
    pub description: String,
    pub models: Vec<ModelWithStatus>,
}

#[cfg(test)]
mod tests {
    use super::custom_models::test_support::*;
    use super::custom_models::{copy_into, detect_layout, display_name, entry_for, make_id};
    use super::*;

    fn add(manager: &mut ModelManager, source: &std::path::Path) -> CustomModel {
        let layout = detect_layout(source).unwrap();
        let id = make_id(layout, &display_name(source), "test");
        let copied = copy_into(manager.models_dir(), &id, layout, source).unwrap();
        let entry = entry_for(id, &display_name(source), layout, copied);
        manager.add_custom(entry.clone()).unwrap();
        entry
    }

    #[test]
    fn imported_models_are_listed_run_and_removed_like_downloaded_ones() {
        let root = temp_dir("manager");
        let mut manager = ModelManager::new(root.join("models"));
        let source = root.join("my-ctc");
        single_dir(&source, &["audio_signal", "length"]);
        let ctc = add(&mut manager, &source);
        let engine = ctc.engine.as_str();

        assert!(manager.is_model_downloaded(engine, &ctc.id));
        assert!(!manager.is_model_downloaded("diarization", &ctc.id), "an id belongs to one engine");
        assert!(manager.get_model_path(engine, &ctc.id).unwrap().is_dir());

        // The list the page gets: built-in models first, then the added ones with their details.
        let engines = manager.list_engines_with_status();
        let parakeet = engines.iter().find(|e| e.engine == engine).unwrap();
        let (added, builtin) = (parakeet.models.last().unwrap(), parakeet.models.first().unwrap());
        assert_eq!(added.definition.model_id, ctc.id);
        assert!(added.is_downloaded && added.definition.custom);
        let info = added.definition.info.as_ref().unwrap();
        assert!(!info.languages_known && info.languages.is_empty());
        assert_eq!(info.license, "Unknown");
        assert!(info.benchmarks.is_empty(), "nothing is published for a model we have never seen");
        let json = serde_json::to_value(added).unwrap();
        assert_eq!(json["definition"]["custom"], true);
        assert_eq!(json["definition"]["info"]["languages_known"], false);
        assert_eq!(json["definition"]["model_id"], serde_json::Value::String(ctc.id.clone()));
        // Built-in models are not custom and know their languages.
        assert!(!builtin.definition.custom && builtin.definition.info.as_ref().unwrap().languages_known);

        // It is still there after a restart.
        let mut manager = ModelManager::new(root.join("models"));
        assert!(manager.is_model_downloaded(engine, &ctc.id));
        manager.delete_model(engine, &ctc.id).unwrap();
        assert!(manager.get_model_path(engine, &ctc.id).is_none());
        assert!(source.is_dir(), "the original is untouched");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A server that has `files` (path and content), and where it is.
    fn serve(files: Vec<(&'static str, &'static [u8])>) -> String {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok);
                let path = lines.next().unwrap_or_default().split(' ').nth(1).unwrap_or_default().to_string();
                lines.find(|line| line.is_empty());
                let (status, body) = files.iter().find(|(name, _)| *name == path).map_or(("404 Not Found", &b""[..]), |(_, body)| ("200 OK", *body));
                let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(body);
            }
        });
        address
    }

    /// The SHA-256 of "abc", and of nothing in particular.
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    const OTHER: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    async fn fetch_folder(name: &str, second_sha256: &'static str) -> (Result<(), UserError>, PathBuf, Vec<(u64, u64, String)>) {
        let address = serve(vec![("/one", b"abc"), ("/two", b"abc")]);
        let url = |path: &str| -> &'static str { Box::leak(format!("{address}/{path}").into_boxed_str()) };
        let files = [
            RemoteFile { name: "encoder.int8.onnx", url: url("one"), sha256: ABC },
            RemoteFile { name: "tokens.txt", url: url("two"), sha256: second_sha256 },
        ];
        let def = ModelDefinition {
            engine: "parakeet_tdt", model_id: "m", display_name: "m", size_bytes: 6,
            download: Download::Folder(Box::leak(Box::new(files))),
            accuracy_rating: 1, speed_rating: 1, filename: "the-model", info: None,
        };
        let dir = temp_dir(name);
        std::fs::create_dir_all(&dir).unwrap();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let report: Report = {
            let seen = Arc::clone(&seen);
            Arc::new(move |p| seen.lock().unwrap().push((p.downloaded_bytes, p.total_bytes, p.status)))
        };
        let result = fetch(&def, &dir, Arc::default(), report, || panic!("nothing to unpack")).await;
        let seen = seen.lock().unwrap().clone();
        (result, dir, seen)
    }

    #[tokio::test]
    async fn the_files_of_a_folder_are_one_download() {
        let (result, dir, seen) = fetch_folder("folder", ABC).await;
        result.unwrap();
        for file in ["encoder.int8.onnx", "tokens.txt"] {
            assert_eq!(std::fs::read(dir.join("the-model").join(file)).unwrap(), b"abc");
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing unfinished is left");
        assert!(seen.iter().all(|(_, total, _)| *total == 6) && seen.windows(2).all(|two| two[0].0 <= two[1].0), "{seen:?}");
        assert_eq!(seen.last().unwrap().0, 6);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_folder_with_a_damaged_file_leaves_nothing_behind() {
        let (result, dir, _) = fetch_folder("folder-damaged", OTHER).await;
        assert!(result.unwrap_err().is("model.downloadDamaged"));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_models_folder_from_before_custom_models_lists_only_the_built_in_ones() {
        let root = temp_dir("legacy");
        let engines = ModelManager::new(root.join("models")).list_engines_with_status();
        assert!(engines.iter().flat_map(|e| &e.models).all(|m| !m.definition.custom));
        assert_eq!(engines.iter().find(|e| e.engine == "parakeet_tdt").unwrap().models.len(), 6);
        let _ = std::fs::remove_dir_all(&root);
    }
}
