//! The side Web Speech transcribes. It listens in the frontend, which passes
//! each line on, interim ones too; every final is a whole turn.

use super::events::{Line, SideOutput, SideSubscriber};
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

    /// A line the frontend recognized; its time is epoch.
    pub fn push(&mut self, line: Line) {
        if line.is_final {
            let result = TranscriptResult {
                text: line.text.clone(),
                is_final: true,
                confidence: line.confidence,
                timestamp_ms: line.timestamp_ms,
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
        self.output.line(line);
    }
}
