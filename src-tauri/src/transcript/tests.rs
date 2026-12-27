use super::*;

fn heard(id: &str, text: &str, speaker_id: Option<&str>, tag: Option<&str>) -> Heard {
    Heard {
        id: id.into(),
        text: text.into(),
        party: Party::Them,
        speaker_id: speaker_id.map(Into::into),
        speaker_tag: tag.map(Into::into),
        timestamp_ms: 1_000,
        is_final: true,
        confidence: 1.0,
    }
}

/// A call with lines `(id, tag)`.
fn call(lines: &[(&str, &str)]) -> Transcript {
    let mut transcript = Transcript::new(Place::Online);
    for (id, tag) in lines {
        say(&mut transcript, id, tag);
    }
    transcript
}

/// A final line behind the call.
fn say(transcript: &mut Transcript, id: &str, tag: &str) -> Touched {
    transcript.hear(heard(id, "one two", None, Some(tag)), 0)
}

fn room() -> Transcript {
    let mut transcript = Transcript::new(Place::Room { voices: true });
    for key in ["speaker_0", "speaker_1"] {
        transcript.people_mut().meet(key);
    }
    transcript
}

/// A final line in the room.
fn speak(transcript: &mut Transcript, id: &str, text: &str, who: u32) {
    let tag = format!("S{}", who + 1);
    transcript.hear(heard(id, text, Some(&format!("speaker_{who}")), Some(&tag)), 0);
}

fn ids(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

/// Whose each line is.
fn shown(transcript: &Transcript) -> Vec<String> {
    transcript.lines().iter().map(|line| transcript.voice_of(line).key()).collect()
}

fn joined_into<'a>(transcript: &'a Transcript, key: &str) -> Option<&'a str> {
    transcript.people().get(key).unwrap().joined_into.as_deref()
}

/// (lines, words) of someone.
fn said(transcript: &Transcript, key: &str) -> (u64, u64) {
    transcript.stats().get(key).map_or((0, 0), |stats| (stats.lines, stats.words))
}

fn by_hand(transcript: &Transcript) -> Vec<String> {
    let mut lines: Vec<String> = transcript.by_hand().into_iter().collect();
    lines.sort();
    lines
}

const S1: &str = "them:S1";
const S2: &str = "them:S2";
const S3: &str = "them:S3";

// Who a heard line is

#[test]
fn on_a_call_the_tag_tells_the_people_behind_them_apart() {
    let mut transcript = Transcript::new(Place::Online);
    transcript.new_voice("speaker_1");
    // The raw id of the recognizer means nothing on a call.
    transcript.hear(heard("a", "Hello there", Some("speaker_1"), Some("S2")), 0);
    let mut own = heard("b", "Hi", None, None);
    own.party = Party::You;
    transcript.hear(own, 0);
    transcript.hear(heard("c", "Well", None, None), 0);
    assert_eq!(transcript.voice_of(&transcript.lines()[0]), Voice::new("them", Some("S2")));
    assert_eq!(shown(&transcript), [S2, "you", "them"]);
    let keys: Vec<_> = transcript.people().all().iter().map(|p| p.key.as_str()).collect();
    assert_eq!(keys, ["you", "them", S2]);
}

#[test]
fn in_a_room_the_user_has_no_side_and_a_voice_waits_for_its_speaker() {
    let mut transcript = Transcript::new(Place::Room { voices: true });
    let mut own = heard("x", "echo", None, None);
    own.party = Party::You;
    assert_eq!(transcript.hear(own, 0), Touched::default());
    assert!(transcript.lines().is_empty() && transcript.people().all().is_empty());

    let mut interim = heard("a", "Hi", None, None);
    interim.is_final = false;
    transcript.hear(interim, 0);
    assert_eq!(shown(&transcript), [PENDING]);
    assert!(transcript.people().all().is_empty());
    speak(&mut transcript, "a", "Hi all", 0);
    assert_eq!(shown(&transcript), ["speaker_0"]);

    transcript.new_voice("speaker_1");
    assert_eq!(transcript.people().asking(), Some("speaker_1"));
    transcript.set_voices(false);
    assert!(transcript.people().get("room").is_some());
    transcript.hear(heard("b", "Hi", None, None), 0);
    assert_eq!(shown(&transcript), ["speaker_0", "room"]);
}

#[test]
fn a_room_without_told_apart_voices_is_one_speaker() {
    let mut transcript = Transcript::new(Place::Room { voices: false });
    transcript.hear(heard("a", "Hi", None, None), 0);
    let keys: Vec<_> = transcript.people().all().iter().map(|p| p.key.as_str()).collect();
    assert_eq!((keys, shown(&transcript)), (vec!["room"], vec!["room".to_string()]));
}

// One line given to someone

#[test]
fn a_given_line_moves_alone_and_stays_moved_as_it_grows() {
    let mut transcript = call(&[("a", "S1"), ("b", "S1"), ("c", "S2")]);
    assert_eq!(transcript.give(&ids(&["a"]), S2).changed, ["a"]);
    assert_eq!(shown(&transcript), [S2, S1, S2]);
    say(&mut transcript, "a", "S1");
    let mut interim = heard("a", "one two three", None, Some("S1"));
    interim.is_final = false;
    transcript.hear(interim, 0);
    assert_eq!(shown(&transcript), [S2, S1, S2]);
}

#[test]
fn taking_a_line_back_gives_who_the_recognizer_says_by_now() {
    let mut transcript = call(&[("a", "S1"), ("b", "S1"), ("c", "S2")]);
    transcript.give(&ids(&["a", "b"]), S2);
    say(&mut transcript, "a", "S3");
    assert_eq!(transcript.take_back(&ids(&["a", "c"])).changed, ["a"]);
    assert_eq!(shown(&transcript), [S3, S2, S2]);
    assert_eq!((transcript.given_to("a"), transcript.given_to("b")), (None, Some(S2)));
}

#[test]
fn a_line_can_be_given_before_it_comes() {
    let mut transcript = call(&[("a", "S2")]);
    transcript.give(&ids(&["later"]), S2);
    say(&mut transcript, "later", "S1");
    assert_eq!(shown(&transcript), [S2, S2]);
    transcript.take_back(&ids(&["later"]));
    assert_eq!(shown(&transcript), [S2, S1]);
}

#[test]
fn giving_a_line_to_whom_it_belongs_anyway_is_no_correction() {
    let mut transcript = call(&[("a", "S1"), ("b", "S2")]);
    transcript.give(&ids(&["a"]), S2);
    transcript.give(&ids(&["a"]), S1);
    assert_eq!((transcript.given_to("a"), shown(&transcript)), (None, vec![S1.to_string(), S2.to_string()]));
    // Nobody has this key.
    assert_eq!(transcript.give(&ids(&["a"]), "them:S9"), Touched::default());
}

#[test]
fn a_line_without_a_tag_gets_a_person_and_loses_it_again() {
    let mut transcript = call(&[("b", "S2")]);
    transcript.hear(heard("a", "hi", None, None), 0);
    transcript.give(&ids(&["a"]), S2);
    assert_eq!(transcript.voice_of(&transcript.lines()[1]), Voice::new("them", Some("S2")));
    transcript.take_back(&ids(&["a"]));
    assert_eq!(transcript.voice_of(&transcript.lines()[1]), Voice::new("them", None));
}

#[test]
fn a_line_can_go_to_someone_new() {
    let mut transcript = call(&[("a", "S1")]);
    assert_eq!(transcript.give_to_new(&ids(&["a"]), "Dana").changed, ["a"]);
    assert_eq!(shown(&transcript), ["them:X1"]);
    let mut transcript = room();
    speak(&mut transcript, "a", "hi", 0);
    transcript.give_to_new(&ids(&["a"]), "Dana");
    assert_eq!(transcript.voice_of(&transcript.lines()[0]), Voice::new("manual_X1", Some("X1")));
}

// All lines of a person joined into another

#[test]
fn a_join_moves_every_line_of_the_person_now_and_later() {
    let mut transcript = call(&[("a", "S2"), ("b", "S3"), ("c", "S2"), ("d", "S1")]);
    assert_eq!(transcript.join(S2, S1).changed, ["a", "c"]);
    say(&mut transcript, "e", "S2");
    say(&mut transcript, "a", "S2");
    assert_eq!(shown(&transcript), [S1, S3, S1, S1, S1]);
    assert_eq!(joined_into(&transcript, S2), Some(S1));

    transcript.people_mut().rename(S2, "Erin");
    assert_eq!(transcript.undo_join(S2).changed, ["a", "c", "e"]);
    assert_eq!(shown(&transcript), [S2, S3, S2, S1, S2]);
    assert_eq!((joined_into(&transcript, S2), transcript.joins().count()), (None, 0));
    assert_eq!(transcript.people().get(S2).unwrap().name, "Erin");
}

#[test]
fn a_line_given_to_the_joined_person_follows_the_join() {
    let mut transcript = call(&[("a", "S2"), ("b", "S3"), ("c", "S1")]);
    transcript.give(&ids(&["b"]), S2);
    transcript.join(S2, S1);
    assert_eq!(shown(&transcript), [S1, S1, S1]);
    transcript.undo_join(S2);
    assert_eq!(shown(&transcript), [S2, S2, S1]);
    transcript.take_back(&ids(&["b"]));
    assert_eq!(shown(&transcript), [S2, S3, S1]);
}

#[test]
fn a_joined_line_given_elsewhere_stays_there() {
    let mut transcript = call(&[("a", "S2"), ("b", "S3"), ("c", "S2"), ("d", "S1")]);
    transcript.join(S2, S1);
    transcript.give(&ids(&["a"]), S3);
    assert_eq!(shown(&transcript), [S3, S3, S1, S1]);
    transcript.take_back(&ids(&["a"]));
    assert_eq!(shown(&transcript), [S1, S3, S1, S1]);
    // Whom the join shows is no correction either.
    transcript.give(&ids(&["c"]), S3);
    transcript.give(&ids(&["c"]), S1);
    assert_eq!(transcript.given_to("c"), None);
    transcript.give(&ids(&["a"]), S3);
    transcript.undo_join(S2);
    assert_eq!(shown(&transcript), [S3, S3, S2, S1]);
}

#[test]
fn joins_follow_one_another_but_never_in_a_circle() {
    let mut transcript = call(&[("a", "S3"), ("b", "S2"), ("c", "S1")]);
    transcript.join(S3, S2);
    transcript.join(S2, S1);
    assert_eq!(shown(&transcript), [S1, S1, S1]);
    assert_eq!(transcript.join(S1, S3), Touched::default());
    assert_eq!(transcript.join(S1, S1), Touched::default());
    assert_eq!(transcript.joins().count(), 2);
    transcript.undo_join(S2);
    assert_eq!(shown(&transcript), [S2, S2, S1]);
    transcript.undo_join(S3);
    assert_eq!(shown(&transcript), [S3, S2, S1]);
}

#[test]
fn a_join_into_the_middle_of_a_chain_is_no_way_into_a_circle() {
    let mut transcript = call(&[("a", "S1"), ("b", "S2"), ("c", "S3")]);
    transcript.join(S3, S1);
    transcript.join(S1, S2);
    // S3 leads through S1 already, though it ends at S2.
    assert_eq!(transcript.join(S1, S3), Touched::default());
    assert_eq!(shown(&transcript), [S2, S2, S2]);
    // Someone joined already can go to another person instead.
    transcript.join(S3, S2);
    transcript.undo_join(S1);
    assert_eq!(shown(&transcript), [S1, S2, S2]);
}

#[test]
fn a_joined_voice_is_not_asked_about() {
    let mut transcript = room();
    assert_eq!(transcript.people().asking(), Some("speaker_1"));
    transcript.join("speaker_1", "speaker_0");
    assert_eq!(transcript.people().asking(), None);
}

#[test]
fn new_numbering_keeps_the_lines_and_lets_no_join_catch_a_new_one() {
    let mut transcript = call(&[("a", "S2"), ("b", "S3"), ("c", "S1")]);
    transcript.give(&ids(&["b"]), S2);
    transcript.join(S2, S1);
    // "b" was given before, "a" is from now on.
    assert_eq!(transcript.restart_numbering().changed, ["a"]);
    assert_eq!(shown(&transcript), [S1, S1, S1]);
    assert_eq!(transcript.joins().count(), 0);
    assert_eq!((transcript.given_to("a"), transcript.given_to("b")), (Some(S1), Some(S1)));
    // Still hidden: nobody says anything under that number.
    assert_eq!(joined_into(&transcript, S2), Some(S1));
    say(&mut transcript, "n", "S2");
    assert_eq!(shown(&transcript), [S1, S1, S1, S2]);
    assert_eq!(joined_into(&transcript, S2), None);
    // The joined line can still be taken back.
    transcript.take_back(&ids(&["a"]));
    assert_eq!(shown(&transcript)[0], S2);
}

#[test]
fn the_lines_by_hand_are_the_given_and_the_joined_ones() {
    let mut transcript = call(&[("a", "S2"), ("b", "S3"), ("c", "S1")]);
    transcript.give(&ids(&["b", "later"]), S1);
    assert_eq!(by_hand(&transcript), ["b", "later"]);
    transcript.join(S2, S1);
    say(&mut transcript, "d", "S2");
    assert_eq!(by_hand(&transcript), ["a", "b", "d", "later"]);
    transcript.undo_join(S2);
    transcript.take_back(&ids(&["later"]));
    assert_eq!(by_hand(&transcript), ["b"]);
}

// Who said how much

#[test]
fn a_growing_line_counts_once_and_interim_words_do_not() {
    let mut transcript = Transcript::new(Place::Online);
    transcript.hear(heard("p", "one two", None, None), 5);
    transcript.hear(heard("p", "one two three four", None, None), 9);
    transcript.hear(heard("p", "one two three four", None, None), 12);
    let mut interim = heard("q", "five six", None, None);
    interim.is_final = false;
    transcript.hear(interim, 13);
    // Behind a call everything counts for Them, whoever it was.
    transcript.hear(heard("r", "seven", None, Some("S2")), 14);
    assert_eq!(transcript.stats()["them"], Stats { lines: 2, words: 5, last_spoke_ms: 14 });
    assert_eq!(said(&transcript, S2), (0, 0));
    let mut transcript = Transcript::new(Place::Online);
    transcript.hear(heard("p", "one two", None, None), 5);
    transcript.hear(heard("p", "one two", None, None), 9);
    assert_eq!(transcript.stats()["them"].last_spoke_ms, 5);
}

#[test]
fn in_a_room_the_words_count_for_whom_the_line_is_shown_as() {
    let mut transcript = room();
    speak(&mut transcript, "a", "one two three", 0);
    speak(&mut transcript, "b", "four five", 1);
    transcript.give(&ids(&["a"]), "speaker_1");
    speak(&mut transcript, "a", "one two three more", 0);
    assert_eq!((said(&transcript, "speaker_0"), said(&transcript, "speaker_1")), ((0, 0), (2, 6)));
    transcript.take_back(&ids(&["a"]));
    transcript.join("speaker_0", "speaker_1");
    speak(&mut transcript, "c", "six seven", 0);
    assert_eq!((said(&transcript, "speaker_0"), said(&transcript, "speaker_1")), ((0, 0), (3, 8)));
    transcript.undo_join("speaker_0");
    assert_eq!((said(&transcript, "speaker_0"), said(&transcript, "speaker_1")), ((2, 6), (1, 2)));
}
