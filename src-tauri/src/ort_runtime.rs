//! Lazy loading of the bundled ONNX Runtime shared library.
//!
//! `ort` is built with `load-dynamic`: no ONNX Runtime code is linked into the
//! executable. The official Microsoft library (staged by
//! `scripts/fetch-onnxruntime.mjs` and bundled next to the app) is loaded the
//! first time a local ONNX model is used. The previously linked static build
//! contained BMI2/AVX2 code that crashed the app at launch on CPUs without
//! those extensions (issue #6).
//!
//! Platform library names:
//!   - Windows:  `onnxruntime.dll` (bundled next to the executable)
//!   - macOS:    `libonnxruntime.dylib` (bundled in `Contents/Resources`)
//!   - Linux:    `libonnxruntime.so` (bundled in `/usr/lib/NexQ`, or
//!     `$APPDIR/usr/lib/NexQ` in the AppImage)

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[cfg(target_os = "windows")]
const RUNTIME: &str = "onnxruntime.dll";
#[cfg(target_os = "macos")]
const RUNTIME: &str = "libonnxruntime.dylib";
#[cfg(all(unix, not(target_os = "macos")))]
const RUNTIME: &str = "libonnxruntime.so";

/// Absolute candidate paths to a bundled library, in priority order.
fn library_candidates(exe_dir: &Path, file: &str) -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    // Bundled .app layout: Contents/MacOS/<exe> → Contents/Resources/<file>
    #[cfg(target_os = "macos")]
    candidates.push(exe_dir.join("../Resources").join(file));
    // Bundled layout (deb, rpm and AppImage alike): <prefix>/bin/<exe> →
    // <prefix>/lib/NexQ/<file>, Tauri's resource directory.
    #[cfg(all(unix, not(target_os = "macos")))]
    candidates.push(exe_dir.join("../lib/NexQ").join(file));

    // Next to the executable: where Windows has it. Absolute paths on purpose: Windows 11
    // ships an older onnxruntime.dll in System32.
    candidates.push(exe_dir.join(file));
    // Dev convenience: the copy staged into `src-tauri/ort/` by the fetch script.
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ort").join(file));

    candidates
}

/// Where the bundled library `file` is.
pub fn library(file: &str) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("Cannot locate executable: {}", e))?;
    let exe_dir = exe.parent().ok_or("Executable has no parent directory")?;
    let candidates = library_candidates(exe_dir, file);
    candidates.iter().find(|p| p.exists()).cloned().ok_or_else(|| {
        let searched = candidates.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
        format!("{file} not found. Looked in: {searched} — reinstall NexQ to restore it")
    })
}

/// Load the bundled ONNX Runtime library. Must be called before any other `ort`
/// API. Safe to call repeatedly; the outcome of the first call is cached.
pub fn ensure_loaded() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        let library = library(RUNTIME)?;
        ort::init_from(&library)
            .map_err(|e| format!("Failed to load ONNX Runtime from {}: {}", library.display(), e))?
            .commit();
        log::info!("ONNX Runtime loaded from {}", library.display());
        Ok(())
    })
    .clone()
}
