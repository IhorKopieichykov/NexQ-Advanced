use crate::user_error::UserError;
use std::sync::{Mutex, OnceLock};
use tauri::{command, AppHandle, Emitter};
use tauri_plugin_store::StoreExt;

const STORE_FILE: &str = "config.json";
const DISABLE_ACCELERATED_RENDERING: &str = "disableAcceleratedRendering";
static RENDERING_AT_START: OnceLock<RenderingAtStart> = OnceLock::new();
static RENDERING_SAVE: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Default)]
struct RenderingAtStart {
    disabled: bool,
    overridden: bool,
}

#[derive(Clone, serde::Serialize)]
pub struct RenderingSettings {
    saved: bool,
    applied: bool,
    overridden: bool,
}

fn rendering_disabled(value: Option<&serde_json::Value>) -> bool {
    value.and_then(serde_json::Value::as_bool).unwrap_or(false)
}

#[cfg(target_os = "linux")]
pub fn apply_rendering_at_start(data_dir: &std::path::Path) {
    const FLAG: &str = "WEBKIT_DISABLE_COMPOSITING_MODE";
    const INHERITED: &str = "NEXQ_SET_WEBKIT_DISABLE_COMPOSITING_MODE";

    // Called before NexQ starts threads or creates WebViews. Tauri's restart
    // inherits the environment, so remove only a flag set by the previous NexQ.
    if std::env::var_os(INHERITED).as_deref() == Some(std::ffi::OsStr::new("1")) {
        std::env::remove_var(INHERITED);
        if std::env::var_os(FLAG).as_deref() == Some(std::ffi::OsStr::new("1")) {
            std::env::remove_var(FLAG);
        }
    }

    let overridden = [
        FLAG,
        "WEBKIT_DISABLE_DMABUF_RENDERER",
        "WEBKIT_DMABUF_RENDERER_FORCE_SHM",
        "WEBKIT_FORCE_COMPOSITING_MODE",
        "WEBKIT_FORCE_DMABUF_RENDERER",
    ]
    .iter()
    .any(|key| std::env::var_os(key).is_some());
    let config = std::fs::read(data_dir.join(STORE_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    let saved = config
        .as_ref()
        .and_then(|value| value.get(DISABLE_ACCELERATED_RENDERING));
    let disabled = !overridden && rendering_disabled(saved);
    if disabled {
        std::env::set_var(FLAG, "1");
        std::env::set_var(INHERITED, "1");
    }
    let _ = RENDERING_AT_START.set(RenderingAtStart { disabled, overridden });
}

#[command]
pub fn get_rendering_settings(app: AppHandle) -> Result<RenderingSettings, UserError> {
    let start = RENDERING_AT_START.get().copied().unwrap_or_default();
    let store = app
        .store(STORE_FILE)
        .map_err(|e| UserError::because("settings.storeOpenFailed", e))?;
    Ok(RenderingSettings {
        saved: rendering_disabled(store.get(DISABLE_ACCELERATED_RENDERING).as_ref()),
        applied: start.disabled,
        overridden: start.overridden,
    })
}

#[command]
pub fn set_rendering_disabled(
    disabled: bool,
    app: AppHandle,
) -> Result<RenderingSettings, UserError> {
    let _save = RENDERING_SAVE.lock().map_err(|_| UserError::busy())?;
    let current = get_rendering_settings(app.clone())?;
    if !cfg!(target_os = "linux") || current.overridden || current.saved == disabled {
        return Ok(current);
    }
    let store = app
        .store(STORE_FILE)
        .map_err(|e| UserError::because("settings.storeOpenFailed", e))?;
    let previous = store.get(DISABLE_ACCELERATED_RENDERING);
    store.set(DISABLE_ACCELERATED_RENDERING, disabled);
    if let Err(error) = store.save() {
        if let Some(value) = previous {
            store.set(DISABLE_ACCELERATED_RENDERING, value);
        } else {
            store.delete(DISABLE_ACCELERATED_RENDERING);
        }
        log::warn!("Could not save rendering preference: {error}");
        return Err(UserError::new("settings.renderingSaveFailed"));
    }
    let settings = RenderingSettings {
        saved: disabled,
        ..current
    };
    let _ = app.emit("rendering_settings_changed", &settings);
    Ok(settings)
}

#[command]
pub async fn get_config(key: String, app: AppHandle) -> Result<Option<String>, UserError> {
    let store = app
        .store(STORE_FILE)
        .map_err(|e| UserError::because("settings.storeOpenFailed", e))?;

    let value = store.get(&key);

    match value {
        Some(val) => {
            // Return the JSON value as a string
            let s = serde_json::to_string(&val)
                .map_err(UserError::internal)?;
            Ok(Some(s))
        }
        None => Ok(None),
    }
}

#[command]
pub async fn set_config(key: String, value: String, app: AppHandle) -> Result<(), UserError> {
    let store = app
        .store(STORE_FILE)
        .map_err(|e| UserError::because("settings.storeOpenFailed", e))?;

    // Parse the value as a JSON value so it's stored properly
    let json_value: serde_json::Value = serde_json::from_str(&value).unwrap_or_else(|_| {
        // If it's not valid JSON, store as a plain string
        serde_json::Value::String(value.clone())
    });

    store.set(key, json_value);

    Ok(())
}

/// The settings files that could not be read at start and what was done
/// (see `store_guard`). Returned once: the UI shows it and it is cleared.
#[tauri::command]
pub fn take_store_recovery(state: tauri::State<'_, crate::state::AppState>) -> Vec<crate::store_guard::StoreRecovery> {
    state.store_findings.lock().map(|mut f| std::mem::take(&mut *f)).unwrap_or_default()
}
