//! What a provider tells about its connection. It doesn't know who listens: a
//! meeting passes it on to the windows ([`to_windows`]), the test in Settings
//! shows it itself.

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::user_error::UserError;

/// The payload of `stt_connection_status`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConnectionStatusEvent {
    pub provider: String,
    pub party: String,
    /// "connecting", "connected", "error", "disconnected", "reconnecting", "paused" (muted),
    /// "ready" (a model on this PC is loaded) or "on_processor" (the video card can't run it).
    pub status: String,
    pub message: Option<String>,
    /// The code of `message` in `backend.json` and its values, when the message is one NexQ words itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<serde_json::Map<String, serde_json::Value>>,
}

impl ConnectionStatusEvent {
    pub fn new(provider: &str, party: &str, status: &str, message: Option<String>) -> Self {
        match message {
            Some(message) => Self::with_error(provider, party, status, &UserError::from(message)),
            None => Self {
                provider: provider.to_string(),
                party: party.to_string(),
                status: status.to_string(),
                message: None,
                code: None,
                params: None,
            },
        }
    }

    /// A status whose message is the coded `error` (the window words it in its own language).
    pub fn with_error(provider: &str, party: &str, status: &str, error: &UserError) -> Self {
        let coded = !error.code.is_empty();
        Self {
            provider: provider.to_string(),
            party: party.to_string(),
            status: status.to_string(),
            message: Some(error.message.clone()),
            code: coded.then(|| error.code.clone()),
            params: Some(error.params.clone()).filter(|params| coded && !params.is_empty()),
        }
    }
}

/// Payload of `stt_vocabulary_dropped`: a stream started without the person's
/// vocabulary because the service refused it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VocabularyDroppedEvent {
    pub provider: String,
    pub party: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProviderNotice {
    Status(ConnectionStatusEvent),
    VocabularyDropped(VocabularyDroppedEvent),
}

/// Who listens to the providers.
pub type Listener = Arc<dyn Fn(ProviderNotice) + Send + Sync>;

/// Every window gets the notices as events.
pub fn to_windows(app: &AppHandle) -> Listener {
    let app = app.clone();
    Arc::new(move |notice| {
        let sent = match notice {
            ProviderNotice::Status(event) => app.emit("stt_connection_status", &event),
            ProviderNotice::VocabularyDropped(event) => app.emit("stt_vocabulary_dropped", &event),
        };
        if let Err(e) = sent {
            log::warn!("An STT provider's notice wasn't sent: {e}");
        }
    })
}

/// One provider's way to tell how it is doing. The default one tells nobody.
#[derive(Clone, Default)]
pub struct StatusTeller {
    provider: &'static str,
    party: String,
    listener: Option<Listener>,
}

impl StatusTeller {
    pub fn new(provider: &'static str, party: &str, listener: Listener) -> Self {
        Self { provider, party: party.to_string(), listener: Some(listener) }
    }

    pub fn status(&self, status: &str, message: Option<String>) {
        self.tell(ProviderNotice::Status(ConnectionStatusEvent::new(self.provider, &self.party, status, message)));
    }

    pub fn error(&self, error: &UserError) {
        self.coded("error", error);
    }

    /// A status with a message NexQ words itself.
    pub fn coded(&self, status: &str, message: &UserError) {
        self.tell(ProviderNotice::Status(ConnectionStatusEvent::with_error(self.provider, &self.party, status, message)));
    }

    pub fn vocabulary_dropped(&self) {
        let (provider, party) = (self.provider.to_string(), self.party.clone());
        self.tell(ProviderNotice::VocabularyDropped(VocabularyDroppedEvent { provider, party }));
    }

    fn tell(&self, notice: ProviderNotice) {
        if let Some(listener) = &self.listener {
            listener(notice);
        }
    }
}

/// A teller whose notices are kept.
#[cfg(test)]
pub(crate) fn recorded(provider: &'static str) -> (StatusTeller, Arc<std::sync::Mutex<Vec<ProviderNotice>>>) {
    let kept: Arc<std::sync::Mutex<Vec<ProviderNotice>>> = Arc::default();
    let sink = kept.clone();
    (StatusTeller::new(provider, "You", Arc::new(move |notice| sink.lock().unwrap().push(notice))), kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_carries_the_code_and_values_of_its_message() {
        let error = UserError::new("stt.keyRejected").with("provider", "Deepgram");
        let event = serde_json::to_value(ConnectionStatusEvent::with_error("deepgram", "You", "error", &error)).unwrap();
        assert_eq!(event["code"], "stt.keyRejected");
        assert_eq!(event["params"]["provider"], "Deepgram");
        let plain = serde_json::to_value(ConnectionStatusEvent::new("deepgram", "You", "reconnecting", Some("Retry 1 of 5".into()))).unwrap();
        assert_eq!(plain["message"], "Retry 1 of 5");
        assert!(plain.get("code").is_none() && plain.get("params").is_none());
    }
}
