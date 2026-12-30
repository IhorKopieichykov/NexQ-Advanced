//! What the thread that runs a model tells about it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// What the inference thread reports about its model: whether the sessions are in memory,
/// when they finished loading, and the first error. The model lives only inside the thread
/// (it loads when a meeting starts and is dropped when the thread ends), so `is_resident`
/// is true exactly while the model is in memory.
#[derive(Default)]
pub struct ModelProbe {
    resident: AtomicBool,
    loaded_at: std::sync::Mutex<Option<std::time::Instant>>,
    error: std::sync::Mutex<Option<String>>,
}

impl ModelProbe {
    /// The model's sessions are in memory right now.
    pub fn is_resident(&self) -> bool {
        self.resident.load(Ordering::SeqCst)
    }

    /// When the sessions finished loading (the last run), if they did.
    pub fn loaded_at(&self) -> Option<std::time::Instant> {
        self.loaded_at.lock().ok().and_then(|t| *t)
    }

    /// The first error the thread logged, if any.
    pub fn error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|e| e.clone())
    }

    pub fn reset(&self) {
        self.resident.store(false, Ordering::SeqCst);
        if let Ok(mut at) = self.loaded_at.lock() {
            *at = None;
        }
        if let Ok(mut error) = self.error.lock() {
            *error = None;
        }
    }

    pub fn fail(&self, message: &str) {
        if let Ok(mut error) = self.error.lock() {
            error.get_or_insert_with(|| message.to_string());
        }
    }

    /// The sessions are loaded; the guard marks them gone when it drops (the thread ends).
    pub fn mark_loaded(self: &Arc<Self>) -> ResidentGuard {
        if let Ok(mut at) = self.loaded_at.lock() {
            *at = Some(std::time::Instant::now());
        }
        self.resident.store(true, Ordering::SeqCst);
        ResidentGuard(Arc::clone(self))
    }
}

pub struct ResidentGuard(Arc<ModelProbe>);

impl Drop for ResidentGuard {
    fn drop(&mut self) {
        self.0.resident.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_probe_says_resident_only_while_the_model_is_loaded() {
        let probe = Arc::new(ModelProbe::default());
        assert!(!probe.is_resident() && probe.loaded_at().is_none());
        let guard = probe.mark_loaded();
        assert!(probe.is_resident() && probe.loaded_at().is_some());
        drop(guard);
        assert!(!probe.is_resident(), "dropping the thread's guard frees the model's mark");
        probe.fail("first");
        probe.fail("second");
        assert_eq!(probe.error().as_deref(), Some("first"));
        probe.reset();
        assert!(probe.error().is_none() && probe.loaded_at().is_none());
    }
}
