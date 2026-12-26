//! Settings → Classifier: the local model that decides which sentences need an
//! answer (see `pipeline::questions`). Its connection check and model list are
//! the ones of the LLM settings.

use serde::Serialize;
use tauri::{command, State};

use crate::pipeline::questions::classifier::{DEFAULT_EXAMPLES, DEFAULT_PROMPT};
use crate::pipeline::questions::settings::ClassifierSettings;
use crate::state::AppState;
use crate::user_error::UserError;

/// The texts the classifier uses until the user writes their own.
#[derive(Debug, Serialize)]
pub struct ClassifierDefaults {
    pub prompt: &'static str,
    pub examples: &'static str,
}

#[command]
pub fn set_classifier_config(
    config: ClassifierSettings,
    state: State<'_, AppState>,
) -> Result<(), UserError> {
    *state
        .classifier_settings
        .lock()
        .map_err(|_| UserError::busy())? = config;
    Ok(())
}

#[command]
pub fn get_classifier_defaults() -> ClassifierDefaults {
    ClassifierDefaults {
        prompt: DEFAULT_PROMPT,
        examples: DEFAULT_EXAMPLES,
    }
}
