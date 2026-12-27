//! The parts of the app that read what a side hears.

use std::sync::{Arc, Mutex, Weak};

use crate::diarize::live::LiveDiarizer;
use crate::intelligence::IntelligenceEngine;
use crate::pipeline::meeting::MeetingPipeline;
use crate::transcript::live::MeetingTranscript;
use crate::transcript::Heard;

use super::events::{Line, SideEvent, SideSubscriber};
use super::Party;

/// Writes the lines into the transcript of the meeting the side was captured for.
pub struct Transcribe(pub Weak<MeetingTranscript>);

impl SideSubscriber for Transcribe {
    fn receive(&mut self, party: Party, event: &SideEvent<'_>) {
        let Some(transcript) = self.0.upgrade() else { return };
        match event {
            SideEvent::Line(line) => {
                let heard = heard(line, party);
                let now_ms = chrono::Utc::now().timestamp_millis() as u64;
                transcript.change(|transcript| transcript.hear(heard, now_ms));
            }
            SideEvent::SpeakersRenumbered => transcript.change(|transcript| transcript.restart_numbering()),
            _ => {}
        }
    }
}

fn heard(line: &Line, party: Party) -> Heard {
    Heard {
        id: line.id.clone(),
        text: line.text.clone(),
        party,
        speaker_id: line.speaker_tag.as_deref().and_then(crate::stt::provider::diarized_speaker_id),
        speaker_tag: line.speaker_tag.clone(),
        timestamp_ms: line.timestamp_ms,
        is_final: line.is_final,
        confidence: line.confidence,
    }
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

    use crate::pipeline::side::events::SideOutput;
    use crate::pipeline::side::web_speech::WebSpeechSide;
    use crate::transcript::live::MeetingTranscript;
    use crate::transcript::Place;

    fn line(id: &str, text: &str, tag: Option<&str>, is_final: bool) -> Line {
        Line { id: id.into(), text: text.into(), speaker_tag: tag.map(Into::into), timestamp_ms: 7, is_final, confidence: 0.5 }
    }

    /// (id, text, speaker id, final) of every line.
    fn written(transcript: &MeetingTranscript) -> Vec<(String, String, String, bool)> {
        let lines = transcript.everything().lines.into_iter();
        lines.map(|line| (line.id, line.text, line.speaker_id, line.is_final)).collect()
    }

    #[test]
    fn both_sides_and_web_speech_write_into_one_transcript_under_their_own_ids() {
        let transcript = Arc::new(MeetingTranscript::new("m", Place::Online, Box::new(|_| {})));
        let reader = || vec![Box::new(Transcribe(Arc::downgrade(&transcript))) as Box<dyn SideSubscriber>];
        let mut them = SideOutput::new(Party::Them, reader());
        them.line(line("them_a_1", "Hel", Some("S2"), false));
        them.line(line("them_a_2", "guess", None, false));
        them.line(line("them_a_1", "Hello", Some("S2"), true));
        them.line(line("them_a_2", "", None, false));
        let mut you = WebSpeechSide::new(Party::You, reader());
        you.push(line("web_x_1", "Hi", None, false));
        you.push(line("web_x_1", "Hi there", None, true));
        let expected = [("them_a_1", "Hello", "them", true), ("web_x_1", "Hi there", "you", true)];
        assert_eq!(written(&transcript), expected.map(|(id, text, who, last)| (id.into(), text.into(), who.into(), last)));
    }

    #[test]
    fn a_new_count_of_the_speakers_ends_the_joins() {
        let transcript = Arc::new(MeetingTranscript::new("m", Place::Room { voices: true }, Box::new(|_| {})));
        let mut them = SideOutput::new(Party::Them, vec![Box::new(Transcribe(Arc::downgrade(&transcript)))]);
        them.line(line("a", "one", Some("S1"), true));
        them.line(line("b", "two", Some("S2"), true));
        transcript.change(|t| t.join("speaker_1", "speaker_0"));
        them.speakers_renumbered();
        them.line(line("c", "three", Some("S2"), true));
        let who: Vec<_> = written(&transcript).into_iter().map(|line| line.2).collect();
        assert_eq!(who, ["speaker_0", "speaker_0", "speaker_1"]);
    }
}
