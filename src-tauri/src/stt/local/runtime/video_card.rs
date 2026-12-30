//! Running a model on the video card, through Microsoft's WebGPU plugin for ONNX Runtime
//! (staged by `scripts/fetch-onnxruntime.mjs`). It works through Vulkan, Direct3D 12 or
//! Metal, so the maker of the card doesn't matter.

use std::sync::OnceLock;

use ort::environment::Environment;
use ort::session::builder::SessionBuilder;

#[cfg(target_os = "windows")]
const PLUGIN: &str = "onnxruntime_providers_webgpu.dll";
#[cfg(target_os = "macos")]
const PLUGIN: &str = "libonnxruntime_providers_webgpu.dylib";
#[cfg(all(unix, not(target_os = "macos")))]
const PLUGIN: &str = "libonnxruntime_providers_webgpu.so";

/// What the plugin calls itself.
const PROVIDER: &str = "WebGpuExecutionProvider";

/// Loads the plugin, once.
fn ensure_plugin() -> Result<(), String> {
    static PLUGIN_LOADED: OnceLock<Result<(), String>> = OnceLock::new();
    PLUGIN_LOADED
        .get_or_init(|| {
            #[cfg(target_os = "macos")]
            macos_runs_the_plugin(&std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").unwrap_or_default())?;
            crate::ort_runtime::ensure_loaded()?;
            let path = crate::ort_runtime::library(PLUGIN)?;
            let environment = Environment::current().map_err(|e| e.to_string())?;
            environment.register_ep_library("webgpu", &path).map_err(|e| format!("The video card plugin could not be loaded: {e}"))?;
            log::info!("Video card plugin loaded from {}", path.display());
            Ok(())
        })
        .clone()
}

/// The plugin is built for macOS 14 and later, NexQ for 12.3.
#[cfg(any(target_os = "macos", test))]
fn macos_runs_the_plugin(system_version_plist: &str) -> Result<(), String> {
    let version = system_version_plist
        .split_once("<key>ProductVersion</key>")
        .and_then(|(_, rest)| rest.split_once("<string>"))
        .and_then(|(_, rest)| rest.split_once("</string>"))
        .map_or("", |(version, _)| version);
    match version.split('.').next().and_then(|major| major.parse::<u32>().ok()) {
        Some(major) if major >= 14 => Ok(()),
        _ => Err(format!("Models run on the video card from macOS 14 on, this is {version:?}")),
    }
}

/// Makes the session run on the video card.
pub fn add_to(builder: SessionBuilder) -> Result<SessionBuilder, String> {
    ensure_plugin()?;
    let environment = Environment::current().map_err(|e| e.to_string())?;
    let card = environment.devices().find(|device| device.ep().is_ok_and(|provider| provider == PROVIDER));
    let card = card.ok_or("This computer has no video card that can run models")?;
    builder.with_devices([card], None).map_err(|e| format!("Video card session: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plugin_needs_macos_14() {
        let plist = |version: &str| format!("<dict><key>ProductName</key><string>macOS</string><key>ProductVersion</key>\n<string>{version}</string></dict>");
        assert!(macos_runs_the_plugin(&plist("14.0")).is_ok() && macos_runs_the_plugin(&plist("27.2")).is_ok());
        assert!(macos_runs_the_plugin(&plist("13.6.1")).is_err() && macos_runs_the_plugin("").is_err());
    }
}
