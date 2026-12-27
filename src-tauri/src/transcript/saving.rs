//! What of the running meeting is saved, and when: a line once it is final
//! and again when it grew or went to someone else, the people at the end.
//! Where to is the caller's business.

use std::time::Duration;

use super::live::{speakers_view, LineView, MeetingTranscript, SpeakerView};
use super::people::{key_parts, MatchBand};

/// How often the first line that can't be saved is tried when the meeting ends.
const LAST_ATTEMPTS: u32 = 3;
const RETRY_AFTER: Duration = Duration::from_millis(300);

/// What was saved of a line: its words and speaker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Saved {
    text: String,
    speaker_id: String,
    speaker_tag: Option<String>,
}

impl Saved {
    fn of(line: &LineView) -> Self {
        Self { text: line.text.clone(), speaker_id: line.speaker_id.clone(), speaker_tag: line.speaker_tag.clone() }
    }
}

impl MeetingTranscript {
    /// Save every final line that is not saved as it is now; how many could
    /// not be. Blocks for as long as `save` does.
    pub fn save_lines<E>(&self, save: impl Fn(&LineView) -> Result<(), E>) -> usize {
        self.save_with(1, save)
    }

    /// [`save_lines`](Self::save_lines) for the last time, trying harder.
    pub fn save_last_lines<E>(&self, save: impl Fn(&LineView) -> Result<(), E>) -> usize {
        self.save_with(LAST_ATTEMPTS, save)
    }

    fn save_with<E>(&self, attempts: u32, save: impl Fn(&LineView) -> Result<(), E>) -> usize {
        // Held to the end: two savers never write the same line in turn.
        let mut saved = self.saved();
        let mut failed = 0;
        for line in self.everything().lines.iter().filter(|line| line.is_final) {
            let now = Saved::of(line);
            if saved.get(&line.id) == Some(&now) {
                continue;
            }
            // Once a line failed every attempt the database is likely away: the rest get one each.
            let attempts = if failed > 0 { 1 } else { attempts };
            let done = (0..attempts).any(|attempt| {
                if attempt > 0 {
                    std::thread::sleep(RETRY_AFTER);
                }
                save(line).is_ok()
            });
            if done {
                saved.insert(line.id.clone(), now);
            } else {
                failed += 1;
            }
        }
        failed
    }

    /// The people to save with the meeting: without those whose lines all went
    /// to another, and those the user made for a line that is theirs no more.
    pub fn people_to_save(&self) -> Vec<SpeakerView> {
        self.read(|transcript| {
            let with_lines: Vec<String> =
                transcript.lines().iter().map(|line| transcript.voice_of(line).key()).collect();
            let made = |key: &str| key_parts(key).1.is_some_and(|tag| tag.starts_with('X'));
            let mut people = speakers_view(transcript).list;
            people.retain(|person| person.joined_into.is_none() && (!made(&person.id) || with_lines.contains(&person.id)));
            for person in &mut people {
                // Speaker memory stores a match by itself. As a name it would look typed.
                if let Some(matched) = person.live_match.take_if(|matched| matched.band == MatchBand::High) {
                    person.display_name = matched.placeholder;
                    person.color = matched.placeholder_color;
                }
            }
            people
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::diarize::live_names::LivePersonRef;
    use crate::pipeline::side::Party;
    use crate::transcript::live::Edit;
    use crate::transcript::people::Hint;
    use crate::transcript::{Heard, Place};

    fn meeting() -> MeetingTranscript {
        MeetingTranscript::new("m", Place::Online, Box::new(|_| {}))
    }

    fn say(transcript: &MeetingTranscript, id: &str, text: &str, tag: &str, is_final: bool) {
        let heard = Heard {
            id: id.into(),
            text: text.into(),
            party: Party::Them,
            speaker_id: None,
            speaker_tag: Some(tag.into()),
            timestamp_ms: 1,
            is_final,
            confidence: 1.0,
        };
        transcript.change(|t| t.hear(heard, 1));
    }

    /// What a save writes: "id text tag".
    fn written(transcript: &MeetingTranscript) -> Vec<String> {
        let written = RefCell::new(Vec::new());
        let failed = transcript.save_lines(|line| {
            written.borrow_mut().push(format!("{} {} {}", line.id, line.text, line.speaker_tag.as_deref().unwrap_or("-")));
            Ok::<_, ()>(())
        });
        assert_eq!(failed, 0);
        written.into_inner()
    }

    #[test]
    fn a_line_is_saved_once_it_is_final_and_again_when_it_grew_or_changed_hands() {
        let transcript = meeting();
        say(&transcript, "a", "We ship", "S1", true);
        say(&transcript, "b", "thr", "S1", false);
        say(&transcript, "c", "four", "S2", true);
        assert_eq!(written(&transcript), ["a We ship S1", "c four S2"]);
        assert!(written(&transcript).is_empty());

        // Words still open are not part of the final line.
        say(&transcript, "a", "We ship on", "S1", false);
        assert!(written(&transcript).is_empty());
        say(&transcript, "a", "We ship on Friday", "S1", true);
        assert_eq!(written(&transcript), ["a We ship on Friday S1"]);

        transcript.edit(Edit::Join { from: "them:S1".into(), into: "them:S2".into() });
        assert_eq!(written(&transcript), ["a We ship on Friday S2"]);
        transcript.edit(Edit::UndoJoin { from: "them:S1".into() });
        assert_eq!(written(&transcript), ["a We ship on Friday S1"]);
    }

    #[test]
    fn a_line_that_could_not_be_saved_is_tried_again_and_the_others_are_saved() {
        let transcript = meeting();
        for id in ["a", "b", "c"] {
            say(&transcript, id, "x", "S1", true);
        }
        assert_eq!(transcript.save_lines(|line| if line.id == "b" { Err(()) } else { Ok(()) }), 1);
        assert_eq!(written(&transcript), ["b x S1"]);
    }

    #[test]
    fn the_last_save_tries_harder_until_the_database_seems_away() {
        let transcript = meeting();
        for id in ["a", "b", "c"] {
            say(&transcript, id, "x", "S1", true);
        }
        let calls = RefCell::new(String::new());
        let failed = transcript.save_last_lines(|line| {
            calls.borrow_mut().push_str(&line.id);
            // The first line works the second time, the others never.
            if *calls.borrow() == "aa" { Ok(()) } else { Err(()) }
        });
        assert_eq!((failed, calls.into_inner().as_str()), (2, "aabbbc"));
    }

    #[test]
    fn people_are_saved_as_the_user_left_them() {
        let transcript = meeting();
        for (id, tag) in [("a", "S1"), ("b", "S2"), ("c", "S3"), ("d", "S4")] {
            say(&transcript, id, "x", tag, true);
        }
        let person = |name: &str| LivePersonRef { id: name.into(), name: name.into(), color: "#1".into(), is_self: false };
        transcript.hint("them:S1", Hint::High(person("Alice")));
        transcript.hint("them:S2", Hint::Mid(person("Bob")));
        transcript.edit(Edit::Confirm { key: "them:S2".into() });
        transcript.hint("them:S3", Hint::High(person("Carol")));
        transcript.edit(Edit::Rename { key: "them:S3".into(), name: "Caro".into() });
        transcript.edit(Edit::Join { from: "them:S4".into(), into: "them:S3".into() });
        transcript.edit(Edit::GiveToNew { ids: vec!["a".into()], name: "Dana".into() });
        let saved = |transcript: &MeetingTranscript| -> Vec<(String, String)> {
            transcript.people_to_save().into_iter().map(|p| (p.id, p.display_name)).collect()
        };
        let pair = |id: &str, name: &str| (id.to_string(), name.to_string());
        let mut expected = vec![
            pair("you", "You"),
            pair("them", "Them"),
            pair("them:S1", "Speaker 1"),
            pair("them:S2", "Bob"),
            pair("them:S3", "Caro"),
            pair("them:X1", "Dana"),
        ];
        assert_eq!(saved(&transcript), expected);
        assert_ne!(transcript.people_to_save()[2].color, "#1");
        transcript.edit(Edit::TakeBack { ids: vec!["a".into()] });
        expected.pop();
        assert_eq!(saved(&transcript), expected);
    }
}
