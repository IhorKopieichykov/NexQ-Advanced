//! Pieces of the detailed speech log: how a run of a model differs from the one
//! before, and times as the log writes them.

use chrono::TimeZone;

/// How a run's text compares to that of the run before.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Change {
    /// The first text.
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

/// Epoch ms as the log's own local time.
pub(crate) fn clock_time(epoch_ms: u64) -> String {
    match chrono::Local.timestamp_millis_opt(epoch_ms as i64) {
        chrono::LocalResult::Single(time) => time.format("%H:%M:%S%.3f").to_string(),
        _ => format!("{epoch_ms} ms"),
    }
}

#[cfg(test)]
mod tests {
    use super::change as between;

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
}
