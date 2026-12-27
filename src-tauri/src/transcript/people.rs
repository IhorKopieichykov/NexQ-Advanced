//! The people of a meeting: what they are called and how the name came about.
//! A name the user typed is never touched by a voice match, a confirmed match
//! never by a later one.

use serde::Serialize;

use crate::diarize::live_names::LivePersonRef;

/// A voice whose speaker is not known yet: speaker detection settles it later.
pub const PENDING: &str = "__pending";

/// Who said a line, as the line carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Voice {
    /// `you`, `them`, `room`, `speaker_1`, `manual_X1`.
    pub id: String,
    /// `S2`, or `X1` for a person the user made. Tells the people behind `them` apart.
    pub tag: Option<String>,
}

impl Voice {
    pub fn new(id: &str, tag: Option<&str>) -> Self {
        Self { id: id.into(), tag: tag.filter(|tag| !tag.is_empty()).map(Into::into) }
    }

    /// The voice of the person with this key.
    pub fn of(key: &str) -> Self {
        let (id, tag) = key_parts(key);
        Self { id, tag }
    }

    /// The key of the person: `them:S2` behind a call, else the id.
    pub fn key(&self) -> String {
        match &self.tag {
            Some(tag) if self.id == "them" => format!("them:{tag}"),
            _ => self.id.clone(),
        }
    }
}

/// What a person's key ("them:S8", "speaker_1", "manual_X1") means on a line: the speaker id and the tag the
/// line carries when it reads as that person's. An online remote voice is `them` with its tag; a diarized
/// person is its own id (its tag follows from the number: `speaker_1` is "S2"). Mirrors `lineIdentity` in
/// `src/lib/speakerLabels.ts` and the SQL in `db::transcript`.
pub fn key_parts(key: &str) -> (String, Option<String>) {
    if let Some(tag) = key.strip_prefix("them:") {
        return ("them".to_string(), Some(tag.to_string()));
    }
    if let Some(tag) = key.strip_prefix("manual_") {
        return (key.to_string(), Some(tag.to_string()));
    }
    let tag = key.strip_prefix("speaker_").filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).and_then(|n| n.parse::<u64>().ok()).map(|n| format!("S{}", n + 1));
    (key.to_string(), tag)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// You and Them.
    Fixed,
    /// Everyone in a room whose voices are not told apart.
    Room,
    /// A voice in the room.
    Diarization,
    /// A voice behind Them.
    RemoteTag,
}

impl Source {
    /// As it is saved and sent.
    pub fn name(self) -> &'static str {
        match self {
            Self::Fixed => "fixed",
            Self::Room => "room",
            Self::Diarization => "diarization",
            Self::RemoteTag => "remote_tag",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchBand {
    High,
    /// The user said yes to "John?".
    Confirmed,
}

/// The name shown came from the person's voice.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Match {
    #[serde(flatten)]
    pub person: LivePersonRef,
    pub band: MatchBand,
    /// What the speaker was called before.
    pub placeholder: String,
    pub placeholder_color: String,
}

/// What speaker memory says about a voice.
#[derive(Debug, Clone, PartialEq)]
pub enum Hint {
    /// Surely this person.
    High(LivePersonRef),
    /// "John?"
    Mid(LivePersonRef),
    /// The offer ended.
    None,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Person {
    pub key: String,
    pub name: String,
    pub source: Source,
    pub color: String,
    /// The user gave the name.
    pub typed: bool,
    pub matched: Option<Match>,
    pub suggestion: Option<LivePersonRef>,
    /// All their lines are this person's: hidden, not forgotten.
    pub joined_into: Option<String>,
}

const YOU_COLOR: &str = "#22c55e";
const THEM_COLOR: &str = "#f97316";
const ROOM_COLOR: &str = "#a855f7";
/// Voices in the room, in the order they appear. As in `speakerColors.ts`.
const VOICE_COLORS: [&str; 8] =
    ["#f97316", "#22c55e", "#3b82f6", "#eab308", "#ec4899", "#14b8a6", "#ef4444", "#6366f1"];
/// People behind a call, by the number of their tag. As in `speakerColors.ts`.
const REMOTE_COLORS: [&str; 8] =
    ["#f2a46b", "#86b7dc", "#d8b46a", "#c39be0", "#e3909f", "#7fc4b8", "#d79c80", "#9ea9e6"];

#[derive(Default)]
pub struct People {
    /// In the order they appeared.
    people: Vec<Person>,
    /// The new voice the user is asked about.
    asking: Option<String>,
}

impl People {
    pub fn all(&self) -> &[Person] {
        &self.people
    }

    pub fn get(&self, key: &str) -> Option<&Person> {
        self.people.iter().find(|person| person.key == key)
    }

    fn get_mut(&mut self, key: &str) -> Option<&mut Person> {
        self.people.iter_mut().find(|person| person.key == key)
    }

    /// The highest number a voice of the meeting has: "S3" is 3.
    pub fn voices(&self) -> usize {
        self.people.iter().filter_map(|person| key_parts(&person.key).1?.strip_prefix('S')?.parse().ok()).max().unwrap_or(0)
    }

    pub fn asking(&self) -> Option<&str> {
        self.asking.as_deref()
    }

    pub fn stop_asking(&mut self) {
        self.asking = None;
    }

    fn answered(&mut self, key: &str) {
        if self.asking.as_deref() == Some(key) {
            self.asking = None;
        }
    }

    /// Make sure the person of a heard voice is there. A new voice in the room
    /// is asked about.
    pub fn meet(&mut self, key: &str) {
        if self.get(key).is_some() {
            return;
        }
        // Saved in English; the screens show the names in the user's language.
        let (name, source, color) = match key {
            "you" => ("You".to_string(), Source::Fixed, YOU_COLOR),
            "them" => ("Them".to_string(), Source::Fixed, THEM_COLOR),
            "room" => ("Room".to_string(), Source::Room, ROOM_COLOR),
            _ => {
                let (_, tag) = key_parts(key);
                let number = tag.as_deref().and_then(|tag| tag.strip_prefix('S')).and_then(|n| n.parse::<usize>().ok());
                let name = match number {
                    Some(number) => format!("Speaker {number}"),
                    None => tag.unwrap_or_else(|| key.to_string()),
                };
                if key.starts_with("them:") {
                    let color = REMOTE_COLORS[number.unwrap_or(1).saturating_sub(1) % REMOTE_COLORS.len()];
                    (name, Source::RemoteTag, color)
                } else {
                    let before = self.people.iter().filter(|person| person.source != Source::RemoteTag).count();
                    (name, Source::Diarization, VOICE_COLORS[before % VOICE_COLORS.len()])
                }
            }
        };
        self.add(key.to_string(), name, source, color.to_string(), false);
        if source == Source::Diarization {
            self.asking = Some(key.to_string());
        }
    }

    /// Add a person the user made, called `name`; their key. `remote`: behind
    /// a call, not in the room.
    pub fn make(&mut self, name: &str, remote: bool) -> String {
        // Recognizers give "S<number>", so an "X" tag is never theirs.
        let made = |person: &Person| key_parts(&person.key).1?.strip_prefix('X')?.parse::<u32>().ok();
        let number = self.people.iter().filter_map(made).max().unwrap_or(0) + 1;
        let (key, source, palette) = if remote {
            (format!("them:X{number}"), Source::RemoteTag, REMOTE_COLORS)
        } else {
            (format!("manual_X{number}"), Source::Diarization, VOICE_COLORS)
        };
        let free = palette.iter().find(|color| self.people.iter().all(|person| !person.color.eq_ignore_ascii_case(color)));
        let color = free.unwrap_or(&palette[self.people.len() % palette.len()]).to_string();
        self.add(key.clone(), name.to_string(), source, color, true);
        key
    }

    fn add(&mut self, key: String, name: String, source: Source, color: String, typed: bool) {
        self.people.push(Person { key, name, source, color, typed, matched: None, suggestion: None, joined_into: None });
    }

    /// The user's own name for someone. False when nobody has this key.
    pub fn rename(&mut self, key: &str, name: &str) -> bool {
        let Some(person) = self.get_mut(key) else { return false };
        person.name = name.to_string();
        person.typed = true;
        person.suggestion = None;
        if let Some(matched) = person.matched.take() {
            person.color = matched.placeholder_color;
        }
        self.answered(key);
        true
    }

    pub fn hint(&mut self, key: &str, hint: Hint) {
        if key.starts_with("them:") {
            self.meet(key);
        }
        let Some(person) = self.get_mut(key) else { return };
        let confirmed = person.matched.as_ref().is_some_and(|matched| matched.band == MatchBand::Confirmed);
        if person.typed || confirmed {
            return;
        }
        match hint {
            Hint::High(who) => {
                person.show_match(who, MatchBand::High);
                self.answered(key);
            }
            // A name is never replaced by a question.
            Hint::Mid(_) if person.matched.is_some() => {}
            Hint::Mid(who) => person.suggestion = Some(who),
            Hint::None => person.suggestion = None,
        }
    }

    /// Yes to "John?"; the person's id.
    pub fn confirm(&mut self, key: &str) -> Option<String> {
        let person = self.get_mut(key)?;
        let who = person.suggestion.take()?;
        let id = who.id.clone();
        person.show_match(who, MatchBand::Confirmed);
        self.answered(key);
        Some(id)
    }

    /// No to "John?"; the person's id.
    pub fn reject(&mut self, key: &str) -> Option<String> {
        self.get_mut(key)?.suggestion.take().map(|who| who.id)
    }

    /// Hide someone whose lines all went to `into`, or show them again.
    pub fn set_joined(&mut self, key: &str, into: Option<String>) {
        if into.is_some() {
            self.answered(key);
        }
        if let Some(person) = self.get_mut(key) {
            person.joined_into = into;
        }
    }
}

impl Person {
    /// Go by the name and colour of `who`, remembering the own ones.
    fn show_match(&mut self, who: LivePersonRef, band: MatchBand) {
        let (placeholder, placeholder_color) = match self.matched.take() {
            Some(earlier) => (earlier.placeholder, earlier.placeholder_color),
            None => (std::mem::take(&mut self.name), std::mem::take(&mut self.color)),
        };
        self.name = who.name.clone();
        self.color = who.color.clone();
        self.suggestion = None;
        self.matched = Some(Match { person: who, band, placeholder, placeholder_color });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(id: &str, name: &str, color: &str) -> LivePersonRef {
        LivePersonRef { id: id.into(), name: name.into(), color: color.into(), is_self: false }
    }

    fn alice() -> LivePersonRef {
        person("p-alice", "Alice", "#112233")
    }

    fn bob() -> LivePersonRef {
        person("p-bob", "Bob", "#445566")
    }

    const S2: &str = "them:S2";

    /// One remote speaker.
    fn people() -> People {
        let mut people = People::default();
        people.meet(S2);
        people
    }

    fn name(people: &People) -> &str {
        &people.get(S2).unwrap().name
    }

    #[test]
    fn a_heard_voice_becomes_a_person_once() {
        let mut people = People::default();
        for key in ["you", "them", S2, "you", S2] {
            people.meet(key);
        }
        let seen: Vec<_> = people.all().iter().map(|p| (p.key.as_str(), p.name.as_str(), p.source)).collect();
        assert_eq!(
            seen,
            [("you", "You", Source::Fixed), ("them", "Them", Source::Fixed), (S2, "Speaker 2", Source::RemoteTag)]
        );
        // Nobody is asked about people behind a call.
        assert_eq!(people.asking(), None);
    }

    #[test]
    fn a_new_voice_in_the_room_is_asked_about() {
        let mut people = People::default();
        people.meet("speaker_0");
        people.meet("speaker_1");
        assert_eq!(people.asking(), Some("speaker_1"));
        assert_eq!(people.get("speaker_1").unwrap().name, "Speaker 2");
        assert_ne!(people.all()[0].color, people.all()[1].color);
        people.rename("speaker_0", "Erin");
        assert_eq!(people.asking(), Some("speaker_1"));
        people.rename("speaker_1", "Dana");
        assert_eq!(people.asking(), None);
        people.meet("speaker_2");
        people.stop_asking();
        assert_eq!(people.asking(), None);
        people.meet("room");
        assert_eq!(people.get("room").map(|p| (p.name.as_str(), p.source)), Some(("Room", Source::Room)));
        assert_eq!(people.asking(), None);
    }

    #[test]
    fn a_person_the_user_makes_has_a_tag_no_recognizer_gives_and_a_colour_of_their_own() {
        let mut people = people();
        let key = people.make("Dana", true);
        assert_eq!(key, "them:X1");
        let dana = people.get(&key).unwrap();
        assert_eq!((dana.name.as_str(), dana.source, dana.typed), ("Dana", Source::RemoteTag, true));
        assert_ne!(dana.color, people.get(S2).unwrap().color);
        assert_eq!(people.make("Sam", true), "them:X2");
        assert_eq!(people.make("Kim", false), "manual_X3");
        assert_eq!(people.get("manual_X3").unwrap().source, Source::Diarization);
        assert_eq!(people.asking(), None);
    }

    #[test]
    fn a_sure_match_names_the_speaker_and_remembers_what_it_replaced() {
        let mut people = people();
        let before = people.get(S2).unwrap().clone();
        people.hint(S2, Hint::High(alice()));
        let speaker = people.get(S2).unwrap();
        assert_eq!((speaker.name.as_str(), speaker.color.as_str(), speaker.typed), ("Alice", "#112233", false));
        // Another person later: still the same name before.
        people.hint(S2, Hint::High(bob()));
        assert_eq!(name(&people), "Bob");
        let matched = people.get(S2).unwrap().matched.clone().unwrap();
        assert_eq!((matched.placeholder, matched.placeholder_color), (before.name, before.color));
        // The end of an offer keeps a name that is shown.
        people.hint(S2, Hint::None);
        assert_eq!(name(&people), "Bob");
    }

    #[test]
    fn a_match_adds_a_remote_speaker_not_heard_yet_and_answers_the_question() {
        let mut people = People::default();
        people.hint("them:S3", Hint::High(alice()));
        assert_eq!(people.get("them:S3").unwrap().name, "Alice");
        people.hint("speaker_4", Hint::High(alice()));
        assert!(people.get("speaker_4").is_none());

        people.meet("speaker_0");
        people.hint("speaker_0", Hint::Mid(alice()));
        assert_eq!(people.asking(), Some("speaker_0"));
        people.hint("speaker_0", Hint::High(alice()));
        assert_eq!(people.asking(), None);
    }

    #[test]
    fn a_typed_name_wins_over_every_match_and_gives_the_colour_back() {
        let mut people = people();
        let color = people.get(S2).unwrap().color.clone();
        people.hint(S2, Hint::High(alice()));
        assert!(people.rename(S2, "Alicia"));
        people.hint(S2, Hint::High(bob()));
        people.hint(S2, Hint::Mid(bob()));
        let speaker = people.get(S2).unwrap();
        assert_eq!((speaker.name.as_str(), &speaker.color, speaker.typed), ("Alicia", &color, true));
        assert!(speaker.matched.is_none() && speaker.suggestion.is_none());
        assert!(!people.rename("them:S9", "Nobody"));
    }

    #[test]
    fn a_fair_match_only_asks() {
        let mut people = people();
        people.hint(S2, Hint::Mid(alice()));
        assert_eq!(name(&people), "Speaker 2");
        assert_eq!(people.get(S2).unwrap().suggestion, Some(alice()));
        people.hint(S2, Hint::None);
        assert_eq!(people.get(S2).unwrap().suggestion, None);
        // A sure match replaces the question, and no question replaces a name.
        people.hint(S2, Hint::Mid(bob()));
        people.hint(S2, Hint::High(alice()));
        people.hint(S2, Hint::Mid(bob()));
        assert_eq!((name(&people), &people.get(S2).unwrap().suggestion), ("Alice", &None));
    }

    #[test]
    fn yes_names_the_speaker_for_good_and_no_only_clears_the_question() {
        let mut people = people();
        assert_eq!((people.confirm(S2), people.reject(S2)), (None, None));
        people.hint(S2, Hint::Mid(alice()));
        assert_eq!(people.reject(S2).as_deref(), Some("p-alice"));
        assert_eq!((name(&people), &people.get(S2).unwrap().suggestion), ("Speaker 2", &None));

        people.hint(S2, Hint::Mid(alice()));
        assert_eq!(people.confirm(S2).as_deref(), Some("p-alice"));
        people.hint(S2, Hint::High(bob()));
        people.hint(S2, Hint::None);
        assert_eq!(name(&people), "Alice");
        let matched = people.get(S2).unwrap().matched.clone().unwrap();
        assert_eq!((matched.band, matched.placeholder.as_str()), (MatchBand::Confirmed, "Speaker 2"));
    }
}
