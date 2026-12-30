//! Comparing what a model wrote about the same audio twice, and finding where
//! to cut that audio.

use super::Word;
use crate::sentence_split::split;
use crate::stt::time::{ms, SAMPLE_RATE};

pub fn text(words: &[Word]) -> String {
    words.iter().map(|word| word.text.as_str()).collect::<Vec<_>>().join(" ")
}

/// Whether `words` is too few for `audio` samples of which `speech` are speech: the models
/// sometimes write next to nothing for a long piece of clear speech, which runs at 2 to 3 words
/// a second. The pauses don't count, or whoever speaks slowly would look like a failed run.
pub fn looks_collapsed(words: usize, audio: usize, speech: usize) -> bool {
    let secs = |samples: usize| samples as f64 / SAMPLE_RATE as f64;
    secs(audio) >= 4.0 && (words as f64) < secs(speech) * 0.7
}

/// What a word is compared by: case and punctuation don't count.
fn plain(word: &Word) -> String {
    word.text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// How many words from the start are the same in both.
pub fn agreed(old: &[Word], new: &[Word]) -> usize {
    old.iter().zip(new).take_while(|(old, new)| plain(old) == plain(new)).count()
}

/// The word counts at which a sentence ends and another one follows.
fn sentence_ends(words: &[Word]) -> Vec<usize> {
    let text = text(words);
    let mut sentences = split(&text);
    sentences.pop();
    let (mut count, mut at) = (0, 0);
    let mut ends = Vec::new();
    for sentence in sentences {
        while count < words.len() && at + words[count].text.len() <= sentence.end {
            at += words[count].text.len() + 1;
            count += 1;
        }
        ends.push(count);
    }
    ends
}

/// How far the word after a sentence end may move between two runs. The times
/// come in steps of 80 ms.
const SAME_PLACE: usize = ms(250);

/// A sentence end with words after it, followed from run to run. It is known by
/// its place in the audio: the words around it, or far before it, may be
/// written differently every time.
#[derive(Debug, Clone, PartialEq)]
pub struct SentenceEnd {
    /// How many words there are up to it.
    pub count: usize,
    /// How many runs in a row have had it, and since when (epoch ms).
    pub seen: usize,
    pub since_ms: u64,
    /// Whether the last two runs wrote its sentence with the same words.
    pub same_words: bool,
    sentence: Vec<String>,
    next_start: usize,
}

impl SentenceEnd {
    /// The first `count` words are cut off, maybe with the start of its sentence.
    pub fn cut_before(&mut self, count: usize) {
        self.count -= count;
        self.sentence.drain(..self.sentence.len().saturating_sub(self.count));
    }
}

/// The sentence ends in the words of a new run, given those of the run before.
pub fn follow_ends(before: &[SentenceEnd], words: &[Word], now_ms: u64) -> Vec<SentenceEnd> {
    let mut start = 0;
    let follow = |count: usize| {
        let sentence: Vec<String> = words[start..count].iter().map(plain).collect();
        start = count;
        let next_start = words[count].start;
        let known = before
            .iter()
            .filter(|end| end.next_start.abs_diff(next_start) <= SAME_PLACE)
            .min_by_key(|end| end.next_start.abs_diff(next_start));
        SentenceEnd {
            count,
            seen: known.map_or(1, |end| end.seen + 1),
            since_ms: known.map_or(now_ms, |end| end.since_ms),
            same_words: known.is_some_and(|end| end.sentence == sentence),
            sentence,
            next_start,
        }
    };
    sentence_ends(words).into_iter().filter(|&count| count < words.len()).map(follow).collect()
}

/// Whether the words on both sides of the place `at` are the same in both: up
/// to three before it and the one after.
pub fn agree_around(old: &[Word], new: &[Word], at: usize) -> bool {
    let sides = |words: &[Word]| {
        let count = words.iter().take_while(|word| word.start < at).count();
        (words[..count].iter().map(plain).collect::<Vec<_>>(), words.get(count).map(plain))
    };
    let ((old_before, old_next), (new_before, new_next)) = (sides(old), sides(new));
    let tail = &new_before[new_before.len().saturating_sub(3)..];
    !tail.is_empty() && new_next.is_some() && old_next == new_next && old_before.ends_with(tail)
}

/// Whether `text` ends with a question mark.
pub fn is_question(text: &str) -> bool {
    without_closing(text).ends_with('?')
}

fn without_closing(text: &str) -> &str {
    text.trim_end_matches(['"', '\'', '”', '»', ')'])
}

/// Whether `text` ends like a sentence. The semicolon is the Greek question mark.
pub fn has_end(text: &str) -> bool {
    without_closing(text).ends_with(['.', '?', '!', '…', ';'])
}

const FRAME: usize = ms(30);

/// The quietest place of `audio` between two offsets.
pub fn quietest(audio: &[f32], from: usize, to: usize) -> usize {
    let to = to.min(audio.len());
    let loudness = |at: usize| audio[at..at + FRAME].iter().map(|x| x * x).sum::<f32>();
    (from..to.saturating_sub(FRAME))
        .step_by(ms(10))
        .min_by(|a, b| loudness(*a).total_cmp(&loudness(*b)))
        .map_or(to, |at| at + FRAME / 2)
}

/// Where to cut between two neighbouring words. A word's times are those the
/// model wrote it at, so its real end may be a little later.
pub fn cut_between(audio: &[f32], base: usize, before: &Word, after: &Word) -> usize {
    let to = (after.start + ms(40)).saturating_sub(base);
    let from = before.end.saturating_sub(base).min(to.saturating_sub(ms(200)));
    base + quietest(audio, from, to)
}

/// The last words before a cut, to notice when the rest of the audio still has some.
pub struct Seam {
    before: Vec<String>,
    /// The word that follows the cut and where it was.
    next: String,
    next_start: usize,
}

impl Seam {
    pub fn new(before: &[Word], next: &Word) -> Self {
        let tail = &before[before.len().saturating_sub(5)..];
        Self { before: tail.iter().map(plain).collect(), next: plain(next), next_start: next.start }
    }

    /// Takes out words at the start that repeat those before the cut. One the
    /// speaker really said twice stays: it was there before the cut too.
    pub fn drop_repeated(&self, words: &mut Vec<Word>) -> Option<String> {
        if words.first().is_none_or(|word| plain(word) == self.next) {
            return None;
        }
        let count = (1..=self.before.len().min(words.len())).find(|&count| {
            words[count - 1].start < self.next_start
                && words[..count].iter().map(plain).eq(self.before[self.before.len() - count..].iter().cloned())
        })?;
        Some(text(&words.drain(..count).collect::<Vec<_>>()))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Words 400 ms apart, each 300 ms long, the first at `from` ms.
    pub fn said(text: &str, from: usize) -> Vec<Word> {
        text.split_whitespace()
            .enumerate()
            .map(|(i, word)| Word { text: word.into(), start: ms(from + i * 400), end: ms(from + i * 400 + 300) })
            .collect()
    }

    /// The sentence ends after the last of `runs`: up to which word, how often
    /// seen, and whether the sentence's words stayed the same.
    fn followed(runs: &[&str]) -> Vec<(usize, usize, bool)> {
        let ends = runs.iter().fold(Vec::new(), |ends, run| follow_ends(&ends, &said(run, 0), 0));
        ends.iter().map(|end| (end.count, end.seen, end.same_words)).collect()
    }

    #[test]
    fn a_sentence_end_counts_once_words_follow_it() {
        assert_eq!(followed(&["We have two services."]), []);
        assert_eq!(followed(&["We have two services.", "We have two services. They"]), [(4, 1, false)]);
        assert_eq!(followed(&["We have two services. They", "We have two services. They talk"]), [(4, 2, true)]);
        assert_eq!(followed(&["we have two services. They", "We have two services? They talk"]), [(4, 2, true)], "case and marks don't count");
        assert_eq!(followed(&["We have too services. They", "We have two services. They talk"]), [(4, 2, false)]);
        assert_eq!(followed(&["Как вы храните. Данные", "Как вы храните данные между сервисами"]), []);
        assert_eq!(followed(&["Да. Как вы храните? И", "Да. Как вы храните? И ещё"]), [(1, 2, true), (4, 2, true)]);
        assert_eq!(followed(&["Is it. Then", "Is it then", "Is it. Then what"]), [(2, 1, false)], "it was gone in between");
    }

    #[test]
    fn a_change_in_another_sentence_doesnt_matter() {
        // "Hmm" and "Mmm" took turns for seconds after a question that never changed.
        assert_eq!(followed(&["Hmm. Did it work? And", "Mmm. Did it work? And how"]), [(1, 2, false), (4, 2, true)]);
        // One word became two: the end is one word further, but at the same time.
        let old = said("At SoftBlues. What", 0);
        let mut new = said("At Soft Blues. What did", 0);
        (new[1].end, new[2].start, new[2].end) = (ms(550), ms(550), ms(700));
        (new[3].start, new[4].start) = (ms(800), ms(1_200));
        let ends = follow_ends(&follow_ends(&[], &old, 5), &new, 9);
        assert_eq!((ends[0].count, ends[0].seen, ends[0].same_words, ends[0].since_ms), (3, 2, false, 5));
    }

    #[test]
    fn pauses_dont_make_slow_speech_look_like_a_failed_run() {
        // From the stress test: "Okay." [2.5 s] "Yeah."
        assert!(!looks_collapsed(2, ms(4_100), ms(1_100)));
        assert!(looks_collapsed(2, ms(4_100), ms(4_100)));
        assert!(!looks_collapsed(0, ms(3_900), ms(3_900)), "too short to tell");
    }

    #[test]
    fn the_words_around_a_place_agree_or_not() {
        // A word every 400 ms: 1 000 is between the third and the fourth.
        let agree = |old: &str, new: &str| agree_around(&said(old, 0), &said(new, 0), ms(1_000));
        assert!(agree("we sync the queue and", "We sync the queue, and then"));
        assert!(!agree("we sync a queue", "we sync the queue"));
        assert!(!agree("we sync the queue", "we sync the cure"));
        assert!(!agree("we sync the", "we sync the queue"), "nothing followed it before");
        // Far before the place anything may change.
        let (old, new) = (said("hmm so we sync the queue", 0), said("so we sync the queue", 400));
        assert!(agree_around(&old, &new, ms(1_800)));
    }

    #[test]
    fn a_sentence_end_forgets_the_words_cut_off() {
        let mut ends = follow_ends(&[], &said("While one waits another works. Then", 0), 0);
        ends[0].cut_before(3);
        let after = follow_ends(&ends, &said("another works. Then what", 1_200), 0);
        assert_eq!((after[0].count, after[0].seen, after[0].same_words), (2, 2, true));
    }

    #[test]
    fn a_text_has_an_end_or_not() {
        for text in ["Why?", "It works.", "He said \"no.\"", "Стоп!"] {
            assert!(has_end(text), "{text}");
        }
        for text in ["another database which can", "one, two,", ""] {
            assert!(!has_end(text), "{text}");
        }
    }

    #[test]
    fn the_cut_is_in_the_quiet_between_the_words() {
        let mut audio = vec![0.5; ms(2_000)];
        audio[ms(900)..ms(1_000)].fill(0.0);
        let words = [Word { text: "a.".into(), start: ms(5_500), end: ms(5_800) }, Word { text: "B".into(), start: ms(6_050), end: ms(6_300) }];
        let cut = cut_between(&audio, ms(5_000), &words[0], &words[1]);
        assert!((ms(5_900)..ms(6_000)).contains(&cut), "{}", cut / ms(1));
    }

    #[test]
    fn a_word_heard_again_after_the_cut_is_dropped_but_one_said_twice_is_kept() {
        let before = said("данные между сервисами.", 0);
        let seam = Seam::new(&before, &said("И", 1_200)[0]);
        let mut words = said("Сервисами. И ещё", 1_000);
        assert_eq!(seam.drop_repeated(&mut words).as_deref(), Some("Сервисами."));
        assert_eq!(text(&words), "И ещё");
        assert_eq!(seam.drop_repeated(&mut words), None);

        let seam = Seam::new(&said("Ну да.", 0), &said("Да,", 800)[0]);
        let mut words = said("Да, конечно", 780);
        assert_eq!(seam.drop_repeated(&mut words), None);

        let seam = Seam::new(&said("Use Redis.", 0), &said("And", 800)[0]);
        let mut words = said("Redis is fast", 1_200);
        assert_eq!(seam.drop_repeated(&mut words), None, "said later than the cut");
    }
}
