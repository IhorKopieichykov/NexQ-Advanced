//! Turns for a provider that doesn't report them itself: a turn is what the
//! provider recognizes up to its next final result. That is the end of a piece
//! of speech, not necessarily of a thought.

use std::collections::VecDeque;

use crate::stt::provider::{ProviderTurn, TranscriptResult};
use crate::stt::segment_accumulator::EPOCH_MS_FLOOR;

/// How many finished segments are remembered to skip their late refinements.
const FINISHED_KEPT: usize = 16;

/// The "a final result ends the turn" rule, for one provider's stream.
pub struct FinalResultRule {
    /// When the meeting's capture started (epoch ms): times since a stream
    /// started are counted from it.
    origin_epoch_ms: u64,
    finished: VecDeque<String>,
}

impl FinalResultRule {
    pub fn new(origin_epoch_ms: u64) -> Self {
        Self { origin_epoch_ms, finished: VecDeque::new() }
    }

    /// What `result` (on the meeting's time base) means for the turn, if anything.
    pub fn report(&mut self, result: &TranscriptResult) -> Option<ProviderTurn> {
        // A withdrawn hypothesis: no final will close the turn.
        if result.is_interim_clear() {
            return Some(ProviderTurn::Cut);
        }
        let text = result.text.trim();
        if text.is_empty() || is_placeholder(text) {
            return None;
        }
        if let Some(id) = &result.segment_id {
            if self.finished.contains(id) {
                return None;
            }
            if result.is_final {
                if self.finished.len() == FINISHED_KEPT {
                    self.finished.pop_front();
                }
                self.finished.push_back(id.clone());
            }
        }
        let start_ms = self.epoch(result.timestamp_ms);
        let text = text.to_string();
        Some(if result.is_final {
            let end_ms = result.duration_ms.map(|duration| start_ms + duration);
            ProviderTurn::Ended { text, start_ms, end_ms }
        } else {
            ProviderTurn::Updated { text, start_ms, confirmed: None }
        })
    }

    fn epoch(&self, timestamp_ms: u64) -> u64 {
        if timestamp_ms >= EPOCH_MS_FLOOR {
            timestamp_ms
        } else {
            self.origin_epoch_ms + timestamp_ms
        }
    }
}

/// Text a provider shows while it has no words: not speech.
fn is_placeholder(text: &str) -> bool {
    text == "[transcribing...]"
        || (text.ends_with(']') && (text.starts_with("[speech:") || text.starts_with("[speech detected:")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGIN: u64 = EPOCH_MS_FLOOR + 1_000;

    fn result(text: &str, is_final: bool, segment: Option<&str>) -> TranscriptResult {
        TranscriptResult {
            text: text.into(),
            is_final,
            confidence: 0.9,
            timestamp_ms: 500,
            speaker: None,
            language: None,
            segment_id: segment.map(str::to_string),
            duration_ms: None,
            speaker_tag: None,
        }
    }

    #[test]
    fn an_interim_updates_the_turn_and_a_final_ends_it() {
        let mut rule = FinalResultRule::new(ORIGIN);
        assert_eq!(
            rule.report(&result(" What entities ", false, None)),
            Some(ProviderTurn::Updated { text: "What entities".into(), start_ms: ORIGIN + 500, confirmed: None })
        );
        let last = TranscriptResult { duration_ms: Some(2_000), ..result("What entities?", true, None) };
        assert_eq!(
            rule.report(&last),
            Some(ProviderTurn::Ended { text: "What entities?".into(), start_ms: ORIGIN + 500, end_ms: Some(ORIGIN + 2_500) })
        );
    }

    #[test]
    fn an_epoch_time_is_kept() {
        let mut rule = FinalResultRule::new(ORIGIN);
        let spoken = TranscriptResult { timestamp_ms: ORIGIN + 9_000, ..result("Hi", false, None) };
        assert!(matches!(rule.report(&spoken), Some(ProviderTurn::Updated { start_ms, .. }) if start_ms == ORIGIN + 9_000));
    }

    #[test]
    fn placeholders_and_empty_text_are_not_speech() {
        let mut rule = FinalResultRule::new(ORIGIN);
        for text in ["", "  ", "[transcribing...]", "[speech: 2.0s]", "[speech detected: 3.1s]"] {
            assert_eq!(rule.report(&result(text, true, None)), None, "{text:?}");
        }
    }

    #[test]
    fn a_withdrawn_hypothesis_cuts_the_turn() {
        let mut rule = FinalResultRule::new(ORIGIN);
        assert_eq!(rule.report(&TranscriptResult::clear_interim()), Some(ProviderTurn::Cut));
    }

    #[test]
    fn a_late_refinement_of_a_finished_segment_is_skipped() {
        let mut rule = FinalResultRule::new(ORIGIN);
        assert!(rule.report(&result("Hello", true, Some("line_0"))).is_some());
        assert_eq!(rule.report(&result("Hello there", false, Some("line_0"))), None);
        assert_eq!(rule.report(&result("Hello there", true, Some("line_0"))), None);
        assert!(rule.report(&result("Next", false, Some("line_1"))).is_some());
    }
}
