//! The parts of the app that read what a side hears.

use std::sync::{Arc, Mutex, Weak};

use tauri::{AppHandle, Emitter};

use crate::diarize::live::LiveDiarizer;
use crate::intelligence::IntelligenceEngine;
use crate::pipeline::meeting::MeetingPipeline;

use super::events::{Line, SideEvent, SideSubscriber};
use super::Party;

/// Shows the lines in the windows.
pub struct Screen(pub AppHandle);

impl SideSubscriber for Screen {
    fn receive(&mut self, party: Party, event: &SideEvent<'_>) {
        let SideEvent::Line(line) = event else { return };
        let event_name = if line.is_final { "transcript_final" } else { "transcript_update" };
        let payload = serde_json::json!({ "segment": segment_json(line, party.speaker()) });
        let _ = self.0.emit(event_name, &payload);
    }
}

/// The `segment` of a `transcript_update` / `transcript_final` payload. A
/// diarized line also carries `speaker_tag` ("S1") and, for in-person mode,
/// the matching `speaker_id` ("speaker_0").
fn segment_json(line: &Line, speaker: &str) -> serde_json::Value {
    let mut seg = serde_json::json!({
        "id": line.id,
        "text": line.text,
        "speaker": speaker,
        "timestamp_ms": line.timestamp_ms,
        "is_final": line.is_final,
        "confidence": line.confidence
    });
    if let Some(ref tag) = line.speaker_tag {
        seg["speaker_tag"] = serde_json::json!(tag);
        if let Some(speaker_id) = crate::stt::provider::diarized_speaker_id(tag) {
            seg["speaker_id"] = serde_json::json!(speaker_id);
        }
    }
    seg
}

/// Hands a side's turns to the pipeline of the meeting it was captured for.
pub struct Pipeline(pub Weak<MeetingPipeline>);

impl SideSubscriber for Pipeline {
    fn receive(&mut self, _: Party, event: &SideEvent<'_>) {
        let SideEvent::Turn(turn) = event else { return };
        if let Some(pipeline) = self.0.upgrade() {
            pipeline.apply(turn, chrono::Utc::now().timestamp_millis() as u64);
        }
    }
}

/// Question detection and the answer context. For the remote side only.
pub struct Questions(pub Arc<Mutex<IntelligenceEngine>>);

impl SideSubscriber for Questions {
    fn receive(&mut self, party: Party, event: &SideEvent<'_>) {
        match event {
            // On Auto-detect the engine says what it heard; question detection reads with that language.
            SideEvent::Heard(result) if !result.is_interim_clear() => {
                if let (Some(language), Ok(mut engine)) = (result.language.as_deref(), self.0.lock()) {
                    engine.note_reported_language(party.label(), language);
                }
            }
            SideEvent::Line(line) if !line.is_interim_clear() => {
                if let Ok(mut engine) = self.0.lock() {
                    // A new line from Them replaces the old detected question.
                    engine.note_them_line(&line.id, &line.text, line.is_final);
                    if line.is_final {
                        engine.push_transcript(line.text.clone(), party.label().to_string(), line.timestamp_ms, true);
                    }
                }
            }
            _ => {}
        }
    }
}

/// The live features (notes and the like). For the remote side only.
pub struct LiveFeatures;

impl SideSubscriber for LiveFeatures {
    fn receive(&mut self, party: Party, event: &SideEvent<'_>) {
        let SideEvent::Line(line) = event else { return };
        if !line.is_final {
            return;
        }
        if let Some(runtime) = crate::live_runtime::global() {
            runtime.feed_current(party.label(), &line.text, line.timestamp_ms);
        }
    }
}

/// Lets speaker memory learn the provider's speaker tag of each final.
pub struct TagLearner(pub Arc<LiveDiarizer>);

impl SideSubscriber for TagLearner {
    fn receive(&mut self, _: Party, event: &SideEvent<'_>) {
        let SideEvent::Heard(result) = event else { return };
        if let (true, Some(tag)) = (result.is_final, result.speaker_tag.as_deref()) {
            let (start, end) = crate::diarize::live::line_window(result);
            self.0.note_line(tag, start, end);
        }
    }
}

/// Counts a side's STT results for the log (no text): the first one, and a
/// summary when the meeting's stream ends. "Audio flowing, no transcript"
/// shows up as a missing "first transcript" line.
pub struct Tally {
    party: Party,
    provider: String,
    results: u64,
    finals: u64,
}

impl Tally {
    pub fn new(party: Party, provider: &str) -> Self {
        Self { party, provider: provider.to_string(), results: 0, finals: 0 }
    }
}

impl SideSubscriber for Tally {
    fn receive(&mut self, _: Party, event: &SideEvent<'_>) {
        let SideEvent::Heard(result) = event else { return };
        if result.is_interim_clear() {
            return;
        }
        self.results += 1;
        if result.is_final {
            self.finals += 1;
        }
        if self.results == 1 {
            log::info!("First '{}' transcript result from {}", self.party.label(), self.provider);
        }
    }
}

impl Drop for Tally {
    fn drop(&mut self) {
        let party = self.party.label();
        if self.results == 0 {
            log::warn!("'{party}' STT ({}) ended without producing any transcript", self.provider);
        } else {
            log::info!("'{party}' STT ({}) ended: {} results, {} final", self.provider, self.results, self.finals);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_withdrawn_hypothesis_is_an_empty_interim_on_screen() {
        let line = Line {
            id: "them_a_1".into(),
            text: String::new(),
            speaker_tag: Some("S2".into()),
            timestamp_ms: 7,
            is_final: false,
            confidence: 0.0,
        };
        let seg = segment_json(&line, "Them");
        assert_eq!((seg["text"].as_str(), seg["speaker_id"].as_str()), (Some(""), Some("speaker_1")));
        assert!(line.is_interim_clear());
    }
}
