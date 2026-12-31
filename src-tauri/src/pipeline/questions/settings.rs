//! What the user chose for the classifier in Settings. The frontend owns it
//! and pushes it at start and on every change; a meeting reads it when it starts,
//! and one that started without a classifier takes the first one picked.

use serde::{Deserialize, Serialize};

use crate::llm::ProviderType;

use super::classifier::{TIMEOUT, WINDOW};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClassifierSettings {
    /// `Ollama` or `LmStudio`, at the provider's usual address.
    pub provider: ProviderType,
    /// Empty until the user picks one: the classifier is not set up.
    pub model: String,
    /// Talk shown before the judged sentence.
    pub window_seconds: u64,
    /// Time one call gets.
    pub timeout_seconds: u64,
    /// The user's own rules; the default without them.
    pub prompt: Option<String>,
    /// The user's own examples; the default without them.
    pub examples: Option<String>,
}

impl Default for ClassifierSettings {
    fn default() -> Self {
        Self {
            provider: ProviderType::LmStudio,
            model: String::new(),
            window_seconds: WINDOW.as_secs(),
            timeout_seconds: TIMEOUT.as_secs(),
            prompt: None,
            examples: None,
        }
    }
}
