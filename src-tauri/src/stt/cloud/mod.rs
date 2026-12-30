//! Speech services on the internet. Each needs the user's own key.

pub mod cartesia;
pub mod deepgram;

use serde::Serialize;

/// Connection status for the frontend status indicator.
#[derive(Debug, Clone, Serialize)]
pub struct ConnectionStatusEvent {
    pub provider: String,
    pub party: String,
    pub status: String, // "connecting", "connected", "error", "disconnected", "reconnecting", "paused" (muted)
    pub message: Option<String>,
    /// The code of `message` in `backend.json` and its values, when the message is one NexQ words itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<serde_json::Map<String, serde_json::Value>>,
}

impl ConnectionStatusEvent {
    pub fn new(provider: &str, party: &str, status: &str, message: Option<String>) -> Self {
        let coded = message.as_deref().map(crate::user_error::UserError::from).filter(|e| !e.code.is_empty());
        Self {
            provider: provider.to_string(),
            party: party.to_string(),
            status: status.to_string(),
            message,
            params: coded.as_ref().map(|e| e.params.clone()).filter(|p| !p.is_empty()),
            code: coded.map(|e| e.code),
        }
    }

    /// A status whose message is the coded `error` (the window words it in its own language).
    pub fn with_error(provider: &str, party: &str, status: &str, error: &crate::user_error::UserError) -> Self {
        Self {
            provider: provider.to_string(),
            party: party.to_string(),
            status: status.to_string(),
            message: Some(error.message.clone()),
            code: Some(error.code.clone()).filter(|code| !code.is_empty()),
            params: Some(error.params.clone()).filter(|params| !params.is_empty()),
        }
    }
}
