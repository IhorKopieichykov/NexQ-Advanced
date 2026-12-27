//! The side Web Speech transcribes. It runs in the frontend, which shows the
//! lines and passes each final on by itself, so here the side has only turns.

use super::events::{SideOutput, SideSubscriber};
use super::turn_rule::FinalResultRule;
use super::Party;
use crate::stt::provider::TranscriptResult;

pub struct WebSpeechSide {
    rule: FinalResultRule,
    output: SideOutput,
}

impl WebSpeechSide {
    pub fn new(party: Party, subscribers: Vec<Box<dyn SideSubscriber>>) -> Self {
        // Its times are epoch already, so the rule needs no origin.
        Self { rule: FinalResultRule::new(0), output: SideOutput::new(party, subscribers) }
    }

    /// A final the frontend recognized at `timestamp_ms` (epoch): a whole turn.
    pub fn push_final(&mut self, text: &str, timestamp_ms: u64) {
        let result = TranscriptResult {
            text: text.to_string(),
            is_final: true,
            confidence: 1.0,
            timestamp_ms,
            speaker: None,
            language: None,
            segment_id: None,
            duration_ms: None,
            speaker_tag: None,
        };
        if let Some(report) = self.rule.report(&result) {
            self.output.report(report);
        }
    }
}
