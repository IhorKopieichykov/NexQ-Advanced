//! The transcript of the running meeting, for everyone who uses it at once:
//! the sides write lines, the windows show it and change who said what. Every
//! change goes out as an [`Update`] in order, so a window only mirrors.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::diarize::live_names::LivePersonRef;

use super::lines::{Line, Touched};
use super::people::{Hint, Match, Source, Voice};
use super::saving::Saved;
use super::{Place, Transcript};

/// What changed. With `full` it is everything, in order; else the lines are
/// put in by id (new ones at the end). A window that missed one (`seq` counts
/// by one) asks for everything.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Update {
    pub meeting_id: String,
    pub seq: u64,
    pub full: bool,
    pub lines: Vec<LineView>,
    pub removed: Vec<String>,
    /// Everyone, when anything about anyone changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speakers: Option<SpeakersView>,
}

/// A line as it is shown and saved.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LineView {
    pub id: String,
    pub text: String,
    /// `User` or `Them`.
    pub speaker: &'static str,
    pub speaker_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker_tag: Option<String>,
    pub timestamp_ms: u64,
    pub is_final: bool,
    pub confidence: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_text: Option<String>,
    /// The person the recognizer says it is, when the user chose another.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detected_key: Option<String>,
    /// The user gave this one line to someone.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub given: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SpeakersView {
    /// In the order they appeared.
    pub list: Vec<SpeakerView>,
    /// The new voice to ask about.
    pub asking: Option<String>,
    /// People all of whose lines are another's, by key.
    pub joins: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SpeakerView {
    pub id: String,
    pub display_name: String,
    pub source: Source,
    pub color: String,
    pub stats: StatsView,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub typed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_match: Option<Match>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_suggestion: Option<LivePersonRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub joined_into: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct StatsView {
    pub segment_count: u64,
    pub word_count: u64,
    /// Not measured while the meeting runs.
    pub talk_time_ms: u64,
    pub last_spoke_ms: u64,
}

/// What the user does with the speakers. People go by their key (`them:S2`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Edit {
    Rename { key: String, name: String },
    /// These lines, and only these, are this person's.
    Give { ids: Vec<String>, key: String },
    GiveToNew { ids: Vec<String>, name: String },
    TakeBack { ids: Vec<String> },
    /// All lines of `from`, also later ones, are `into`'s.
    Join { from: String, into: String },
    UndoJoin { from: String },
    /// Yes to "John?".
    Confirm { key: String },
    /// No to "John?".
    Reject { key: String },
    /// The user does not want to name the new voice.
    StopAsking,
}

/// What an [`Edit`] teaches speaker memory about a voice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Learned {
    Named { key: String, name: String },
    Is { key: String, person_id: String },
    IsNot { key: String, person_id: String },
}

/// Gets every update, in order. Must not come back to the transcript.
pub type Sink = Box<dyn Fn(&Update) + Send + Sync>;

struct State {
    transcript: Transcript,
    seq: u64,
    /// The speakers as last sent.
    speakers: SpeakersView,
    /// The meeting ended: nothing changes any more.
    closed: bool,
}

pub struct MeetingTranscript {
    meeting_id: String,
    state: Mutex<State>,
    sink: Sink,
    /// The lines as last saved, by id.
    saved: Mutex<HashMap<String, Saved>>,
    /// A final line changed, or the transcript is gone.
    to_save: Arc<Notify>,
}

impl Drop for MeetingTranscript {
    fn drop(&mut self) {
        self.to_save.notify_one();
    }
}

impl MeetingTranscript {
    pub fn new(meeting_id: &str, place: Place, sink: Sink) -> Self {
        let transcript = Transcript::new(place);
        let speakers = speakers_view(&transcript);
        Self { meeting_id: meeting_id.to_string(), state: Mutex::new(State { transcript, seq: 0, speakers, closed: false }), sink, saved: Mutex::default(), to_save: Arc::default() }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn saved(&self) -> MutexGuard<'_, HashMap<String, Saved>> {
        self.saved.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn meeting_id(&self) -> &str {
        &self.meeting_id
    }

    /// Woken when there may be a line to save, and when the transcript is gone.
    pub fn to_save(&self) -> Arc<Notify> {
        self.to_save.clone()
    }

    /// Change the transcript and send what came of it. The update leaves under
    /// the lock, so they leave in order.
    pub fn change(&self, change: impl FnOnce(&mut Transcript) -> Touched) {
        let mut state = self.state();
        if state.closed {
            return;
        }
        let touched = change(&mut state.transcript);
        let speakers = speakers_view(&state.transcript);
        let speakers = (speakers != state.speakers).then_some(speakers);
        if touched == Touched::default() && speakers.is_none() {
            return;
        }
        if let Some(speakers) = &speakers {
            state.speakers = speakers.clone();
        }
        state.seq += 1;
        let lines = state.transcript.lines().iter().filter(|line| touched.changed.contains(&line.id));
        let update = Update {
            meeting_id: self.meeting_id.clone(),
            seq: state.seq,
            full: false,
            lines: lines.map(|line| line_view(&state.transcript, line)).collect(),
            removed: touched.removed,
            speakers,
        };
        (self.sink)(&update);
        if update.lines.iter().any(|line| line.is_final) {
            self.to_save.notify_one();
        }
    }

    pub fn edit(&self, edit: Edit) -> Option<Learned> {
        let mut learned = None;
        self.change(|transcript| {
            match edit {
                Edit::Rename { key, name } => {
                    if transcript.people_mut().rename(&key, &name) {
                        learned = Some(Learned::Named { key, name });
                    }
                }
                Edit::Give { ids, key } => return transcript.give(&ids, &key),
                Edit::GiveToNew { ids, name } => return transcript.give_to_new(&ids, &name),
                Edit::TakeBack { ids } => return transcript.take_back(&ids),
                Edit::Join { from, into } => return transcript.join(&from, &into),
                Edit::UndoJoin { from } => return transcript.undo_join(&from),
                Edit::Confirm { key } => {
                    learned = transcript.people_mut().confirm(&key).map(|person_id| Learned::Is { key, person_id });
                }
                Edit::Reject { key } => {
                    learned = transcript.people_mut().reject(&key).map(|person_id| Learned::IsNot { key, person_id });
                }
                Edit::StopAsking => transcript.people_mut().stop_asking(),
            }
            Touched::default()
        });
        learned
    }

    /// What speaker memory says about a voice.
    pub fn hint(&self, key: &str, hint: Hint) {
        self.change(|transcript| {
            transcript.people_mut().hint(key, hint);
            Touched::default()
        });
    }

    /// Look at the transcript as it is now.
    pub fn read<T>(&self, read: impl FnOnce(&Transcript) -> T) -> T {
        read(&self.state().transcript)
    }

    /// How many changes there were.
    pub fn seq(&self) -> u64 {
        self.state().seq
    }

    /// No more changes, unless there was one after `seq`; whether it is closed.
    pub fn close_at(&self, seq: u64) -> bool {
        let mut state = self.state();
        state.closed |= state.seq == seq;
        state.closed
    }

    /// All of it, for a window that opens or missed something.
    pub fn everything(&self) -> Update {
        let state = self.state();
        Update {
            meeting_id: self.meeting_id.clone(),
            seq: state.seq,
            full: true,
            lines: state.transcript.lines().iter().map(|line| line_view(&state.transcript, line)).collect(),
            removed: Vec::new(),
            speakers: Some(state.speakers.clone()),
        }
    }
}

fn line_view(transcript: &Transcript, line: &Line) -> LineView {
    let Voice { id, tag } = transcript.voice_of(line);
    let given = transcript.given_to(&line.id).is_some();
    let moved = given || id != line.voice.id || tag != line.voice.tag;
    LineView {
        id: line.id.clone(),
        text: line.text.clone(),
        speaker: line.party.speaker(),
        speaker_id: id,
        speaker_tag: tag,
        timestamp_ms: line.timestamp_ms,
        is_final: line.is_final,
        confidence: line.confidence,
        pending_text: line.pending_text.clone(),
        detected_key: moved.then(|| line.voice.key()),
        given,
    }
}

pub(super) fn speakers_view(transcript: &Transcript) -> SpeakersView {
    let stats = transcript.stats();
    let list = transcript.people().all().iter().map(|person| {
        let said = stats.get(&person.key).copied().unwrap_or_default();
        SpeakerView {
            id: person.key.clone(),
            display_name: person.name.clone(),
            source: person.source,
            color: person.color.clone(),
            stats: StatsView { segment_count: said.lines, word_count: said.words, talk_time_ms: 0, last_spoke_ms: said.last_spoke_ms },
            typed: person.typed,
            live_match: person.matched.clone(),
            live_suggestion: person.suggestion.clone(),
            joined_into: person.joined_into.clone(),
        }
    });
    SpeakersView {
        list: list.collect(),
        asking: transcript.people().asking().map(Into::into),
        joins: transcript.joins().map(|(from, into)| (from.to_string(), into.to_string())).collect(),
    }
}

/// The running meeting's transcript, if a meeting runs.
#[derive(Default)]
pub struct LiveTranscript(Mutex<Option<Arc<MeetingTranscript>>>);

impl LiveTranscript {
    /// Start an empty one, dropping one still there.
    pub fn start(&self, meeting_id: &str, place: Place, sink: Sink) -> Arc<MeetingTranscript> {
        let transcript = Arc::new(MeetingTranscript::new(meeting_id, place, sink));
        *self.slot() = Some(transcript.clone());
        transcript
    }

    /// Drop the transcript of `meeting_id`; another id changes nothing.
    pub fn end(&self, meeting_id: &str) {
        self.slot().take_if(|transcript| transcript.meeting_id == meeting_id);
    }

    pub fn get(&self) -> Option<Arc<MeetingTranscript>> {
        self.slot().clone()
    }

    /// The transcript of `meeting_id`, if that meeting runs.
    pub fn of(&self, meeting_id: &str) -> Option<Arc<MeetingTranscript>> {
        self.get().filter(|transcript| transcript.meeting_id == meeting_id)
    }

    /// For whoever writes into it. Weak: what a meeting's capture still hears
    /// after the meeting ended reaches nothing, not even the next meeting.
    pub fn current(&self) -> Weak<MeetingTranscript> {
        self.slot().as_ref().map(Arc::downgrade).unwrap_or_default()
    }

    fn slot(&self) -> MutexGuard<'_, Option<Arc<MeetingTranscript>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::side::Party;
    use crate::transcript::Heard;

    type Sent = Arc<Mutex<Vec<Update>>>;

    fn started() -> (MeetingTranscript, Sent) {
        let sent = Sent::default();
        let sink = sent.clone();
        let transcript = MeetingTranscript::new("m", Place::Online, Box::new(move |update| sink.lock().unwrap().push(update.clone())));
        (transcript, sent)
    }

    fn say(transcript: &MeetingTranscript, id: &str, text: &str, tag: Option<&str>, is_final: bool) {
        let heard = Heard {
            id: id.into(),
            text: text.into(),
            party: Party::Them,
            speaker_id: None,
            speaker_tag: tag.map(Into::into),
            timestamp_ms: 1,
            is_final,
            confidence: 1.0,
        };
        transcript.change(|t| t.hear(heard, 5));
    }

    /// A window as it should mirror: it only applies what it is sent.
    #[derive(Default)]
    struct Window {
        seq: u64,
        lines: Vec<LineView>,
        speakers: Option<SpeakersView>,
    }

    impl Window {
        fn apply(&mut self, update: &Update) {
            if update.full {
                self.lines.clear();
            } else if update.seq <= self.seq {
                return;
            } else {
                assert_eq!(update.seq, self.seq + 1, "nothing is skipped");
            }
            self.seq = update.seq;
            for line in &update.lines {
                match self.lines.iter_mut().find(|known| known.id == line.id) {
                    Some(known) => *known = line.clone(),
                    None => self.lines.push(line.clone()),
                }
            }
            self.lines.retain(|line| !update.removed.contains(&line.id));
            if let Some(speakers) = &update.speakers {
                self.speakers = Some(speakers.clone());
            }
        }

        fn shows(&self, transcript: &MeetingTranscript) {
            let now = transcript.everything();
            assert_eq!((self.seq, &self.lines, &self.speakers), (now.seq, &now.lines, &now.speakers));
        }
    }

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    #[test]
    fn every_window_mirrors_the_transcript_whenever_it_opens_and_whoever_changes_it() {
        let (transcript, sent) = started();
        let mut first = Window::default();
        first.apply(&transcript.everything());
        say(&transcript, "a", "We ship", Some("S1"), true);
        say(&transcript, "b", "Soon", Some("S2"), false);

        // The second window opens now; an update it already has reaches it late.
        let mut second = Window::default();
        second.apply(&transcript.everything());
        say(&transcript, "a", "We ship to", Some("S1"), false);
        say(&transcript, "b", "", Some("S2"), false);
        for edit in [
            Edit::Rename { key: "them:S1".into(), name: "Erin".into() },
            Edit::GiveToNew { ids: ids(&["a"]), name: "Dana".into() },
            Edit::Join { from: "them:X1".into(), into: "them:S2".into() },
        ] {
            assert_ne!(transcript.edit(edit.clone()).is_some(), !matches!(edit, Edit::Rename { .. }));
        }
        for update in sent.lock().unwrap().iter() {
            first.apply(update);
            second.apply(update);
        }
        first.shows(&transcript);
        second.shows(&transcript);
        let line = &first.lines[0];
        assert_eq!((line.speaker_tag.as_deref(), line.detected_key.as_deref(), line.given), (Some("S2"), Some("them:S1"), true));
        assert_eq!(line.pending_text.as_deref(), Some("We ship to"));
        assert_eq!(first.lines.len(), 1);
    }

    #[test]
    fn an_update_has_only_what_changed_and_nothing_is_sent_for_nothing() {
        let (transcript, sent) = started();
        say(&transcript, "a", "one", Some("S1"), true);
        say(&transcript, "b", "two", Some("S1"), false);
        say(&transcript, "zz", "", None, false);
        transcript.edit(Edit::TakeBack { ids: ids(&["a"]) });
        transcript.edit(Edit::StopAsking);
        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].lines.iter().map(|line| line.id.as_str()).collect::<Vec<_>>(), ["b"]);
        assert_eq!(sent[1].speakers, None);
    }

    #[test]
    fn a_change_after_the_last_save_keeps_the_transcript_open() {
        let (transcript, sent) = started();
        say(&transcript, "a", "one", Some("S1"), true);
        let saved = transcript.seq();
        let rename = |name: &str| transcript.edit(Edit::Rename { key: "them:S1".into(), name: name.into() });
        assert!(rename("Alice").is_some());
        assert!(!transcript.close_at(saved));
        assert!(rename("Bob").is_some());
        assert!(transcript.close_at(transcript.seq()));
        let before = sent.lock().unwrap().len();
        assert!(rename("Late").is_none());
        assert_eq!(sent.lock().unwrap().len(), before);
    }

    #[test]
    fn speaker_memory_learns_what_the_user_says_about_a_voice() {
        let (transcript, _) = started();
        say(&transcript, "a", "one", Some("S2"), true);
        let key = || "them:S2".to_string();
        let john = LivePersonRef { id: "p".into(), name: "John".into(), color: "#1".into(), is_self: false };
        assert_eq!(transcript.edit(Edit::Confirm { key: key() }), None);
        transcript.hint("them:S2", Hint::Mid(john.clone()));
        assert_eq!(transcript.edit(Edit::Reject { key: key() }), Some(Learned::IsNot { key: key(), person_id: "p".into() }));
        transcript.hint("them:S2", Hint::Mid(john));
        assert_eq!(transcript.edit(Edit::Confirm { key: key() }), Some(Learned::Is { key: key(), person_id: "p".into() }));
        assert_eq!(
            transcript.edit(Edit::Rename { key: key(), name: "Jo".into() }),
            Some(Learned::Named { key: key(), name: "Jo".into() })
        );
        assert_eq!(transcript.edit(Edit::Rename { key: "them:S9".into(), name: "Jo".into() }), None);
    }

    #[test]
    fn what_a_meeting_still_hears_after_its_end_reaches_nothing() {
        let live = LiveTranscript::default();
        live.start("one", Place::Online, Box::new(|_| {}));
        let writer = live.current();
        live.end("other");
        assert!(writer.upgrade().is_some());
        live.end("one");
        assert!(writer.upgrade().is_none() && live.get().is_none());
        live.start("two", Place::Online, Box::new(|_| {}));
        assert!(writer.upgrade().is_none());
    }

    #[test]
    fn the_windows_get_the_agreed_shape() {
        let (transcript, _) = started();
        say(&transcript, "a", "We ship", Some("S1"), true);
        say(&transcript, "a", "We ship to", Some("S1"), false);
        say(&transcript, "b", "Fine", Some("S2"), true);
        transcript.edit(Edit::Give { ids: ids(&["a"]), key: "them:S2".into() });
        let person = LivePersonRef { id: "p".into(), name: "Alice".into(), color: "#112233".into(), is_self: false };
        transcript.hint("them:S1", Hint::High(person.clone()));
        transcript.hint("them:S2", Hint::Mid(person));
        crate::assert_contract!("transcript_changed", transcript.everything());
        let edit: Edit = crate::contract::input("edit_live_transcript", "edit");
        assert_eq!(edit, Edit::Join { from: "them:S2".into(), into: "them:S1".into() });
        // Saved under the same names.
        for source in [Source::Fixed, Source::Room, Source::Diarization, Source::RemoteTag] {
            assert_eq!(serde_json::json!(source), source.name());
        }
    }
}
