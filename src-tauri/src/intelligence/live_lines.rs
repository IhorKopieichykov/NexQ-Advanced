//! The running meeting's transcript as a request to the model carries it.

use serde::Serialize;

use crate::llm::cli_agent::routing::{self, INTERIM_SUFFIX};
use crate::pipeline::side::Party;
use crate::transcript::lines::Line;
use crate::transcript::Transcript;

use super::context_scope::{self, TranscriptWindow};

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

/// The lines of [`to_json`] (or of a past meeting) as the prompt has them, within the window
/// (the per-action window or the user's scope), and the window that applied
/// in seconds (0 = all). Segments whose span overlaps the window are kept
/// (see `context_scope::overlapping`).
/// When `include_segment_ids` is true, each line includes the segment ID for LLM reference.
/// STT engines stamp segments either in epoch ms or relative to their stream
/// start, so segment times and a `Since` cutoff are compared relative to the
/// live meeting's `start_ms` (0 when there is none), like the session path.
pub fn prompt_text(
    segments_json: &str,
    window: TranscriptWindow,
    include_segment_ids: bool,
    start_ms: i64,
) -> (String, u64) {
    #[derive(serde::Deserialize)]
    struct Seg {
        #[serde(default)]
        id: String,
        text: String,
        speaker: String,
        timestamp_ms: u64,
    }
    let segments: Vec<Seg> = match serde_json::from_str(segments_json) {
        Ok(s) => s,
        Err(e) => {
            log::warn!("Failed to parse frontend transcript segments: {}", e);
            return (String::new(), context_scope::effective_window_seconds(window, &[]));
        }
    };

    let starts: Vec<u64> = segments
        .iter()
        .map(|s| routing::relative_ms(s.timestamp_ms as i64, start_ms))
        .collect();
    let window = match window {
        TranscriptWindow::Since(ms) => TranscriptWindow::Since(routing::relative_ms(ms, start_ms) as i64),
        other => other,
    };
    let effective_window = context_scope::effective_window_seconds(window, &starts);

    let text = context_scope::overlapping(&starts, window)
        .into_iter()
        .map(|i| &segments[i])
        .map(|s| {
            let label = match s.speaker.as_str() {
                "User" => "You",
                "Them" => "Them",
                other => other,
            };
            if include_segment_ids && !s.id.is_empty() {
                format!("[{}] {}: {}", s.id, label, s.text)
            } else {
                format!("[{}]: {}", label, s.text)
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    (text, effective_window)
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

    const SEGS: &str = r#"[
        {"id":"a","text":"Intro","speaker":"User","timestamp_ms":1000},
        {"id":"b","text":"A long merged answer","speaker":"Them","timestamp_ms":100000},
        {"id":"c","text":"Next","speaker":"User","timestamp_ms":290000}
    ]"#;

    #[test]
    fn stateless_transcript_keeps_segments_overlapping_the_window() {
        // 60 s before the newest segment = 230 s: "b" began earlier but ran until 290 s.
        let (text, window) = prompt_text(SEGS, TranscriptWindow::Seconds(60), false, 0);
        assert_eq!(text, "[Them]: A long merged answer\n[You]: Next");
        assert_eq!(window, 60);
        let (text, window) = prompt_text(SEGS, TranscriptWindow::Seconds(0), true, 0);
        assert_eq!(text.lines().count(), 3);
        assert!(text.starts_with("[a] You: Intro"));
        assert_eq!(window, 0);
    }

    #[test]
    fn stateless_transcript_since_a_time_reports_the_effective_window() {
        let (text, window) = prompt_text(SEGS, TranscriptWindow::Since(200_000), false, 0);
        assert_eq!(text, "[Them]: A long merged answer\n[You]: Next");
        assert_eq!(window, 90);
        let (text, _) = prompt_text("not json", TranscriptWindow::Since(0), false, 0);
        assert!(text.is_empty());
    }

    #[test]
    fn stateless_since_cutoff_matches_stream_relative_and_epoch_segments() {
        // Meeting started at epoch START; "Them" is stamped relative to its
        // stream, "You" in epoch ms.
        const START: i64 = 1_700_000_000_000;
        let segs = format!(
            r#"[
            {{"id":"a","text":"Early","speaker":"Them","timestamp_ms":10000}},
            {{"id":"a2","text":"Before","speaker":"Them","timestamp_ms":60000}},
            {{"id":"b","text":"Mine","speaker":"User","timestamp_ms":{}}},
            {{"id":"c","text":"Late","speaker":"Them","timestamp_ms":200000}}
        ]"#,
            START + 150_000
        );
        let (text, window) =
            prompt_text(&segs, TranscriptWindow::Since(START + 120_000), false, START);
        // "Before" (60 s) runs until "Mine" (150 s), past the 120 s cutoff.
        assert_eq!(text, "[Them]: Before
[You]: Mine
[Them]: Late");
        assert_eq!(window, 80);
    }
}
