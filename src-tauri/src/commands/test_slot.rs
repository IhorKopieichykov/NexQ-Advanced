//! The one test of its kind that may run at a time in Settings.

use std::sync::{Arc, Mutex, PoisonError};

use crate::llm::provider::CancelToken;

#[derive(Default)]
pub struct TestSlot(Mutex<Option<Arc<CancelToken>>>);

impl TestSlot {
    /// Stops the test before it.
    pub fn begin(&self) -> Arc<CancelToken> {
        let token = Arc::new(CancelToken::new());
        self.replace(Some(token.clone()));
        token
    }

    pub fn stop(&self) {
        self.replace(None);
    }

    fn replace(&self, next: Option<Arc<CancelToken>>) {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(before) = std::mem::replace(&mut *slot, next) {
            before.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_test_or_stop_ends_the_one_before() {
        let slot = TestSlot::default();
        let first = slot.begin();
        let second = slot.begin();
        assert!(first.is_cancelled() && !second.is_cancelled());
        slot.stop();
        assert!(second.is_cancelled());
    }
}
