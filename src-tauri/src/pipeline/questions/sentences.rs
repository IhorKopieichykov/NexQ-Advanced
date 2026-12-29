//! Sentences of the turns, each handed on once and as soon as it is whole, while
//! the speaker is still talking. The rules:
//! - a sentence is ready when words follow it. Its own "?" or period is not
//!   enough: the recognizer also puts one where the text only ends so far;
//! - from a recognizer that tells which part of the text is confirmed, only that
//!   part counts until the turn ends: the rest may read differently in a moment;
//! - the turn's end (also an eager one) makes its last sentence ready;
//! - a sent sentence the recognizer rewrites is followed word by word: it isn't
//!   sent again, [`SentenceTracker::latest`] gives its newest text, and
//!   [`SentenceEvent::Grown`] tells when words were added to it,
//!   [`SentenceEvent::Revised`] any other change.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ops::Range;

use crate::pipeline::side::turns::{TurnEvent, TurnKind};
use crate::pipeline::side::Party;

use super::align::align;
use crate::sentence_split::split;

/// Words added to a sent sentence that make it worth another look.
const GROWN_BY: usize = 2;

/// How many sent sentences stay available to [`SentenceTracker::latest`].
const KEPT: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sentence {
    /// Unique within its tracker.
    pub id: u64,
    pub party: Party,
    pub turn_id: u64,
    pub text: String,
    /// Where `text` is in the turn's text, in bytes.
    pub span: Range<usize>,
    /// Epoch ms.
    pub turn_start_ms: u64,
    /// Epoch ms.
    pub ready_at_ms: u64,
    /// When its speech ended (epoch ms). Only known for the last sentence of a
    /// turn whose provider tells it.
    pub spoken_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SentenceEvent {
    /// A new sentence to analyse.
    Ready(Sentence),
    /// A sent sentence, now noticeably longer; the same `id`.
    Grown(Sentence),
    /// A sent sentence whose text changed less than that; the same `id`.
    Revised(Sentence),
}

struct Word {
    /// Lowercase, without punctuation.
    norm: String,
    /// The sent sentence the word belongs to.
    owner: Option<u64>,
}

/// Follows the turns of a meeting, both sides'.
#[derive(Default)]
pub struct SentenceTracker {
    /// The words of each open turn's latest text.
    turns: HashMap<u64, Vec<Word>>,
    sent: VecDeque<Sentence>,
    last_id: u64,
}

impl SentenceTracker {
    /// What `event` means for the sentences, in order. Often nothing.
    pub fn apply(&mut self, event: &TurnEvent, now_ms: u64) -> Vec<SentenceEvent> {
        let ended = event.kind == TurnKind::Ended;
        let finished = ended || event.kind == TurnKind::EagerEnd;
        let mut spans = split(&event.text);
        let last = spans.last().cloned();
        let confirmed = event.confirmed.filter(|_| !finished);
        if let Some(confirmed) = confirmed {
            spans.retain(|span| span.end <= confirmed && last.as_ref() != Some(span));
        }
        let mut words = Vec::new();
        // Each sentence with its words' place in `words`.
        let mut sentences = Vec::new();
        for span in spans {
            let first = words.len();
            words.extend(normalized(&event.text[span.clone()]).map(|norm| Word { norm, owner: None }));
            // Punctuation alone is not a sentence.
            if words.len() > first {
                sentences.push((span, first..words.len()));
            }
        }

        let previous = self.turns.remove(&event.turn_id).unwrap_or_default();
        if words.is_empty() || confirmed.is_some() && words.len() < previous.len() {
            // An update without words says nothing about what was heard before, nor
            // does a confirmed part that doesn't reach as far as what was sent.
            if !ended {
                self.turns.insert(event.turn_id, previous);
            }
            return Vec::new();
        }
        let kept = carry_owners(&previous, &mut words);

        let mut events = self.follow(&event.text, &sentences, &mut words, &kept);

        for (span, range) in &sentences {
            if words[range.clone()].iter().any(|word| word.owner.is_some()) {
                continue;
            }
            let followed = last.as_ref() != Some(span);
            if !(finished || followed) {
                break;
            }
            self.last_id += 1;
            let sentence = Sentence {
                id: self.last_id,
                party: event.party,
                turn_id: event.turn_id,
                text: event.text[span.clone()].to_string(),
                span: span.clone(),
                turn_start_ms: event.start_ms,
                ready_at_ms: now_ms,
                spoken_ms: event.end_ms.filter(|_| !followed),
            };
            set_owner(&mut words[range.clone()], sentence.id);
            self.remember(sentence.clone());
            events.push(SentenceEvent::Ready(sentence));
        }

        if !ended {
            self.turns.insert(event.turn_id, words);
        }
        events
    }

    /// The end of the turn's text that is not a sentence yet: it waits for the
    /// words after it. Ask after `apply` with the same event.
    pub fn waiting<'a>(&self, event: &'a TurnEvent) -> Option<&'a str> {
        let last = &event.text[split(&event.text).pop()?];
        let words = self.turns.get(&event.turn_id)?;
        let count = normalized(last).count();
        let open = words.len() >= count && words[words.len() - count..].iter().all(|word| word.owner.is_none());
        (count > 0 && open).then_some(last)
    }

    /// The newest version of a sent sentence.
    pub fn latest(&self, id: u64) -> Option<&Sentence> {
        self.sent.iter().rev().find(|sentence| sentence.id == id)
    }

    /// Bring the sent sentences of a turn up to date with its new text.
    fn follow(
        &mut self,
        text: &str,
        sentences: &[(Range<usize>, Range<usize>)],
        words: &mut [Word],
        kept: &[bool],
    ) -> Vec<SentenceEvent> {
        // The sentences of the new text that each sent one is now in. One that
        // holds several sent sentences counts for the latest of them.
        let mut owned: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
        for (index, (_, range)) in sentences.iter().enumerate() {
            if let Some(id) = words[range.clone()].iter().filter_map(|word| word.owner).max() {
                owned.entry(id).or_default().push(index);
            }
        }

        let mut events = Vec::new();
        for (id, indices) in owned {
            let (first, last) = (&sentences[indices[0]], &sentences[indices[indices.len() - 1]]);
            let span = first.0.start..last.0.end;
            let range = first.1.start..last.1.end;
            let added = words[range.clone()].iter().filter(|word| word.owner.is_none()).count();
            let recognized = range.clone().filter(|&i| kept[i] && words[i].owner == Some(id)).count();
            set_owner(&mut words[range], id);

            let Some(sentence) = self.sent.iter_mut().rev().find(|sentence| sentence.id == id) else {
                continue;
            };
            // Rewritten beyond recognition: the text that was sent stands.
            if recognized * 2 < normalized(&sentence.text).count() {
                if sentence.text != text[span.clone()] {
                    log::debug!(
                        "Sentence {id} was rewritten beyond recognition, the sent text stands | \"{}\" -> \"{}\"",
                        sentence.text,
                        &text[span],
                    );
                }
                continue;
            }
            let changed = sentence.text != text[span.clone()];
            sentence.text = text[span.clone()].to_string();
            sentence.span = span;
            if added >= GROWN_BY {
                events.push(SentenceEvent::Grown(sentence.clone()));
            } else if changed {
                events.push(SentenceEvent::Revised(sentence.clone()));
            }
        }
        events
    }

    fn remember(&mut self, sentence: Sentence) {
        if self.sent.len() == KEPT {
            self.sent.pop_front();
        }
        self.sent.push_back(sentence);
    }
}

/// Whether `new` says noticeably more than `old`: words were added, not only
/// rewritten, joined or punctuated.
pub(super) fn went_on(old: &str, new: &str) -> bool {
    let (old, new): (Vec<String>, Vec<String>) = (normalized(old).collect(), normalized(new).collect());
    let old: Vec<&str> = old.iter().map(String::as_str).collect();
    let new: Vec<&str> = new.iter().map(String::as_str).collect();
    align(&old, &new).iter().filter(|origin| origin.is_none()).count() >= GROWN_BY
}

pub(super) fn normalized(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '\'' | '’' | 'ʼ')))
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
}

/// Give each new word the owner of the word it came from; returns which of them
/// are unchanged.
fn carry_owners(previous: &[Word], words: &mut [Word]) -> Vec<bool> {
    let old: Vec<&str> = previous.iter().map(|word| word.norm.as_str()).collect();
    let new: Vec<&str> = words.iter().map(|word| word.norm.as_str()).collect();
    let origin = align(&old, &new);
    let mut kept = Vec::with_capacity(words.len());
    for (word, from) in words.iter_mut().zip(origin) {
        let from = from.map(|i| &previous[i]);
        word.owner = from.and_then(|old| old.owner);
        kept.push(from.is_some_and(|old| old.norm == word.norm));
    }
    kept
}

fn set_owner(words: &mut [Word], id: u64) {
    for word in words {
        word.owner = Some(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TurnKind::*;

    fn event(turn_id: u64, kind: TurnKind, text: &str) -> TurnEvent {
        TurnEvent {
            party: Party::Them,
            turn_id,
            kind,
            text: text.into(),
            start_ms: 100,
            end_ms: None,
            confirmed: None,
        }
    }

    /// Each event as ("ready" | "grown" | "revised", id, text).
    fn seen(events: Vec<SentenceEvent>) -> Vec<(&'static str, u64, String)> {
        events
            .into_iter()
            .map(|event| match event {
                SentenceEvent::Ready(s) => ("ready", s.id, s.text),
                SentenceEvent::Grown(s) => ("grown", s.id, s.text),
                SentenceEvent::Revised(s) => ("revised", s.id, s.text),
            })
            .collect()
    }

    fn ready(id: u64, text: &str) -> (&'static str, u64, String) {
        ("ready", id, text.into())
    }

    fn apply(tracker: &mut SentenceTracker, kind: TurnKind, text: &str) -> Vec<(&'static str, u64, String)> {
        seen(tracker.apply(&event(1, kind, text), 500))
    }

    fn text_of(tracker: &SentenceTracker, id: u64) -> &str {
        &tracker.latest(id).unwrap().text
    }

    #[test]
    fn a_sentence_went_on_when_two_words_were_added() {
        for (old, new) in [
            ("16.", "16. Чому ви зараз шукаєте нову роботу?"),
            ("Can you explain", "Can you explain how you implemented authentication?"),
            ("What about your experience", "What about your experience with PostgreSQL and database optimization?"),
        ] {
            assert!(went_on(old, new), "{new}");
        }
        for (old, new) in [
            ("eight.", "Eight."),
            ("At Soft Blues?", "At SoftBlues?"),
            ("At SoftBlues?", "At Soft Blues?"),
            ("How did you optimize it.", "How did you optimize it?"),
            ("16 Чому ви зараз шукаєте нову роботу?", "16. Чому ви зараз шукаєте нову роботу?"),
            ("Why?", "Why Rust?"),
        ] {
            assert!(!went_on(old, new), "{new}");
        }
    }

    #[test]
    fn a_sentence_is_ready_when_words_follow_it() {
        let mut tracker = SentenceTracker::default();
        assert_eq!(apply(&mut tracker, Updated, "We have two services."), []);
        assert_eq!(
            apply(&mut tracker, Updated, "We have two services. How do they talk?"),
            [ready(1, "We have two services.")]
        );
        assert_eq!(
            apply(&mut tracker, Updated, "We have two services. How do they talk? And"),
            [ready(2, "How do they talk?")]
        );
    }

    #[test]
    fn a_followed_sentence_waits_until_the_recognizer_confirms_it() {
        let mut tracker = SentenceTracker::default();
        let text = "Tell me how you store. Data between";
        let mut updated = |confirmed| seen(tracker.apply(&TurnEvent { confirmed: Some(confirmed), ..event(1, Updated, text) }, 500));
        assert_eq!(updated(0), []);
        assert_eq!(updated("Tell me how you store.".len()), [ready(1, "Tell me how you store.")]);
    }

    #[test]
    fn unconfirmed_text_does_not_touch_a_sent_sentence() {
        let mut tracker = SentenceTracker::default();
        let mut hear = |kind, confirmed, text: &str| seen(tracker.apply(&TurnEvent { confirmed: Some(confirmed), ..event(1, kind, text) }, 500));
        assert_eq!(hear(EagerEnd, 0, "Move the window."), [ready(1, "Move the window.")]);
        assert_eq!(hear(Resumed, 0, "Move the window."), []);
        assert_eq!(hear(Updated, 0, "move the window it moves what"), []);
        assert_eq!(hear(Updated, "Move the window. It moves.".len(), "Move the window. It moves. What"), [ready(2, "It moves.")]);
        assert_eq!(hear(Ended, "Move the window. It moves.".len(), "Move the window. It moves. What else?"), [ready(3, "What else?")]);
    }

    #[test]
    fn the_last_sentence_waits_for_the_words_after_it() {
        let mut tracker = SentenceTracker::default();
        let mut waiting = |kind, text: &str| {
            let event = event(1, kind, text);
            tracker.apply(&event, 500);
            tracker.waiting(&event).map(str::to_string)
        };
        assert_eq!(waiting(Updated, "We have two services. How do they"), Some("How do they".into()));
        assert_eq!(waiting(Updated, "We have two services. How do they talk? And"), Some("And".into()));
        assert_eq!(waiting(Ended, "We have two services. How do they talk? And"), None);
    }

    #[test]
    fn a_question_mark_put_too_early_sends_nothing() {
        let mut tracker = SentenceTracker::default();
        assert_eq!(apply(&mut tracker, Updated, "And how would you prevent?"), []);
        assert_eq!(apply(&mut tracker, Updated, "And how would you prevent duplicate payments?"), []);
        assert_eq!(
            apply(&mut tracker, Ended, "And how would you prevent duplicate payments?"),
            [ready(1, "And how would you prevent duplicate payments?")]
        );
    }

    #[test]
    fn the_end_of_a_turn_makes_the_rest_ready() {
        for kind in [EagerEnd, Ended] {
            let mut tracker = SentenceTracker::default();
            assert_eq!(apply(&mut tracker, Updated, "tell me about caching"), []);
            assert_eq!(
                apply(&mut tracker, kind, "tell me about caching"),
                [ready(1, "tell me about caching")]
            );
        }
    }

    #[test]
    fn a_rewritten_sentence_is_not_sent_again() {
        let mut tracker = SentenceTracker::default();
        apply(&mut tracker, Updated, "Where do you keep date? And");
        assert_eq!(
            apply(&mut tracker, Updated, "Where do you keep data, and"),
            [("revised", 1, "Where do you keep data, and".into())]
        );
        assert_eq!(
            apply(&mut tracker, Ended, "Where do you keep data?"),
            [("revised", 1, "Where do you keep data?".into())]
        );
        assert_eq!(text_of(&tracker, 1), "Where do you keep data?");
    }

    #[test]
    fn a_sentence_that_went_on_grows_under_the_same_id() {
        let mut tracker = SentenceTracker::default();
        assert_eq!(
            apply(&mut tracker, Updated, "Как вы храните. Да"),
            [ready(1, "Как вы храните.")]
        );
        assert_eq!(
            apply(&mut tracker, Updated, "Как вы храните данные между сервисами?"),
            [("grown", 1, "Как вы храните данные между сервисами?".into())]
        );
        assert_eq!(apply(&mut tracker, Ended, "Как вы храните данные между сервисами?"), []);
    }

    #[test]
    fn one_added_word_is_a_revision() {
        let mut tracker = SentenceTracker::default();
        apply(&mut tracker, Updated, "Would you separate? So");
        assert_eq!(
            apply(&mut tracker, Updated, "Would you separate them? So"),
            [("revised", 1, "Would you separate them?".into())]
        );
        assert_eq!(apply(&mut tracker, Updated, "Would you separate them? So"), []);
    }

    #[test]
    fn the_last_sentence_of_a_turn_knows_when_its_speech_ended() {
        let mut tracker = SentenceTracker::default();
        let end = TurnEvent { end_ms: Some(400), ..event(1, Ended, "Ok. Why Redis?") };
        tracker.apply(&end, 500);
        assert_eq!(tracker.latest(1).unwrap().spoken_ms, None);
        assert_eq!(tracker.latest(2).unwrap().spoken_ms, Some(400));
    }

    #[test]
    fn an_unrecognizable_rewrite_keeps_the_sent_text() {
        let mut tracker = SentenceTracker::default();
        apply(&mut tracker, Updated, "Why Redis? So");
        assert_eq!(apply(&mut tracker, Updated, "Hi there. So"), []);
        assert_eq!(text_of(&tracker, 1), "Why Redis?");
    }

    #[test]
    fn words_after_a_sent_sentence_are_new_sentences() {
        let mut tracker = SentenceTracker::default();
        apply(&mut tracker, EagerEnd, "Why Redis?");
        assert_eq!(apply(&mut tracker, Resumed, "Why Redis?"), []);
        assert_eq!(
            apply(&mut tracker, Ended, "Why Redis? Why not a database?"),
            [ready(2, "Why not a database?")]
        );
    }

    #[test]
    fn an_update_without_words_forgets_nothing() {
        let mut tracker = SentenceTracker::default();
        apply(&mut tracker, Updated, "Why Redis? So");
        assert_eq!(apply(&mut tracker, Updated, ""), []);
        assert_eq!(apply(&mut tracker, Ended, "Why Redis?"), []);
    }

    #[test]
    fn turns_are_followed_apart_and_a_sentence_knows_where_it_came_from() {
        let mut tracker = SentenceTracker::default();
        tracker.apply(&event(1, Updated, "Well. So"), 500);
        let events = tracker.apply(&event(2, Ended, "Ok. Why Redis?"), 700);
        let Some(SentenceEvent::Ready(question)) = events.last() else {
            panic!("no sentence: {events:?}");
        };
        let expected = Sentence {
            id: 3,
            party: Party::Them,
            turn_id: 2,
            text: "Why Redis?".into(),
            span: 4..14,
            turn_start_ms: 100,
            ready_at_ms: 700,
            spoken_ms: None,
        };
        assert_eq!(question, &expected);
    }
}
