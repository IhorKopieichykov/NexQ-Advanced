//! What the recognizer did with every segment, for the detailed log: when the
//! segment started, each run of the model with the text it gave and how that
//! differs from the run before, and why the segment closed. A run whose text
//! is the same or empty goes nowhere else, so only this log shows it.
//!
//! The lines hold what people said: they are written at debug level only.

use chrono::TimeZone;

/// How a run's text compares to the last text of its segment.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Change {
    /// The segment's first text.
    New,
    Same,
    /// Only punctuation or letter case.
    Marks,
    /// Words were added at the end, the earlier ones stand.
    Added(String),
    /// The part that was rewritten, before and after.
    Changed(String, String),
    Empty,
}

impl Change {
    fn between(old: &str, new: &str) -> Self {
        if new.is_empty() {
            return Self::Empty;
        }
        if old.is_empty() {
            return Self::New;
        }
        if old == new {
            return Self::Same;
        }
        let (before, after) = (words(old), words(new));
        let same = |(a, b): &(&(String, &str), &(String, &str))| a.0 == b.0;
        let head = before.iter().zip(&after).take_while(same).count();
        if head == before.len() && head == after.len() {
            return Self::Marks;
        }
        let tail = before[head..].iter().rev().zip(after[head..].iter().rev()).take_while(same).count();
        let was = join(&before[head..before.len() - tail]);
        let now = join(&after[head..after.len() - tail]);
        if head == before.len() {
            Self::Added(now)
        } else {
            Self::Changed(was, now)
        }
    }

    fn describe(&self) -> String {
        match self {
            Self::New => "NEW".into(),
            Self::Same => "SAME".into(),
            Self::Marks => "MARKS".into(),
            Self::Added(now) => format!("ADDED +\"{now}\""),
            Self::Changed(was, now) => format!("CHANGED \"{was}\" -> \"{now}\""),
            Self::Empty => "EMPTY".into(),
        }
    }
}

/// What is different in `new`, in words for the log.
pub(crate) fn change(old: &str, new: &str) -> String {
    Change::between(old, new).describe()
}

/// The words of `text`, each with the form it is compared by.
fn words(text: &str) -> Vec<(String, &str)> {
    text.split_whitespace()
        .map(|word| (word.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect(), word))
        .filter(|(norm, _): &(String, &str)| !norm.is_empty())
        .collect()
}

fn join(words: &[(String, &str)]) -> String {
    words.iter().map(|(_, word)| *word).collect::<Vec<_>>().join(" ")
}

/// One run of the model over the segment so far.
pub(super) struct Run<'a> {
    /// Its text becomes the segment's final one.
    pub final_pass: bool,
    pub audio_ms: u64,
    pub took_ms: u64,
    /// How old the newest audio was when the run started.
    pub behind_ms: u64,
    pub text: Result<&'a str, &'a str>,
}

/// Where a segment's final text came from.
pub(super) enum Source {
    LastRun,
    /// Nothing was said since the last run, so there was no other.
    Reused,
    /// The last run failed or wrote less than the one before.
    Earlier,
}

#[derive(Default)]
struct Tally {
    runs: u32,
    changed: u32,
    same: u32,
    empty: u32,
    failed: u32,
}

pub(super) struct SegmentLog {
    /// Whose speech it is; `None` logs nothing (clips and voice notes).
    side: Option<String>,
    /// Counts every segment, also those without text.
    number: u64,
    tally: Tally,
    text: String,
    #[cfg(test)]
    pub lines: Vec<String>,
}

impl SegmentLog {
    pub(super) fn new(side: Option<String>) -> Self {
        Self {
            side,
            number: 0,
            tally: Tally::default(),
            text: String::new(),
            #[cfg(test)]
            lines: Vec::new(),
        }
    }

    fn on(&self) -> bool {
        self.side.is_some() && (cfg!(test) || log::log_enabled!(log::Level::Debug))
    }

    fn write(&mut self, what: String) {
        let line = format!("{} seg {} {what}", self.side.as_deref().unwrap_or_default(), self.number);
        log::debug!("{line}");
        #[cfg(test)]
        self.lines.push(line);
    }

    /// `start_ms` is also the start of the turn made from the segment.
    pub(super) fn start(&mut self, start_ms: u64) {
        self.number += 1;
        self.tally = Tally::default();
        self.text.clear();
        if self.on() {
            self.write(format!("START at {}", clock_time(start_ms)));
        }
    }

    pub(super) fn run(&mut self, run: Run<'_>) {
        if !self.on() {
            return;
        }
        self.tally.runs += 1;
        let what = match run.text {
            Err(error) => {
                self.tally.failed += 1;
                format!("FAILED {error}")
            }
            Ok(text) => {
                let change = Change::between(&self.text, text);
                match change {
                    Change::Same => self.tally.same += 1,
                    Change::Empty => self.tally.empty += 1,
                    _ => self.tally.changed += 1,
                }
                if !text.is_empty() {
                    self.text = text.to_string();
                }
                change.describe()
            }
        };
        let mut line = format!(
            "#{}{} {what} | audio {}, took {} ms, {} ms behind",
            self.tally.runs,
            if run.final_pass { " FINAL" } else { "" },
            seconds(run.audio_ms),
            run.took_ms,
            run.behind_ms,
        );
        if let Some(text) = run.text.ok().filter(|text| !text.is_empty()) {
            line.push_str(&format!(" | \"{text}\""));
        }
        self.write(line);
    }

    /// The run's text didn't reach the screen: the reader of the results is behind.
    pub(super) fn not_shown(&mut self) {
        if self.on() {
            self.write(format!("#{} NOT SHOWN: the result queue is full", self.tally.runs));
        }
    }

    pub(super) fn close(&mut self, why: &str, audio_ms: u64, speech_ms: u64, source: Source, text: &str) {
        if !self.on() {
            return;
        }
        let Tally { runs, changed, same, empty, failed } = self.tally;
        let source = match source {
            Source::LastRun => "the last run",
            Source::Reused => "the last run, reused: nothing new was said",
            Source::Earlier => "an earlier run: the last one was worse",
        };
        let text = if text.is_empty() { "no text".to_string() } else { format!("\"{text}\"") };
        self.write(format!(
            "CLOSE: {why} | audio {}, speech {} | {runs} runs: {changed} changed, {same} same, {empty} empty, {failed} failed | final from {source} | {text}",
            seconds(audio_ms),
            seconds(speech_ms),
        ));
    }

    /// Too little speech: never became text.
    pub(super) fn discard(&mut self, speech_ms: u64) {
        if self.on() {
            self.write(format!("DROPPED as noise: only {speech_ms} ms of speech"));
        }
    }
}

fn seconds(ms: u64) -> String {
    format!("{:.1} s", ms as f64 / 1000.0)
}

/// Epoch ms as the log's own local time.
pub(crate) fn clock_time(epoch_ms: u64) -> String {
    match chrono::Local.timestamp_millis_opt(epoch_ms as i64) {
        chrono::LocalResult::Single(time) => time.format("%H:%M:%S%.3f").to_string(),
        _ => format!("{epoch_ms} ms"),
    }
}

#[cfg(test)]
mod tests {
    use super::{change as between, *};

    #[test]
    fn a_change_names_only_what_is_different() {
        assert_eq!(between("", "Seven."), "NEW");
        assert_eq!(between("Oh wow.", "Oh wow."), "SAME");
        assert_eq!(between("Oh wow.", "oh, WOW"), "MARKS");
        assert_eq!(between("Oh wow.", ""), "EMPTY");
        assert_eq!(between("How did", "How did you optimize?"), "ADDED +\"you optimize?\"");
        assert_eq!(between("What did you user for?", "What did you use Rabbit MQ for?"), "CHANGED \"user\" -> \"use Rabbit MQ\"");
        assert_eq!(between("one two three", "one three"), "CHANGED \"two\" -> \"\"");
        assert_eq!(between("Тридцять чотири", "30 чотири"), "CHANGED \"Тридцять\" -> \"30\"");
    }

    #[test]
    fn a_repeated_word_is_not_counted_from_both_ends() {
        assert_eq!(between("okay", "okay okay"), "ADDED +\"okay\"");
        assert_eq!(between("okay okay", "okay"), "CHANGED \"okay\" -> \"\"");
    }

    #[test]
    fn without_a_side_nothing_is_written() {
        let mut log = SegmentLog::new(None);
        log.start(0);
        log.discard(10);
        assert!(log.lines.is_empty());
    }
}
