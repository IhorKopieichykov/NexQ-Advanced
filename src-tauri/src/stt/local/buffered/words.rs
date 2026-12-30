//! Comparing what a model wrote about the same audio twice, and finding where
//! to cut that audio.

use super::Word;
use crate::sentence_split::split;
use crate::stt::time::{ms, SAMPLE_RATE};

pub fn text(words: &[Word]) -> String {
    words.iter().map(|word| word.text.as_str()).collect::<Vec<_>>().join(" ")
}

/// Whether `words` is too few for `samples` of audio: the models sometimes write next to nothing
/// for a long piece of clear speech. Read speech runs at 2 to 3 words a second, and a meeting
/// with pauses at well over one.
pub fn looks_collapsed(words: usize, samples: usize) -> bool {
    let secs = samples as f64 / SAMPLE_RATE as f64;
    secs >= 4.0 && (words as f64) < secs * 0.7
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

/// The sentence ends of `new` that `old` has too, after the same words.
pub fn settled_ends(old: &[Word], new: &[Word]) -> Vec<usize> {
    let (same, before) = (agreed(old, new), sentence_ends(old));
    sentence_ends(new).into_iter().filter(|end| *end <= same && before.contains(end)).collect()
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

    fn settled(old: &str, new: &str) -> Vec<usize> {
        settled_ends(&said(old, 0), &said(new, 0))
    }

    #[test]
    fn a_sentence_settles_when_it_stays_the_same_and_others_follow() {
        assert_eq!(settled("We have two services.", "We have two services. They"), [0usize; 0], "nothing followed it before");
        assert_eq!(settled("We have two services. They", "We have two services. They talk"), [4]);
        assert_eq!(settled("We have too services. They", "We have two services. They talk"), [0usize; 0]);
        assert_eq!(settled("we have two services. They", "We have two services? They talk"), [4], "case and marks don't count");
        assert_eq!(settled("Как вы храните. Данные", "Как вы храните данные между сервисами"), [0usize; 0]);
        assert_eq!(settled("Да. Как вы храните? И", "Да. Как вы храните? И ещё"), [1, 4]);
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
