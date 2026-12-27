//! One number for one voice in the whole meeting. A speech engine counts the
//! speakers anew on every connection, so its second "S1" may be someone else:
//! it gets a number nobody had. The same person may so get a second number,
//! which the user can join; a wrong name would go unnoticed.

use std::sync::Weak;

use crate::transcript::live::MeetingTranscript;

#[derive(Default)]
pub struct VoiceNumbers {
    /// Knows the numbers an earlier capture gave.
    meeting: Weak<MeetingTranscript>,
    /// Added to the engine's own numbers.
    before: usize,
    highest: usize,
}

impl VoiceNumbers {
    pub fn new(meeting: Weak<MeetingTranscript>) -> Self {
        Self { meeting, ..Default::default() }
    }

    /// The engine counts from one again.
    pub fn restart(&mut self) {
        let given = self.meeting.upgrade().map_or(0, |meeting| meeting.read(|transcript| transcript.people().voices()));
        self.before = self.highest.max(given);
    }

    /// The meeting's tag for the engine's: "S1" is "S4" once three were heard before.
    pub fn tag(&mut self, tag: &mut Option<String>) {
        let Some(number) = tag.as_deref().and_then(|tag| tag.strip_prefix('S')?.parse::<usize>().ok()) else { return };
        let number = self.before + number;
        self.highest = self.highest.max(number);
        *tag = Some(format!("S{number}"));
    }
}
