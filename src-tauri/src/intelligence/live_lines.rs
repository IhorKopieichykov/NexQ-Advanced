//! The running meeting's transcript as a request to the model carries it.

use serde::Serialize;

use crate::llm::cli_agent::routing::INTERIM_SUFFIX;
use crate::pipeline::side::Party;
use crate::transcript::lines::Line;
use crate::transcript::Transcript;

#[derive(Serialize)]
struct PromptLine<'a> {
    id: &'a str,
    text: &'a str,
    speaker: String,
    timestamp_ms: u64,
}

/// Every line of either side as the `transcript_segments` JSON of a request.
/// Words still being recognized are in it, marked as such.
pub fn to_json(transcript: &Transcript) -> String {
    let lines: Vec<PromptLine> = transcript
        .lines()
        .iter()
        .filter_map(|line| {
            let pending = line.pending_text.as_deref().filter(|text| !text.trim().is_empty());
            let text = pending.unwrap_or(&line.text).trim();
            let speaker = speaker(transcript, line);
            let speaker = match (line.is_final && pending.is_none(), speaker.as_str()) {
                (true, _) => speaker,
                (false, "User") => format!("You{INTERIM_SUFFIX}"),
                (false, other) => format!("{other}{INTERIM_SUFFIX}"),
            };
            (!text.is_empty()).then_some(PromptLine { id: &line.id, text, speaker, timestamp_ms: line.timestamp_ms })
        })
        .collect();
    serde_json::to_string(&lines).unwrap_or_else(|_| "[]".into())
}

/// The person's name where the other side's voices are told apart ("Erin",
/// "Speaker 2"), else the side.
fn speaker(transcript: &Transcript, line: &Line) -> String {
    let voice = transcript.voice_of(line);
    let person = (line.party == Party::Them && voice.tag.is_some())
        .then(|| transcript.people().get(&voice.key()))
        .flatten();
    person.map_or_else(|| line.party.speaker().to_string(), |person| person.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::{Heard, Place};

    fn hear(transcript: &mut Transcript, id: &str, party: Party, tag: Option<&str>, text: &str, is_final: bool) {
        let heard = Heard {
            id: id.into(),
            text: text.into(),
            party,
            speaker_id: None,
            speaker_tag: tag.map(Into::into),
            timestamp_ms: 5,
            is_final,
            confidence: 1.0,
        };
        transcript.hear(heard, 0);
    }

    /// (id, speaker, text)
    fn sent(transcript: &Transcript) -> Vec<(String, String, String)> {
        let lines: Vec<serde_json::Value> = serde_json::from_str(&to_json(transcript)).unwrap();
        let field = |line: &serde_json::Value, key: &str| line[key].as_str().unwrap().to_string();
        lines.iter().map(|line| (field(line, "id"), field(line, "speaker"), field(line, "text"))).collect()
    }

    fn row(id: &str, speaker: &str, text: &str) -> (String, String, String) {
        (id.into(), speaker.into(), text.into())
    }

    #[test]
    fn people_go_by_the_name_they_have_now_and_the_rest_by_their_side() {
        let mut transcript = Transcript::new(Place::Online);
        hear(&mut transcript, "a", Party::Them, Some("S1"), "We ship", true);
        hear(&mut transcript, "b", Party::Them, Some("S2"), "Agreed", true);
        hear(&mut transcript, "c", Party::You, None, "Great", true);
        hear(&mut transcript, "d", Party::Them, None, "Plain", true);
        transcript.people_mut().rename("them:S1", "Erin");
        assert_eq!(
            sent(&transcript),
            [row("a", "Erin", "We ship"), row("b", "Speaker 2", "Agreed"), row("c", "User", "Great"), row("d", "Them", "Plain")]
        );
        // A line given to someone else is theirs.
        transcript.give(&["b".into()], "them:S1");
        assert_eq!(sent(&transcript)[1], row("b", "Erin", "Agreed"));
    }

    #[test]
    fn words_still_being_recognized_are_marked() {
        let mut transcript = Transcript::new(Place::Online);
        hear(&mut transcript, "a", Party::You, None, "hello", true);
        hear(&mut transcript, "a", Party::You, None, "hello world", false);
        hear(&mut transcript, "b", Party::Them, None, "partial", false);
        assert_eq!(sent(&transcript), [row("a", "You (interim)", "hello world"), row("b", "Them (interim)", "partial")]);
    }
}
