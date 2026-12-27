//! The running meeting's transcript: its lines and who said them. Plain data
//! and rules: nothing here knows about the windows, the audio or the database.
//!
//! A line keeps the voice the recognizer gave it. Who it is shown as follows
//! from what the user said: a correction of this one line, then the joins ("all
//! lines of Speaker 2 are Alice"), also for lines still to come. Taking either
//! back needs nothing but forgetting it.

pub mod lines;
pub mod live;
pub mod people;
pub mod saving;

use std::collections::{HashMap, HashSet};

use crate::pipeline::side::Party;

use lines::{Line, Lines, Touched};
use people::{People, Voice, PENDING};

/// Where the meeting is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// You and Them are apart; the tags tell the people behind Them apart.
    Online,
    /// One microphone hears the whole room; your own side is not transcribed.
    /// `voices`: they are told apart.
    Room { voices: bool },
}

/// A line as a side heard it.
#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    pub id: String,
    pub text: String,
    pub party: Party,
    pub speaker_id: Option<String>,
    pub speaker_tag: Option<String>,
    pub timestamp_ms: u64,
    pub is_final: bool,
    pub confidence: f32,
}

/// What someone has said so far, final words only.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub lines: u64,
    pub words: u64,
    /// Epoch ms; 0 before the first words.
    pub last_spoke_ms: u64,
}

pub struct Transcript {
    place: Place,
    lines: Lines,
    people: People,
    /// Lines the user gave to a person, by line id. A line may still be to come.
    given: HashMap<String, String>,
    /// People all of whose lines are another's, by key.
    joins: HashMap<String, String>,
}

impl Transcript {
    pub fn new(place: Place) -> Self {
        let mut people = People::default();
        match place {
            Place::Online => ["you", "them"].iter().for_each(|key| people.meet(key)),
            Place::Room { voices: false } => people.meet("room"),
            // They come as they are heard.
            Place::Room { voices: true } => {}
        }
        Self { place, lines: Lines::default(), people, given: HashMap::new(), joins: HashMap::new() }
    }

    pub fn lines(&self) -> &[Line] {
        self.lines.all()
    }

    pub fn people(&self) -> &People {
        &self.people
    }

    /// For names and matches; who has which line is changed here.
    pub fn people_mut(&mut self) -> &mut People {
        &mut self.people
    }

    /// The speech engine changed, and with it whether voices are told apart.
    pub fn set_voices(&mut self, told_apart: bool) {
        if let Place::Room { voices } = &mut self.place {
            *voices = told_apart;
            if !told_apart {
                self.people.meet("room");
            }
        }
    }

    /// Speaker detection found a new voice in the room. On a call the lines'
    /// tags tell who is there.
    pub fn new_voice(&mut self, key: &str) {
        if self.place != Place::Online {
            self.people.meet(key);
        }
    }

    pub fn hear(&mut self, heard: Heard, now_ms: u64) -> Touched {
        let tag = heard.speaker_tag.as_deref();
        let voice = match (self.place, heard.party) {
            (Place::Online, Party::You) => Voice::new("you", None),
            (Place::Online, Party::Them) => Voice::new("them", tag),
            // The room's microphone hears the user too.
            (Place::Room { .. }, Party::You) => return Touched::default(),
            (Place::Room { voices }, Party::Them) => match heard.speaker_id.as_deref() {
                Some(id) => Voice::new(id, tag),
                None if voices => Voice::new(PENDING, None),
                None => Voice::new("room", None),
            },
        };
        let withdrawn = !heard.is_final && heard.text.is_empty();
        if voice.id != PENDING && !withdrawn {
            self.people.meet(&voice.key());
        }
        let touched = self.lines.hear(
            Line {
                id: heard.id,
                text: heard.text,
                party: heard.party,
                voice,
                timestamp_ms: heard.timestamp_ms,
                is_final: heard.is_final,
                confidence: heard.confidence,
                pending_text: None,
                spoke_ms: 0,
            },
            now_ms,
        );
        self.mark_joined();
        touched
    }

    pub fn drop_stale(&mut self, now_ms: u64) -> Touched {
        self.lines.drop_stale(now_ms)
    }

    pub fn commit_open(&mut self, party: Party) -> Touched {
        self.lines.commit_open(party)
    }

    /// Who a line is shown as.
    pub fn voice_of(&self, line: &Line) -> Voice {
        let heard = line.voice.key();
        let shown = self.joined(self.given.get(&line.id).unwrap_or(&heard));
        if shown == heard {
            line.voice.clone()
        } else {
            Voice::of(shown)
        }
    }

    /// `key` and everyone the joins lead it to, one after the other. They never
    /// go round in a circle: [`join`](Self::join) refuses that.
    fn way<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> {
        std::iter::successors(Some(key), |key| self.joins.get(*key).map(String::as_str))
    }

    /// Who `key` is after the joins.
    fn joined<'a>(&'a self, key: &'a str) -> &'a str {
        self.way(key).last().unwrap_or(key)
    }

    /// Give these lines, and only these, to a person.
    pub fn give(&mut self, ids: &[String], key: &str) -> Touched {
        if self.people.get(key).is_none() {
            return Touched::default();
        }
        self.reassign(|this| {
            for id in ids {
                let heard = this.lines.all().iter().find(|line| line.id == *id).map(|line| line.voice.key());
                // Whom it would be shown as anyway is no correction.
                if heard.is_some_and(|heard| this.joined(&heard) == key) {
                    this.given.remove(id);
                } else {
                    this.given.insert(id.clone(), key.to_string());
                }
            }
        })
    }

    /// Give these lines to someone new, called `name`.
    pub fn give_to_new(&mut self, ids: &[String], name: &str) -> Touched {
        let key = self.people.make(name, self.place == Place::Online);
        self.give(ids, &key)
    }

    /// Take back what [`give`](Self::give) did to these lines.
    pub fn take_back(&mut self, ids: &[String]) -> Touched {
        self.reassign(|this| {
            for id in ids {
                this.given.remove(id);
            }
        })
    }

    /// All lines of `from`, also later ones, are `into`'s. Refused when that
    /// goes round in a circle.
    pub fn join(&mut self, from: &str, into: &str) -> Touched {
        let known = [from, into].iter().all(|key| self.people.get(key).is_some());
        if !known || self.way(into).any(|key| key == from) {
            return Touched::default();
        }
        self.reassign(|this| {
            this.joins.insert(from.to_string(), into.to_string());
        })
    }

    pub fn undo_join(&mut self, from: &str) -> Touched {
        if !self.joins.contains_key(from) {
            return Touched::default();
        }
        self.reassign(|this| {
            this.joins.remove(from);
            this.people.set_joined(from, None);
        })
    }

    /// The recognizer numbers the speakers anew: a later "Speaker 2" is someone
    /// else. The lines stay with whom they are shown as, no join catches new ones.
    pub fn restart_numbering(&mut self) -> Touched {
        let mut given: HashMap<String, String> =
            self.given.iter().map(|(id, key)| (id.clone(), self.joined(key).to_string())).collect();
        for line in self.lines.all() {
            let shown = self.voice_of(line);
            if shown != line.voice {
                given.insert(line.id.clone(), shown.key());
            }
        }
        self.reassign(|this| {
            this.given = given;
            this.joins.clear();
        })
    }

    /// Make a change to who has which line; the lines it moved.
    fn reassign(&mut self, change: impl FnOnce(&mut Self)) -> Touched {
        let shown = |this: &Self| -> Vec<(Voice, bool)> {
            this.lines.all().iter().map(|line| (this.voice_of(line), this.given.contains_key(&line.id))).collect()
        };
        let before = shown(self);
        change(self);
        self.mark_joined();
        let moved = self.lines.all().iter().zip(before.iter().zip(shown(self)));
        let changed = moved.filter(|(_, (before, now))| *before != now).map(|(line, _)| line.id.clone()).collect();
        Touched { changed, removed: Vec::new() }
    }

    /// Hide the people whose lines all go to another. Someone joined before a
    /// [new numbering](Self::restart_numbering) stays hidden until a line is theirs again.
    fn mark_joined(&mut self) {
        let hidden = self.people.all().iter().any(|person| person.joined_into.is_some());
        if self.joins.is_empty() && !hidden {
            return;
        }
        let shown: HashSet<String> = self.lines.all().iter().map(|line| self.voice_of(line).key()).collect();
        let marks: Vec<(String, Option<String>)> = self
            .people
            .all()
            .iter()
            .filter_map(|person| {
                let into = match self.joins.get(&person.key) {
                    Some(into) => Some(into.clone()),
                    None if shown.contains(&person.key) => None,
                    None => person.joined_into.clone(),
                };
                (into != person.joined_into).then(|| (person.key.clone(), into))
            })
            .collect();
        for (key, into) in marks {
            self.people.set_joined(&key, into);
        }
    }

    /// The person the user gave this line to.
    pub fn given_to(&self, id: &str) -> Option<&str> {
        self.given.get(id).map(String::as_str)
    }

    /// `(from, into)`, by key.
    pub fn joins(&self) -> impl Iterator<Item = (&str, &str)> {
        self.joins.iter().map(|(from, into)| (from.as_str(), into.as_str()))
    }

    /// The lines whose speaker is the user's choice, not the recognizer's.
    pub fn by_hand(&self) -> HashSet<String> {
        let joined = self.lines.all().iter().filter(|line| self.voice_of(line) != line.voice);
        self.given.keys().cloned().chain(joined.map(|line| line.id.clone())).collect()
    }

    /// By key. Behind a call everyone counts for Them.
    pub fn stats(&self) -> HashMap<String, Stats> {
        let mut stats: HashMap<String, Stats> = HashMap::new();
        for line in self.lines.all().iter().filter(|line| line.is_final && line.voice.id != PENDING) {
            let said = stats.entry(self.voice_of(line).id).or_default();
            said.lines += 1;
            said.words += line.text.split_whitespace().count() as u64;
            said.last_spoke_ms = said.last_spoke_ms.max(line.spoke_ms);
        }
        stats
    }
}

#[cfg(test)]
mod tests;
