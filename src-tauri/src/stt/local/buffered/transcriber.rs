//! Turns the cues of a side into text. The audio of the open turn is recognized
//! again and again, so the model can still correct itself; a sentence that came
//! out the same twice, with others after it, is confirmed and its audio is cut
//! off. A cut never ends the turn, only the [`Listener`](super::listener) does.

use std::ops::Range;

use super::listener::Cue;
use super::words::{self, Seam};
use super::change::change;
use super::{BufferedModel, Word};
use crate::pipeline::trace;
use crate::stt::provider::{ProviderTurn, SttEvent, TranscriptResult};
use crate::stt::time::{clock_time, epoch_ms, ms, SAMPLE_RATE};
use crate::stt::vad::WINDOW;

/// Speech a turn needs before it is recognized for the first time.
const FIRST_RUN_AFTER: usize = ms(300);
/// New audio between two runs.
const RUN_EVERY: usize = ms(600);
/// The same after a run that wrote nothing: the first words are a moment away.
const EMPTY_RETRY: usize = ms(150);
/// Only a safeguard: speech without a sentence end is cut here all the same.
const MAX_BUFFER: usize = ms(30_000);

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
    /// Runs since the last cut, and since when a sentence end has been held back.
    runs: usize,
    held_since: Option<u64>,
    /// The words of the last run.
    open: Vec<Word>,
    seam: Option<Seam>,
    /// Pauses at which the detector said the speaker hadn't finished.
    unfinished: Vec<Range<usize>>,
    last_run_at: Option<usize>,
    spoke_since_run: bool,
    /// The speaker is quiet and the rest of their words isn't recognized yet.
    rest_due: bool,
    /// The detector's last answer, while the pause lasts.
    finished: Option<bool>,
    eager: bool,
    reported: (String, usize),
    shown: String,
}

impl Turn {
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

    fn run_due(&self) -> bool {
        if self.rest_due || !self.spoke_since_run {
            return self.rest_due;
        }
        match self.last_run_at {
            None => self.speech >= FIRST_RUN_AFTER,
            Some(at) => self.at() - at >= if self.open.is_empty() && self.confirmed.is_empty() { EMPTY_RETRY } else { RUN_EVERY },
        }
    }

    /// Whether the words around the sentence end lie around a pause at which the
    /// speaker hadn't finished: the model tends to put a period there.
    fn ends_at_unfinished_pause(&self, end: usize) -> bool {
        let (before, after) = (&self.open[end - 1], &self.open[end]);
        let slack = ms(300);
        self.unfinished.iter().any(|pause| before.start < pause.start + slack && after.start + slack > pause.end)
    }
}

pub struct Transcriber<'a> {
    model: Box<dyn BufferedModel>,
    send: Box<dyn FnMut(SttEvent) + 'a>,
    /// Whose speech it is, for the log.
    side: String,
    language: Option<String>,
    turn: Option<Turn>,
    turns: u64,
    segments: u64,
}

impl<'a> Transcriber<'a> {
    pub fn new(model: Box<dyn BufferedModel>, side: &str, language: Option<String>, send: impl FnMut(SttEvent) + 'a) -> Self {
        Self { model, send: Box::new(send), side: side.into(), language, turn: None, turns: 0, segments: 0 }
    }

    /// Takes the next cue. An end recognizes what is left first.
    pub fn take(&mut self, cue: Cue) {
        if let Cue::Start { audio, start_ms } = cue {
            self.turns += 1;
            log::debug!("{} speech {}: START at {}", self.side, self.turns, clock_time(start_ms));
            self.turn = Some(Turn {
                number: self.turns,
                start_ms,
                audio,
                base: 0,
                speech: 0,
                speech_end: 0,
                confirmed: String::new(),
                said: Vec::new(),
                runs: 0,
                held_since: None,
                open: Vec::new(),
                seam: None,
                unfinished: Vec::new(),
                last_run_at: None,
                spoke_since_run: false,
                rest_due: false,
                finished: None,
                eager: false,
                reported: Default::default(),
                shown: String::new(),
            });
            return;
        }
        let Some(turn) = &mut self.turn else { return };
        match cue {
            Cue::Start { .. } => {}
            Cue::Audio { window, speech } => {
                turn.audio.extend_from_slice(&window);
                if speech {
                    turn.speech += WINDOW;
                    turn.speech_end = turn.at();
                    turn.spoke_since_run = true;
                }
            }
            Cue::Pause => {
                turn.rest_due = turn.spoke_since_run;
            }
            Cue::Verdict { probability, took_ms } => {
                let finished = probability >= super::smart_turn::FINISHED;
                turn.finished = Some(finished);
                trace::sample("smart turn", took_ms);
                let verdict = if finished { "finished" } else { "not finished" };
                self.log_event(&format!("PAUSE, the turn detector says {verdict} ({probability:.2}), it took {took_ms} ms"));
            }
            Cue::Resume { silence } => {
                if turn.finished.take() == Some(false) {
                    turn.unfinished.push(turn.at() - silence..turn.at());
                }
                turn.rest_due = false;
                if std::mem::take(&mut turn.eager) {
                    (self.send)(ProviderTurn::Resumed.into());
                }
                self.log_event(&format!("RESUMED after {} ms of silence", silence / ms(1)));
            }
            Cue::End(why) => self.end(why),
            Cue::Discard => {
                self.log("DROPPED as noise");
                self.turn = None;
            }
        }
    }

    /// Does what is due after the cues so far: at most one run of the model.
    pub fn work(&mut self) {
        let Some(turn) = &self.turn else { return };
        if turn.run_due() {
            self.run();
        }
        let Some(turn) = &mut self.turn else { return };
        // A finished turn's last sentence goes on at once; the turn stays open
        // for a moment in case the speaker does.
        if turn.finished == Some(true) && !turn.eager && !turn.spoke_since_run && !turn.text().is_empty() {
            turn.eager = true;
            let report = ProviderTurn::EagerEnd { text: turn.text(), start_ms: turn.start_ms, end_ms: Some(turn.epoch_ms(turn.speech_end)) };
            trace::heard(&self.side, turn.start_ms, turn.word_ends());
            (self.send)(report.into());
            self.log("PROBABLY OVER: the last sentence goes on, the turn stays open");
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
        let result = self.model.recognize(&turn.audio, thorough);
        let took = started.elapsed().as_millis() as u64;
        turn.runs += 1;
        trace::sample(format!("stt run ({})", self.side), took);
        let what = format!("RUN{} | audio {:.1} s, took {took} ms, the text is {} ms old", if thorough { " of the rest" } else { "" }, seconds(turn.audio.len()), behind + took);
        let mut new = match result {
            Ok(words) => words,
            Err(error) => {
                log::warn!("{} speech {}: the model failed: {error}", self.side, turn.number);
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
        if new.len() < turn.open.len() && words::looks_collapsed(new.len(), turn.audio.len()) {
            self.log(&format!("{what} | COLLAPSED, the earlier text stays | \"{new_text}\""));
            return;
        }
        let line = format!("{what} | {} | \"{new_text}\"", change(&old_text, &new_text));
        let old = std::mem::replace(&mut turn.open, new);
        self.log(&line);
        self.settle(&old);
        self.report();
    }

    /// Confirms the sentences that `old`, the words of the run before, has as well.
    fn settle(&mut self, old: &[Word]) {
        let Some(turn) = &self.turn else { return };
        let ends = words::settled_ends(old, &turn.open);
        if let Some(&end) = ends.iter().rev().find(|&&end| !turn.ends_at_unfinished_pause(end)) {
            let cut = words::cut_between(&turn.audio, turn.base, &turn.open[end - 1], &turn.open[end]);
            self.confirm(end, cut, "the same twice");
        } else if !ends.is_empty() {
            let held: Vec<String> = ends.iter().map(|&end| format!("\"{}\"", turn.open[end - 1].text)).collect();
            let now = epoch_ms();
            let since = turn.held_since.unwrap_or(now);
            if let Some(turn) = &mut self.turn {
                turn.held_since = Some(since);
            }
            self.log(&format!(
                "WAITING for {} ms: a settled sentence ends (after {}) at a pause where the speaker hadn't finished",
                now.saturating_sub(since),
                held.join(", ")
            ));
        }
        let Some(turn) = &self.turn else { return };
        if turn.audio.len() < MAX_BUFFER {
            return;
        }
        // No sentence end in all this: cut at the widest gap between settled
        // words of the second half, or wherever it is quiet.
        let half = turn.base + turn.audio.len() / 2;
        let same = words::agreed(old, &turn.open).min(turn.open.len().saturating_sub(1));
        let gap = (1..=same)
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
        turn.unfinished.retain(|pause| pause.end > cut);
        turn.audio.drain(..cut - turn.base);
        let from = std::mem::replace(&mut turn.base, cut);
        let line = format!(
            "CONFIRMED, {why} | {} ms after its last word, {} runs, held back {} ms | cut at {:.2} s, buffer {:.1} -> {:.1} s | \"{}\"",
            words.last().map_or(0, |word| epoch_ms().saturating_sub(turn.epoch_ms(word.end))),
            std::mem::take(&mut turn.runs),
            turn.held_since.take().map_or(0, |since| epoch_ms().saturating_sub(since)),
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

    fn end(&mut self, why: &str) {
        let Some(turn) = &mut self.turn else { return };
        if turn.spoke_since_run {
            turn.rest_due = true;
            self.run();
        }
        let Some(turn) = &mut self.turn else { return };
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
        fn recognize(&mut self, audio: &[f32], thorough: bool) -> Result<Vec<Word>, String> {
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
    }

    enum Then {
        Speech(usize),
        Quiet(usize),
        Say(Cue),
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
        transcriber.take(Cue::Start { audio: Vec::new(), start_ms: 1_800_000_000_000 });
        let mut at = 0;
        for then in script {
            let (speech, length) = match then {
                Speech(length) => (true, length),
                Quiet(length) => (false, length),
                Say(cue) => {
                    transcriber.take(cue);
                    transcriber.work();
                    continue;
                }
            };
            for _ in 0..ms(length) / WINDOW {
                let window = (0..WINDOW).map(|i| ((at + i) / ms(1)) as f32).collect();
                at += WINDOW;
                transcriber.take(Cue::Audio { window, speech });
                transcriber.work();
            }
        }
        drop(transcriber);
        let (mut turns, mut sentences) = (TurnTracker::new(Party::Them), SentenceTracker::default());
        let (mut log, mut lines) = (Vec::new(), Vec::new());
        for event in events.take() {
            match event {
                SttEvent::Transcript(line) if line.is_final => lines.push(line.text),
                SttEvent::Turn(report) => {
                    for turn in turns.apply(report) {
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
        Heard { log, lines, runs }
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
                Say(Cue::Resume { silence: ms(2_304) }),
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
            vec![Speech(1_300), Say(Cue::Pause), verdict(0.9), Quiet(480), Say(Cue::Resume { silence: ms(480) }), Speech(800), Say(Cue::Pause), verdict(0.9), END()],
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

    #[test]
    fn speech_the_model_hears_nothing_in_leaves_no_turn() {
        let heard = hear(vec![], vec![Speech(960), Say(Cue::Pause), verdict(0.9), Quiet(320), END()]);
        assert!(heard.log.is_empty() && heard.lines.is_empty());
    }
}
