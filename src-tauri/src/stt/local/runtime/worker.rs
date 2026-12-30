//! The thread that runs a model: what it gets and how it reports.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use tauri::AppHandle;
use tokio::sync::mpsc;

use crate::stt::provider::{SttEvent, TranscriptResult};
use crate::stt::time::epoch_ms;

use super::probe::ModelProbe;

/// Messages from feed_audio to the inference thread.
pub enum AudioMessage {
    /// `arrived_ms` (epoch ms) is from before the queue: a decode may keep the audio waiting there.
    Samples { pcm: Vec<i16>, arrived_ms: u64 },
    /// Answered with [`synced`] once everything queued before it is decoded and its lines are
    /// sent. Only clips send it, never a meeting.
    Sync,
    Stop,
}

impl AudioMessage {
    /// Audio that arrives now.
    pub fn samples(pcm: Vec<i16>) -> Self {
        Self::Samples { pcm, arrived_ms: epoch_ms() }
    }
}

/// Marks the answer to [`AudioMessage::Sync`] on the result channel.
pub const SYNCED: &str = "synced";

pub fn synced() -> TranscriptResult {
    TranscriptResult { segment_id: Some(SYNCED.to_string()), ..TranscriptResult::clear_interim() }
}

/// What a model's thread works with.
pub struct Worker {
    pub language: String,
    /// The language setting as given ("pt-BR"), for models that take a locale prompt.
    pub prompt_language: String,
    /// Set to stop: audio still queued is dropped.
    pub stop: Arc<AtomicBool>,
    pub audio: std::sync::mpsc::Receiver<AudioMessage>,
    pub results: mpsc::Sender<SttEvent>,
    /// The number of the first segment.
    pub segment: u64,
    pub app: Option<AppHandle>,
    pub threads: usize,
    pub probe: Arc<ModelProbe>,
}

impl Worker {
    /// To the log and the window's dev log. An error is also what the probe tells.
    pub fn log(&self, level: &str, message: &str) {
        if level == "error" {
            self.probe.fail(message);
        }
        if let Some(app) = &self.app {
            crate::stt::emit_stt_debug(app, level, "ort_streaming", message);
            return;
        }
        match level {
            "error" => log::error!("[ort_streaming] {message}"),
            "warn" => log::warn!("[ort_streaming] {message}"),
            _ => log::info!("[ort_streaming] {message}"),
        }
    }
}
