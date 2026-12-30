//! Turns the cues of a side into text. The audio of the open turn is recognized
//! again and again, so the model can still correct itself.
//!
//! The model puts a mark at the end of almost anything it is given, so a mark
//! counts for something else depending on what comes after it:
//! - words: the sentence is over if later runs leave its end where it is. Two are
//!   enough, or three when something speaks against it ([`Turn::waits_for`]). It
//!   is confirmed and its audio cut off; the turn goes on.
//! - silence: only the turn detector can tell. When it says finished and the text
//!   has an end, the last sentence goes on at once, and the turn ends with the
//!   listener's [`Cue::MayEnd`]. Otherwise it waits for more, up to [`Cue::End`];
//!   but a question goes on after a second, as the turn stays open all the same.
//!
//! A sentence too long to wait for is cut at a pause, without being over.

use std::ops::Range;

use super::listener::{Cue, CLOSE_AFTER, MIN_SPEECH, PREROLL};
use super::words::{self, Seam, SentenceEnd};
use super::change::change;
use super::{BufferedModel, Word};
use crate::pipeline::trace;
use crate::stt::provider::{ProviderTurn, SttEvent, TranscriptResult};
use crate::stt::time::{clock_time, epoch_ms, ms, SAMPLE_RATE};
use crate::stt::vad::WINDOW;

/// Speech a turn needs before it is recognized for the first time.
const FIRST_RUN_AFTER: usize = ms(300);
/// New audio between two runs. With 500 ms sentences came no sooner, and the runs that
/// confirm one heard too little new speech to take back a wrong period.
const RUN_EVERY: usize = ms(600);
/// The same after a run that wrote nothing: the first words are a moment away.
const EMPTY_RETRY: usize = ms(150);
/// Silence after which a question goes on although the detector says that the
/// speaker hasn't finished. A period doesn't: the model writes it too easily.
const QUESTION_AFTER: usize = ms(1_000);
/// From here on a run takes too long, and a sentence is cut at a pause.
const LONG_BUFFER: usize = ms(15_000);
/// Only a safeguard: speech without any pause is cut here all the same.
const MAX_BUFFER: usize = ms(30_000);
/// Runs in a row that must have a sentence end before it is confirmed, and the
/// number that is enough whatever speaks against it.
const SEEN: usize = 2;
const SEEN_ENOUGH: usize = 3;

struct Pause {
    at: Range<usize>,
    /// The speaker didn't seem to have finished.
    unfinished: bool,
}

impl Pause {
    fn middle(&self) -> usize {
        (self.at.start + self.at.end) / 2
    }
}

struct Turn {
    number: u64,
    start_ms: u64,
    /// What isn't confirmed yet. Positions are samples from the turn's start;
    /// the buffer's first one is `base`.
    audio: Vec<f32>,
    base: usize,
    speech: usize,
    speech_end: usize,
    /// The text whose audio is gone: it stays as it is.
    confirmed: String,
    /// Where each confirmed word ends in it, and when it was said (epoch ms), for the log.
    said: Vec<(usize, u64)>,
    /// Runs since the last cut, for the log.
    runs: usize,
    /// The words of the last run, and the sentence ends among them.
    open: Vec<Word>,
    ends: Vec<SentenceEnd>,
    seam: Option<Seam>,
    /// The pauses in the buffer that are over.
    pauses: Vec<Pause>,
    last_run_at: Option<usize>,
    spoke_since_run: bool,
    /// The speaker is quiet and the rest of their words isn't recognized yet.
    rest_due: bool,
    /// Whether the speaker seems to have finished, while the pause lasts.
    finished: Option<bool>,
    eager: bool,
    reported: (String, usize),
    shown: String,
}

impl Turn {
    fn new(number: u64, audio: Vec<f32>, start_ms: u64) -> Self {
        Self {
            number,
            start_ms,
            audio,
            base: 0,
            speech: 0,
            speech_end: 0,
            confirmed: String::new(),
            said: Vec::new(),
            runs: 0,
            open: Vec::new(),
            ends: Vec::new(),
            seam: None,
            pauses: Vec::new(),
            last_run_at: None,
            spoke_since_run: false,
            rest_due: false,
            finished: None,
            eager: false,
            reported: Default::default(),
            shown: String::new(),
        }
    }

    fn at(&self) -> usize {
        self.base + self.audio.len()
    }

    fn epoch_ms(&self, position: usize) -> u64 {
        self.start_ms + position as u64 * 1000 / SAMPLE_RATE as u64
    }

    fn text(&self) -> String {
        let open = words::text(&self.open);
        let space = if self.confirmed.is_empty() || open.is_empty() { "" } else { " " };
        format!("{}{space}{open}", self.confirmed)
    }

    /// Where each word of [`Self::text`] ends, and when it was said.
    fn word_ends(&self) -> Vec<(usize, u64)> {
        let mut ends = self.said.clone();
        let space = usize::from(!self.confirmed.is_empty() && !self.open.is_empty());
        ends.extend(self.ends_from(self.confirmed.len() + space, &self.open));
        ends
    }

    /// The same for `words` that start at the byte `at`.
    fn ends_from(&self, mut at: usize, words: &[Word]) -> Vec<(usize, u64)> {
        let end = |word: &Word| {
            let end = at + word.text.len();
            at = end + 1;
            (end, self.epoch_ms(word.end))
        };
        words.iter().map(end).collect()
    }

    /// How much of the buffer is speech.
    fn speech_in_buffer(&self) -> usize {
        let quiet: usize = self.pauses.iter().map(|pause| pause.at.end.saturating_sub(pause.at.start.max(self.base))).sum();
        self.audio.len().saturating_sub(quiet + self.silence())
    }

    /// How long the speaker has been quiet.
    fn silence(&self) -> usize {
        self.at() - self.speech_end.max(self.base)
    }

    fn run_due(&self) -> bool {
        if self.rest_due || !self.spoke_since_run {
            return self.rest_due;
        }
        match self.last_run_at {
            None => self.speech >= FIRST_RUN_AFTER,
            Some(at) => self.at() - at >= if self.open.is_empty() && self.confirmed.is_empty() { EMPTY_RETRY } else { RUN_EVERY },
        }
    }

    /// Why the sentence end isn't settled yet. `None` when it is.
    fn waits_for(&self, end: &SentenceEnd) -> Option<String> {
        if end.seen >= SEEN_ENOUGH {
            return None;
        }
        if end.seen < SEEN {
            return Some("it is new".into());
        }
        if !end.same_words {
            return Some("the words of its sentence changed".into());
        }
        // The model tends to put a mark at a pause in mid-sentence.
        let pause = self.unfinished_pause(end.count)?;
        Some(format!("the speaker hadn't finished at the pause {:.2}-{:.2} s", seconds(pause.start), seconds(pause.end)))
    }

    /// The pause after the first `count` open words, if the speaker didn't seem to
    /// have finished there. Its middle tells which words it is between: the times
    /// of the words aren't exact, and a pause may be as short as a word.
    fn unfinished_pause(&self, count: usize) -> Option<&Range<usize>> {
        let (before, after) = (&self.open[count - 1], &self.open[count]);
        let between = |pause: &&Pause| pause.unfinished && before.start < pause.middle() && pause.middle() < after.start;
        self.pauses.iter().find(between).map(|pause| &pause.at)
    }
}

pub struct Transcriber<'a> {
    model: Box<dyn BufferedModel>,
    send: Box<dyn FnMut(SttEvent) + 'a>,
    /// Whose speech it is, for the log.
    side: String,
    language: Option<String>,
    turn: Option<Turn>,
    /// The last audio since the turn ended, while the listener's hasn't: the
    /// pre-roll of a turn that starts with [`Cue::Resume`].
    preroll: Vec<f32>,
    /// Whether the model writes punctuation: without any, a text has no end.
    writes_marks: bool,
    turns: u64,
    segments: u64,
}

impl<'a> Transcriber<'a> {
    pub fn new(model: Box<dyn BufferedModel>, side: &str, language: Option<String>, send: impl FnMut(SttEvent) + 'a) -> Self {
        Self { model, send: Box::new(send), side: side.into(), language, turn: None, preroll: Vec::new(), writes_marks: false, turns: 0, segments: 0 }
    }

    /// Takes the next cue. What may end the turn recognizes the rest of it first.
    pub fn take(&mut self, cue: Cue) {
        match cue {
            Cue::Start { audio, start_ms } => return self.start(audio, start_ms),
            Cue::Resume { silence, at_ms } => return self.resume(silence, at_ms),
            _ => {}
        }
        let Some(turn) = &mut self.turn else {
            match cue {
                Cue::Audio { window, .. } => {
                    self.preroll.extend_from_slice(&window);
                    self.preroll.drain(..self.preroll.len().saturating_sub(PREROLL));
                }
                Cue::End(_) => self.preroll.clear(),
                _ => {}
            }
            return;
        };
        match cue {
            Cue::Start { .. } | Cue::Resume { .. } => {}
            Cue::Audio { window, speech } => {
                turn.audio.extend_from_slice(&window);
                if speech {
                    turn.speech += WINDOW;
                    turn.speech_end = turn.at();
                    turn.spoke_since_run = true;
                }
            }
            Cue::Pause => {
                turn.rest_due = turn.spoke_since_run && turn.speech >= MIN_SPEECH;
            }
            Cue::Verdict { probability, took_ms } => {
                let finished = probability >= super::smart_turn::FINISHED;
                turn.finished = Some(finished);
                trace::sample("smart turn", took_ms);
                let verdict = if finished { "finished" } else { "not finished" };
                self.log_event(&format!("PAUSE, the turn detector says {verdict} ({probability:.2}), it took {took_ms} ms"));
            }
            Cue::MayEnd => self.may_end(),
            Cue::End(why) => {
                self.end(why);
                self.preroll.clear();
            }
        }
    }

    fn start(&mut self, audio: Vec<f32>, start_ms: u64) {
        self.turns += 1;
        log::debug!("{} speech {}: START at {}", self.side, self.turns, clock_time(start_ms));
        self.turn = Some(Turn::new(self.turns, audio, start_ms));
        self.preroll.clear();
    }

    /// The speaker goes on, after so much silence: in the same turn, or in a new
    /// one if that has ended.
    fn resume(&mut self, silence: usize, at_ms: u64) {
        if self.turn.as_ref().is_some_and(|turn| turn.speech < MIN_SPEECH) && silence >= CLOSE_AFTER {
            self.end("a pause");
        }
        let Some(turn) = &mut self.turn else {
            let audio = std::mem::take(&mut self.preroll);
            let start_ms = at_ms.saturating_sub((audio.len() / ms(1)) as u64);
            return self.start(audio, start_ms);
        };
        let unfinished = turn.finished.take() == Some(false);
        turn.pauses.push(Pause { at: turn.at().saturating_sub(silence)..turn.at(), unfinished });
        turn.rest_due = false;
        if std::mem::take(&mut turn.eager) {
            (self.send)(ProviderTurn::Resumed.into());
        }
        self.log_event(&format!("RESUMED after {} ms of silence", silence / ms(1)));
    }

    /// The turn ends here if its text does. A text that breaks off means that the
    /// detector was wrong: the turn waits for more, as after "not finished". All
    /// this goes by the audio up to here, however late the recognizer gets to it.
    fn may_end(&mut self) {
        self.recognize_rest();
        let Some(turn) = &self.turn else { return };
        if turn.speech < MIN_SPEECH || turn.text().is_empty() || self.looks_whole(turn) {
            return self.end("the turn detector says finished");
        }
        if let Some(turn) = &mut self.turn {
            turn.finished = Some(false);
        }
        self.log("KEPT OPEN: the turn detector says finished, but the text has no end");
    }

    /// Whether the text ends like a sentence, as far as this model shows it.
    fn looks_whole(&self, turn: &Turn) -> bool {
        !self.writes_marks || words::has_end(&turn.text())
    }

    /// Does what is due after the cues so far: at most one run of the model.
    pub fn work(&mut self) {
        if self.turn.as_ref().is_some_and(Turn::run_due) {
            self.run();
        }
    }

    /// Hands on the last sentence during a pause: a finished turn's at once, an
    /// unfinished one's if it is a question and nothing follows. The turn stays
    /// open in case the speaker goes on. Call it with every cue so far taken.
    pub fn announce(&mut self) {
        let Some(turn) = &self.turn else { return };
        if turn.eager || turn.spoke_since_run || turn.text().is_empty() {
            return;
        }
        let why = match turn.finished {
            Some(true) if self.looks_whole(turn) => "PROBABLY OVER",
            Some(false) if turn.silence() >= QUESTION_AFTER && words::is_question(&turn.text()) => "A QUESTION, and nothing follows",
            _ => return,
        };
        let report = ProviderTurn::EagerEnd { text: turn.text(), start_ms: turn.start_ms, end_ms: Some(turn.epoch_ms(turn.speech_end)) };
        trace::heard(&self.side, turn.start_ms, turn.word_ends());
        (self.send)(report.into());
        self.log(&format!("{why}: the last sentence goes on, the turn stays open"));
        if let Some(turn) = &mut self.turn {
            turn.eager = true;
        }
    }

    /// Recognizes what was said since the last run, if anything was.
    fn recognize_rest(&mut self) {
        let Some(turn) = &mut self.turn else { return };
        if turn.spoke_since_run && turn.speech >= MIN_SPEECH {
            turn.rest_due = true;
            self.run();
        }
    }

    fn run(&mut self) {
        let Some(turn) = &mut self.turn else { return };
        // The rest of a turn, or of the part before a pause: worth a second try.
        let thorough = std::mem::take(&mut turn.rest_due);
        turn.last_run_at = Some(turn.at());
        turn.spoke_since_run = false;
        let behind = epoch_ms().saturating_sub(turn.epoch_ms(turn.at()));
        let started = std::time::Instant::now();
        let result = self.model.recognize(&turn.audio, turn.speech_in_buffer(), thorough);
        let took = started.elapsed().as_millis() as u64;
        turn.runs += 1;
        trace::sample(format!("stt run ({})", self.side), took);
        let what = format!("RUN{} | audio {:.1} s, took {took} ms, the text is {} ms old", if thorough { " of the rest" } else { "" }, seconds(turn.audio.len()), behind + took);
        let mut new = match result {
            Ok(words) => words,
            Err(error) => {
                log::warn!("{} speech {}: the model failed: {error}", self.side, turn.number);
                self.limit(usize::MAX);
                self.report();
                return;
            }
        };
        for word in &mut new {
            word.start += turn.base;
            word.end += turn.base;
        }
        let repeated = turn.seam.as_ref().and_then(|seam| seam.drop_repeated(&mut new));
        if let Some(word) = repeated {
            self.log(&format!("SEAM: dropped the repeated \"{word}\""));
        }
        let Some(turn) = &mut self.turn else { return };
        let (old_text, new_text) = (words::text(&turn.open), words::text(&new));
        // The model sometimes writes next to nothing for a long piece of clear speech.
        if new.len() < turn.open.len() && words::looks_collapsed(new.len(), turn.audio.len(), turn.speech_in_buffer()) {
            self.log(&format!("{what} | COLLAPSED, the earlier text stays | \"{new_text}\""));
            self.limit(usize::MAX);
            self.report();
            return;
        }
        let line = format!("{what} | {} | \"{new_text}\"", change(&old_text, &new_text));
        self.writes_marks |= new.iter().any(|word| words::has_end(&word.text));
        let old = std::mem::replace(&mut turn.open, new);
        let same = words::agreed(&old, &turn.open);
        self.log(&line);
        self.log_words();
        // What settles shortens the buffer, and the words both runs agree on with it.
        let open = |transcriber: &Self| transcriber.turn.as_ref().map_or(0, |turn| turn.open.len());
        let before = open(self);
        self.settle();
        self.shorten(&old);
        self.limit(same.saturating_sub(before - open(self)));
        self.report();
    }

    /// Confirms the sentences up to the last settled end. Those before it need not
    /// be settled themselves: with a whole sentence after them they hardly change.
    fn settle(&mut self) {
        let Some(turn) = &mut self.turn else { return };
        turn.ends = words::follow_ends(&turn.ends, &turn.open, epoch_ms());
        let turn = &*turn;
        if let Some(end) = turn.ends.iter().rev().find(|end| turn.waits_for(end).is_none()) {
            let count = end.count;
            let cut = words::cut_between(&turn.audio, turn.base, &turn.open[count - 1], &turn.open[count]);
            let why = format!("its end was there {} times in {} ms", end.seen, epoch_ms().saturating_sub(end.since_ms));
            self.confirm(count, cut, &why);
        }
        let Some(turn) = &self.turn else { return };
        for end in &turn.ends {
            if let Some(why) = turn.waits_for(end) {
                let (before, after) = (&turn.open[end.count - 1], &turn.open[end.count]);
                self.log(&format!(
                    "WAITING for {} ms, run {} | \"{} | {}\" at {:.2}-{:.2} s | {why}",
                    epoch_ms().saturating_sub(end.since_ms), end.seen, before.text, after.text, seconds(before.end), seconds(after.start)
                ));
            }
        }
    }

    /// Cuts a long buffer at its last pause between words that `old`, those of the
    /// run before, has as well. The text before it is final, but no sentence ends.
    fn shorten(&mut self, old: &[Word]) {
        let Some(turn) = self.turn.as_ref().filter(|turn| turn.audio.len() >= LONG_BUFFER) else { return };
        let place = |pause: &Pause| (pause.middle() > turn.base && words::agree_around(old, &turn.open, pause.middle())).then(|| pause.middle());
        if let Some(cut) = turn.pauses.iter().rev().find_map(place) {
            let count = turn.open.iter().take_while(|word| word.start < cut).count();
            self.confirm(count, cut, "a long sentence, cut at a pause");
        }
    }

    /// Cuts a full buffer where there is no sentence end: at the widest gap between
    /// words of the second half, or wherever it is quiet. The first `same` open
    /// words are those the last two runs agree on.
    fn limit(&mut self, same: usize) {
        let Some(turn) = self.turn.as_ref().filter(|turn| turn.audio.len() >= MAX_BUFFER) else { return };
        let half = turn.base + turn.audio.len() / 2;
        let gap = (1..=same.min(turn.open.len().saturating_sub(1)))
            .filter(|&end| turn.open[end].start > half)
            .max_by_key(|&end| turn.open[end].start.saturating_sub(turn.open[end - 1].end));
        let (end, cut) = match gap {
            Some(end) => (end, words::cut_between(&turn.audio, turn.base, &turn.open[end - 1], &turn.open[end])),
            None => {
                let cut = turn.base + words::quietest(&turn.audio, turn.audio.len() - ms(3_000), turn.audio.len());
                (turn.open.iter().take_while(|word| word.start < cut).count(), cut)
            }
        };
        self.confirm(end, cut, "the buffer is full");
    }

    /// The first `count` open words are final; the audio before `cut` goes.
    fn confirm(&mut self, count: usize, cut: usize, why: &str) {
        let Some(turn) = &mut self.turn else { return };
        let words: Vec<Word> = turn.open.drain(..count).collect();
        let was = turn.audio.len();
        turn.seam = words.last().and(turn.open.first()).map(|next| Seam::new(&words, next));
        turn.pauses.retain(|pause| pause.at.end > cut);
        turn.ends.retain(|end| end.count > count);
        turn.ends.iter_mut().for_each(|end| end.cut_before(count));
        turn.audio.drain(..cut - turn.base);
        let from = std::mem::replace(&mut turn.base, cut);
        let line = format!(
            "CONFIRMED, {why} | {} ms after its last word, {} runs | cut at {:.2} s, buffer {:.1} -> {:.1} s | \"{}\"",
            words.last().map_or(0, |word| epoch_ms().saturating_sub(turn.epoch_ms(word.end))),
            std::mem::take(&mut turn.runs),
            seconds(cut),
            seconds(was),
            seconds(turn.audio.len()),
            words::text(&words)
        );
        self.finish_line(&words, from);
        self.log(&line);
    }

    /// Sends `words` as a final transcript line and adds them to the confirmed text.
    fn finish_line(&mut self, words: &[Word], from: usize) {
        let Some(turn) = &mut self.turn else { return };
        let shown = !std::mem::take(&mut turn.shown).is_empty();
        let Some(last) = words.last() else {
            if shown {
                (self.send)(TranscriptResult::clear_interim().into());
            }
            return;
        };
        let text = words::text(words);
        if !turn.confirmed.is_empty() {
            turn.confirmed.push(' ');
        }
        let said = turn.ends_from(turn.confirmed.len(), words);
        turn.said.extend(said);
        turn.confirmed.push_str(&text);
        let line = line(text, true, turn.epoch_ms(from), last.end.saturating_sub(from), self.segments, &self.language);
        self.segments += 1;
        (self.send)(line.into());
    }

    /// Sends the turn's text and its open line, if they changed.
    fn report(&mut self) {
        let Some(turn) = &mut self.turn else { return };
        let now = (turn.text(), turn.confirmed.len());
        if now.0.is_empty() || now == turn.reported {
            return;
        }
        turn.reported = now.clone();
        trace::heard(&self.side, turn.start_ms, turn.word_ends());
        (self.send)(ProviderTurn::Updated { text: now.0, start_ms: turn.start_ms, confirmed: Some(now.1) }.into());
        let open = words::text(&turn.open);
        if !open.is_empty() && open != turn.shown {
            turn.shown = open.clone();
            let line = line(open, false, turn.epoch_ms(turn.base), turn.audio.len(), self.segments, &self.language);
            (self.send)(line.into());
        }
    }

    /// Ends the turn; one with hardly any speech was only noise.
    fn end(&mut self, why: &str) {
        self.recognize_rest();
        let Some(turn) = &mut self.turn else { return };
        self.preroll = turn.audio[turn.audio.len().saturating_sub(PREROLL)..].to_vec();
        if turn.speech < MIN_SPEECH {
            self.log("DROPPED as noise");
            self.turn = None;
            return;
        }
        let (text, open, base) = (turn.text(), std::mem::take(&mut turn.open), turn.base);
        let (start_ms, end_ms) = (turn.start_ms, turn.epoch_ms(turn.speech_end));
        // Text first shown and then taken back is noise the turn has to be closed for, too.
        let started = !turn.reported.0.is_empty() || !text.is_empty();
        self.finish_line(&open, base);
        if started {
            if let Some(turn) = &self.turn {
                trace::heard(&self.side, start_ms, turn.said.clone());
            }
            (self.send)(ProviderTurn::Ended { text: text.clone(), start_ms, end_ms: Some(end_ms) }.into());
        }
        self.log(&format!("END: {why} | \"{text}\""));
        self.turn = None;
    }

    /// One line of the detailed log, which holds what people said: debug level
    /// only. "after speech" is how long ago the speaker was last heard.
    fn log(&self, what: &str) {
        let Some(turn) = &self.turn else { return };
        let since = epoch_ms().saturating_sub(turn.epoch_ms(turn.speech_end));
        log::debug!("{}: {what} | {since} ms after speech", self.name(turn));
    }

    /// When each open word was said, in seconds of the turn, like the cuts and pauses.
    fn log_words(&self) {
        let Some(turn) = self.turn.as_ref().filter(|turn| !turn.open.is_empty()) else { return };
        let words: Vec<String> = turn.open.iter().map(|word| format!("{} {:.2}-{:.2}", word.text, seconds(word.start), seconds(word.end))).collect();
        log::debug!("{}: WORDS | {}", self.name(turn), words.join(" | "));
    }

    /// The same for something the listener noticed: it is told here only once the
    /// running recognition is done, so the line says when it really happened.
    fn log_event(&self, what: &str) {
        let Some(turn) = &self.turn else { return };
        let at = turn.epoch_ms(turn.at());
        let late = epoch_ms().saturating_sub(at);
        log::debug!("{}: {what} | happened at {}, seen here {late} ms later", self.name(turn), clock_time(at));
    }

    fn name(&self, turn: &Turn) -> String {
        match trace::turn_id(&self.side, turn.start_ms) {
            Some(id) => format!("{} speech {} (turn {id})", self.side, turn.number),
            None => format!("{} speech {}", self.side, turn.number),
        }
    }
}

fn line(text: String, is_final: bool, timestamp_ms: u64, samples: usize, segment: u64, language: &Option<String>) -> TranscriptResult {
    TranscriptResult {
        text,
        is_final,
        confidence: if is_final { 0.9 } else { 0.8 },
        timestamp_ms,
        speaker: None,
        language: language.clone(),
        segment_id: Some(format!("buf_{segment}")),
        duration_ms: Some((samples / ms(1)) as u64),
        speaker_tag: None,
    }
}

fn seconds(samples: usize) -> f64 {
    samples as f64 / SAMPLE_RATE as f64
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::pipeline::questions::sentences::{SentenceEvent, SentenceTracker};
    use crate::pipeline::side::turns::{TurnKind, TurnTracker};
    use crate::pipeline::side::Party;

    /// "Hears" each word from when it was said: the audio's samples carry the time.
    struct Script {
        /// What the model writes from the given time (ms of the turn) on: the whole
        /// turn's words with the time each starts at.
        texts: Vec<(usize, Vec<(usize, &'static str)>)>,
        runs: Rc<RefCell<Vec<(f64, bool)>>>,
    }

    impl BufferedModel for Script {
        fn recognize(&mut self, audio: &[f32], _speech: usize, thorough: bool) -> Result<Vec<Word>, String> {
            let (from, to) = (audio[0] as usize, audio[audio.len() - 1] as usize);
            self.runs.borrow_mut().push((seconds(audio.len()), thorough));
            let words = self.texts.iter().rev().find(|(since, _)| *since <= to).map_or(&[][..], |(_, words)| words);
            Ok(words
                .iter()
                .filter(|(at, _)| (from..to).contains(at))
                .map(|(at, word)| Word { text: word.to_string(), start: ms(at - from), end: ms(at - from + 200) })
                .collect())
        }
    }

    struct Heard {
        /// The turn events and what the classifier gets, in order.
        log: Vec<String>,
        /// The final transcript lines.
        lines: Vec<String>,
        runs: Vec<(f64, bool)>,
        /// When each turn started, in ms of the script.
        starts: Vec<u64>,
    }

    const T0: u64 = 1_800_000_000_000;

    enum Then {
        Speech(usize),
        Quiet(usize),
        Say(Cue),
        /// The speaker goes on after so many ms of silence.
        GoOn(usize),
        /// The model is slow: the cues from here on pile up, until it is `Free`.
        Busy,
        Free,
    }
    use Then::*;

    fn verdict(probability: f32) -> Then {
        Say(Cue::Verdict { probability, took_ms: 30 })
    }

    fn hear(texts: Vec<(usize, Vec<(usize, &'static str)>)>, script: Vec<Then>) -> Heard {
        let runs = Rc::new(RefCell::new(Vec::new()));
        let events = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&events);
        let model = Box::new(Script { texts, runs: Rc::clone(&runs) });
        let mut transcriber = Transcriber::new(model, "Them", None, move |event| sink.borrow_mut().push(event));
        transcriber.take(Cue::Start { audio: Vec::new(), start_ms: T0 });
        let (mut at, mut busy) = (0, false);
        let respond = |transcriber: &mut Transcriber, busy: bool| {
            if !busy {
                transcriber.work();
                transcriber.announce();
            }
        };
        for then in script {
            let (speech, length) = match then {
                Speech(length) => (true, length),
                Quiet(length) => (false, length),
                Busy | Free => {
                    busy = matches!(then, Busy);
                    respond(&mut transcriber, busy);
                    continue;
                }
                Say(_) | GoOn(_) => {
                    transcriber.take(match then {
                        Say(cue) => cue,
                        GoOn(silence) => Cue::Resume { silence: ms(silence), at_ms: T0 + (at / ms(1)) as u64 },
                        _ => unreachable!(),
                    });
                    respond(&mut transcriber, busy);
                    continue;
                }
            };
            for _ in 0..ms(length) / WINDOW {
                let window = (0..WINDOW).map(|i| ((at + i) / ms(1)) as f32).collect();
                at += WINDOW;
                transcriber.take(Cue::Audio { window, speech });
                respond(&mut transcriber, busy);
            }
        }
        drop(transcriber);
        let (mut turns, mut sentences) = (TurnTracker::new(Party::Them), SentenceTracker::default());
        let (mut log, mut lines, mut starts) = (Vec::new(), Vec::new(), Vec::new());
        for event in events.take() {
            match event {
                SttEvent::Transcript(line) if line.is_final => lines.push(line.text),
                SttEvent::Turn(report) => {
                    for turn in turns.apply(report) {
                        if turn.kind == TurnKind::Started {
                            starts.push(turn.start_ms - T0);
                        }
                        if !matches!(turn.kind, TurnKind::Started | TurnKind::Updated) {
                            log.push(format!("{:?}: {}", turn.kind, turn.text));
                        }
                        for event in sentences.apply(&turn, 0) {
                            log.push(match event {
                                SentenceEvent::Ready(sentence) => format!("ready {}", sentence.text),
                                SentenceEvent::Grown(sentence) => format!("grown {}", sentence.text),
                                SentenceEvent::Revised(sentence) => format!("revised {}", sentence.text),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        let runs = runs.take();
        Heard { log, lines, runs, starts }
    }

    const END: fn() -> Then = || Say(Cue::End("test"));

    #[test]
    fn a_settled_sentence_goes_to_the_classifier_and_its_audio_is_cut_off() {
        let words = vec![(100, "We"), (400, "have"), (700, "two"), (1_000, "services."), (1_800, "How"), (2_200, "do"), (2_600, "they"), (3_000, "talk?")];
        let heard = hear(vec![(0, words)], vec![Speech(3_300), Say(Cue::Pause), verdict(0.9), Quiet(320), END()]);
        assert_eq!(
            heard.log,
            [
                "ready We have two services.",
                "EagerEnd: We have two services. How do they talk?",
                "ready How do they talk?",
                "Ended: We have two services. How do they talk?",
            ]
        );
        assert_eq!(heard.lines, ["We have two services.", "How do they talk?"]);
        let longest = heard.runs.iter().map(|run| run.0).fold(0.0, f64::max);
        assert!(longest < 2.8, "the buffer went on growing: {:?}", heard.runs);
        assert_eq!(heard.runs.iter().filter(|run| run.1).count(), 1, "the rest is recognized once: {:?}", heard.runs);
    }

    #[test]
    fn a_period_at_an_unfinished_pause_holds_the_sentence_back_until_the_whole_is_said() {
        let paused = vec![(100, "Tell"), (400, "me"), (700, "how"), (1_000, "you"), (1_300, "store.")];
        let mut wrong = paused.clone();
        wrong.extend([(4_000, "Data"), (4_400, "between"), (4_800, "the"), (5_200, "services.")]);
        let right = vec![(100, "Tell"), (400, "me"), (700, "how"), (1_000, "you"), (1_300, "store"), (4_000, "data"), (4_400, "between"), (4_800, "the"), (5_200, "services.")];
        let heard = hear(
            vec![(0, paused), (3_900, wrong), (5_500, right)],
            vec![
                Speech(1_600),
                Say(Cue::Pause),
                verdict(0.1),
                Quiet(2_304),
                GoOn(2_304),
                Speech(1_700),
                Say(Cue::Pause),
                verdict(0.9),
                END(),
            ],
        );
        let whole = "Tell me how you store data between the services.";
        assert_eq!(heard.log, [format!("EagerEnd: {whole}"), format!("ready {whole}"), format!("Ended: {whole}")]);
        assert_eq!(heard.lines, [whole]);
    }

    #[test]
    fn a_speaker_who_goes_on_after_a_finished_turn_continues_the_sentence() {
        let first = vec![(100, "How"), (400, "do"), (700, "you"), (1_000, "test?")];
        let both = vec![(100, "How"), (400, "do"), (700, "you"), (1_000, "test"), (1_900, "your"), (2_300, "services?")];
        let heard = hear(
            vec![(0, first), (2_000, both)],
            vec![Speech(1_300), Say(Cue::Pause), verdict(0.9), Quiet(480), GoOn(480), Speech(800), Say(Cue::Pause), verdict(0.9), END()],
        );
        assert_eq!(
            heard.log,
            [
                "EagerEnd: How do you test?",
                "ready How do you test?",
                "Resumed: How do you test?",
                "EagerEnd: How do you test your services?",
                "grown How do you test your services?",
                "Ended: How do you test your services?",
            ]
        );
    }

    #[test]
    fn an_unfinished_turn_keeps_its_last_sentence_until_it_ends() {
        let heard = hear(vec![(0, vec![(100, "Look"), (500, "at.")])], vec![Speech(800), Say(Cue::Pause), verdict(0.1), Quiet(4_800), END()]);
        assert_eq!(heard.log, ["Ended: Look at.", "ready Look at."]);
    }

    #[test]
    fn a_full_buffer_is_cut_between_words_and_the_turn_goes_on() {
        // A minute without a period: a word every 500 ms, a gap at 20 s.
        let names: Vec<&'static str> = (0..120).map(|i| &*format!("w{i}").leak()).collect();
        let words: Vec<_> = names.iter().enumerate().filter(|(i, _)| *i != 40).map(|(i, name)| (i * 500 + 100, *name)).collect();
        let said = words.iter().map(|(_, word)| *word).collect::<Vec<_>>().join(" ");
        let heard = hear(vec![(0, words)], vec![Speech(60_000), END()]);
        assert_eq!(heard.log, [format!("Ended: {said}"), format!("ready {said}")]);
        assert_eq!(heard.lines.join(" "), said, "no word is lost or repeated");
        assert!(heard.lines[0].ends_with(" w39"), "{}", heard.lines[0]);
        assert!(heard.runs.iter().all(|run| run.0 < 31.0));
    }

    /// `text` said from `from` ms on, a word every 300 ms.
    fn said(text: &'static str, from: usize) -> Vec<(usize, &'static str)> {
        text.split(' ').enumerate().map(|(i, word)| (from + i * 300, word)).collect()
    }

    /// The question waited for 10 s: at every pause the speaker was about to go on.
    #[test]
    fn a_question_doesnt_wait_for_a_speaker_who_never_finishes() {
        let mut words = said("Would you use microservices?", 100);
        words.extend(said("Okay, okay, okay, no, no, no, let's start with a monolith.", 1_600));
        let mut script = vec![Speech(1_312), Say(Cue::Pause), verdict(0.02), Quiet(288), GoOn(288)];
        script.extend([Speech(3_400), Busy, END()]);
        let heard = hear(vec![(0, words)], script);
        assert_eq!(heard.log[0], "ready Would you use microservices?");
        assert_eq!(heard.lines[0], "Would you use microservices?");
        // Cut at the third run that had words after it: the next one is shorter.
        let lengths: Vec<f64> = heard.runs.iter().map(|run| run.0).collect();
        let cut = lengths.windows(2).position(|pair| pair[1] < pair[0]);
        assert_eq!(cut, Some(5), "{lengths:?}");
    }

    #[test]
    fn a_pause_speaks_only_against_the_sentence_end_it_is_at() {
        let word = |text: &str, start: usize, end: usize| Word { text: text.into(), start: ms(start), end: ms(end) };
        let mut turn = Turn::new(1, Vec::new(), T0);
        // From the stress test: a short pause, "Right.", a pause, "Interesting."
        turn.open = vec![word("M.", 700, 780), word("Right.", 1_240, 1_500), word("Interesting.", 2_150, 2_600)];
        turn.pauses = vec![Pause { at: ms(1_000)..ms(1_256), unfinished: true }];
        assert!(turn.unfinished_pause(1).is_some());
        assert!(turn.unfinished_pause(2).is_none(), "the pause is before \"Right.\", not after it");
    }

    /// "with another database which can" + 0.6 s of silence + "fail."
    fn broken_off(then: Vec<Then>) -> Heard {
        let early = said("Sync it with another.", 100);
        let first = said("Sync it with another database which can", 100);
        let mut whole = first.clone();
        whole.extend(said("fail.", 3_000));
        let mut script = vec![Speech(2_240), Say(Cue::Pause), verdict(0.96), Quiet(608), Say(Cue::MayEnd)];
        script.extend(then);
        hear(vec![(0, early), (1_900, first), (2_900, whole)], script)
    }

    #[test]
    fn a_text_that_breaks_off_keeps_the_turn_open_whatever_the_detector_says() {
        let whole = "Sync it with another database which can fail.";
        let heard = broken_off(vec![GoOn(608), Speech(500), Say(Cue::Pause), verdict(0.9), Quiet(608), Say(Cue::MayEnd)]);
        assert_eq!(heard.log, [format!("EagerEnd: {whole}"), format!("ready {whole}"), format!("Ended: {whole}")]);

        let heard = broken_off(vec![END()]);
        let text = "Sync it with another database which can";
        assert_eq!(heard.log, [format!("Ended: {text}"), format!("ready {text}")], "nothing more came");
    }

    #[test]
    fn a_model_without_punctuation_ends_its_turns_all_the_same() {
        let script = vec![Speech(1_312), Say(Cue::Pause), verdict(0.9), Quiet(608), Say(Cue::MayEnd)];
        let heard = hear(vec![(0, said("how do you test", 100))], script);
        assert_eq!(heard.log, ["EagerEnd: how do you test", "ready how do you test", "Ended: how do you test"]);
    }

    /// Where a turn ends goes by the audio, not by when the model gets to it.
    #[test]
    fn a_slow_model_splits_the_turns_where_a_fast_one_does() {
        for slow in [false, true] {
            let mut words = said("Companies create vacancies.", 100);
            words.extend(said("Candidates upload resumes.", 1_700));
            let mut script = if slow { vec![Busy] } else { vec![] };
            script.extend([Speech(960), Say(Cue::Pause), verdict(0.97), Quiet(640), Say(Cue::MayEnd)]);
            script.extend([GoOn(640), Speech(960), Say(Cue::Pause), verdict(0.97), Quiet(608), Say(Cue::MayEnd), END(), Free]);
            let heard = hear(vec![(0, words)], script);
            let ended: Vec<_> = heard.log.iter().filter(|line| line.starts_with("Ended")).collect();
            assert_eq!(ended, ["Ended: Companies create vacancies.", "Ended: Candidates upload resumes."], "slow: {slow}");
            assert_eq!(heard.starts, [0, 1_300], "the second one starts with the pre-roll");
        }
    }

    #[test]
    fn a_sentence_isnt_announced_when_the_speaker_has_already_gone_on() {
        let mut words = said("They go on processing new.", 100);
        words.extend(said("requests", 2_000));
        let script = |late: bool| {
            let mut script = vec![Speech(1_600)];
            script.extend(late.then_some(Busy));
            script.extend([Say(Cue::Pause), verdict(0.99), Quiet(320), GoOn(320), Free, Speech(200), Busy, END()]);
            script
        };
        assert!(hear(vec![(0, words.clone())], script(false)).log[0].starts_with("EagerEnd"));
        assert!(hear(vec![(0, words)], script(true)).log[0].starts_with("Ended"));
    }

    /// Two questions from the stress tests waited 5 s and more like this.
    #[test]
    fn a_question_goes_on_after_a_second_of_silence_whatever_the_detector_says() {
        let words = said("What if the broker goes down? And the database?", 100);
        let quiet = |ms: usize| hear(vec![(0, words.clone())], vec![Speech(2_912), Say(Cue::Pause), verdict(0.13), Quiet(ms), Busy, END()]);
        let whole = "What if the broker goes down? And the database?";
        assert_eq!(
            quiet(1_100).log,
            ["ready What if the broker goes down?", &format!("EagerEnd: {whole}"), "ready And the database?", &format!("Ended: {whole}")]
        );
        assert!(quiet(900).log[1].starts_with("Ended"), "too early");
    }

    #[test]
    fn a_question_that_goes_on_after_all_is_put_right() {
        let first = said("Did you use it?", 100);
        let mut whole = said("Did you use it", 100);
        whole.extend(said("in your project?", 2_700));
        let mut script = vec![Speech(1_312), Say(Cue::Pause), verdict(0.1), Quiet(1_312), GoOn(1_312)];
        script.extend([Speech(960), Say(Cue::Pause), verdict(0.9), Quiet(608), Say(Cue::MayEnd)]);
        let heard = hear(vec![(0, first), (2_700, whole)], script);
        assert_eq!(heard.log[..3], ["EagerEnd: Did you use it?", "ready Did you use it?", "Resumed: Did you use it?"]);
        assert!(heard.log.contains(&"grown Did you use it in your project?".into()), "{:?}", heard.log);
    }

    #[test]
    fn a_long_sentence_is_cut_at_a_pause_but_isnt_over() {
        // A word every 500 ms, 24 s; a pause after 12 s.
        let names: Vec<&'static str> = (0..44).map(|i| &*format!("w{i}{}", if i == 43 { "." } else { "" }).leak()).collect();
        let words: Vec<_> = names.iter().enumerate().map(|(i, name)| (i * 500 + 100 + if i < 24 { 0 } else { 500 }, *name)).collect();
        let whole = names.join(" ");
        let script = vec![Speech(12_000), Say(Cue::Pause), verdict(0.1), Quiet(480), GoOn(480), Speech(9_984), Say(Cue::Pause), verdict(0.9), END()];
        let heard = hear(vec![(0, words)], script);
        assert_eq!(heard.log, [format!("EagerEnd: {whole}"), format!("ready {whole}"), format!("Ended: {whole}")]);
        assert_eq!(heard.lines.join(" "), whole, "no word is lost or repeated");
        assert!(heard.lines[0].ends_with(" w23"), "{}", heard.lines[0]);
        assert!(heard.runs.iter().all(|run| run.0 < 16.0), "{:?}", heard.runs);
    }

    #[test]
    fn a_noise_after_the_turn_is_no_turn() {
        let words = said("How do you test?", 100);
        let mut script = vec![Speech(1_312), Say(Cue::Pause), verdict(0.9), Quiet(640), Say(Cue::MayEnd)];
        script.extend([GoOn(640), Speech(64), Say(Cue::Pause), verdict(0.9), Quiet(608), Say(Cue::MayEnd), END()]);
        let heard = hear(vec![(0, words)], script);
        assert_eq!(heard.log.last().unwrap(), "Ended: How do you test?");
        assert_eq!(heard.starts, [0]);
    }

    #[test]
    fn a_model_that_stops_writing_doesnt_make_the_buffer_grow() {
        let names: Vec<&'static str> = (0..50).map(|i| &*format!("w{i}").leak()).collect();
        let words: Vec<_> = names.iter().enumerate().map(|(i, name)| (i * 500 + 100, *name)).collect();
        let heard = hear(vec![(0, words), (25_000, Vec::new())], vec![Speech(60_000), END()]);
        assert!(heard.runs.iter().all(|run| run.0 < 31.0), "{:?}", heard.runs.iter().map(|run| run.0).fold(0.0, f64::max));
        assert!(heard.lines.join(" ").starts_with("w0 w1 w2 "));
    }

    #[test]
    fn speech_the_model_hears_nothing_in_leaves_no_turn() {
        let heard = hear(vec![], vec![Speech(960), Say(Cue::Pause), verdict(0.9), Quiet(320), END()]);
        assert!(heard.log.is_empty() && heard.lines.is_empty());
    }
}
