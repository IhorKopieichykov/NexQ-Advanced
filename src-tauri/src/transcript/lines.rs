//! The lines of the transcript. The rules:
//! - a line is known by its id: hearing it again replaces it where it stands;
//! - an interim that extends a final line only waits next to it
//!   ([`Line::pending_text`]), so the final words are never lost;
//! - an interim nobody updates disappears after [`INTERIM_LIFETIME_MS`]: not
//!   every interim gets a final. A final that comes later still adds the line.

use std::collections::HashMap;

use crate::pipeline::side::Party;

use super::people::Voice;

/// How long interim words stay without an update.
pub const INTERIM_LIFETIME_MS: u64 = 10_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub id: String,
    pub text: String,
    pub party: Party,
    /// Who the recognizer says it is; [`super::Transcript`] knows who it is shown as.
    pub voice: Voice,
    pub timestamp_ms: u64,
    pub is_final: bool,
    pub confidence: f32,
    /// The whole line with the interim words that extend its final `text`.
    pub pending_text: Option<String>,
    /// When its final words last changed; 0 before the first final.
    pub spoke_ms: u64,
}

/// Which lines an action touched, by id. New lines go to the end.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Touched {
    pub changed: Vec<String>,
    pub removed: Vec<String>,
}

#[derive(Default)]
pub struct Lines {
    lines: Vec<Line>,
    /// When each open interim last changed.
    interim_at: HashMap<String, u64>,
}

impl Lines {
    /// In the order they appeared.
    pub fn all(&self) -> &[Line] {
        &self.lines
    }

    /// Take a line as heard at `now_ms`. An interim without words takes back
    /// what is not confirmed.
    pub fn hear(&mut self, line: Line, now_ms: u64) -> Touched {
        if !line.is_final && line.text.is_empty() {
            return self.withdraw(&line.id);
        }
        let id = line.id.clone();
        if line.is_final {
            self.interim_at.remove(&id);
        } else {
            self.interim_at.insert(id.clone(), now_ms);
        }
        match self.lines.iter_mut().rfind(|known| known.id == id) {
            Some(known) if known.is_final && !line.is_final => known.pending_text = Some(line.text),
            Some(known) => {
                let unchanged = known.is_final && known.text == line.text;
                let spoke_ms = if unchanged || !line.is_final { known.spoke_ms } else { now_ms };
                *known = Line { spoke_ms, ..line };
            }
            None => {
                let spoke_ms = if line.is_final { now_ms } else { 0 };
                self.lines.push(Line { spoke_ms, ..line });
            }
        }
        Touched { changed: vec![id], removed: Vec::new() }
    }

    /// Drop the interim words not updated for [`INTERIM_LIFETIME_MS`].
    pub fn drop_stale(&mut self, now_ms: u64) -> Touched {
        let stale: Vec<String> = self
            .interim_at
            .iter()
            .filter(|(_, &at)| now_ms.saturating_sub(at) >= INTERIM_LIFETIME_MS)
            .map(|(id, _)| id.clone())
            .collect();
        let mut touched = Touched::default();
        for id in stale {
            let one = self.withdraw(&id);
            touched.changed.extend(one.changed);
            touched.removed.extend(one.removed);
        }
        touched
    }

    /// Nothing more will come for the open lines of `party`: they are final as
    /// they stand.
    pub fn commit_open(&mut self, party: Party) -> Touched {
        let mut touched = Touched::default();
        for line in self.lines.iter_mut().filter(|line| line.party == party) {
            if let Some(text) = line.pending_text.take() {
                line.text = text;
            } else if line.is_final {
                continue;
            }
            line.is_final = true;
            self.interim_at.remove(&line.id);
            touched.changed.push(line.id.clone());
        }
        touched
    }

    /// Take back the interim words of a line; one that was never final goes.
    fn withdraw(&mut self, id: &str) -> Touched {
        let mut touched = Touched::default();
        if self.interim_at.remove(id).is_none() {
            return touched;
        }
        let Some(at) = self.lines.iter().rposition(|line| line.id == id) else {
            return touched;
        };
        if self.lines[at].is_final {
            self.lines[at].pending_text = None;
            touched.changed.push(id.to_string());
        } else {
            self.lines.remove(at);
            touched.removed.push(id.to_string());
        }
        touched
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEM: &str = "them_1_acc_1";
    const YOU: &str = "you_1_acc_1";

    fn line(id: &str, text: &str, is_final: bool) -> Line {
        Line {
            id: id.into(),
            text: text.into(),
            party: if id.starts_with("you") { Party::You } else { Party::Them },
            timestamp_ms: 1_000,
            is_final,
            confidence: 0.9,
            pending_text: None,
            voice: Voice::new("them", None),
            spoke_ms: 0,
        }
    }

    fn changed(ids: &[&str]) -> Touched {
        Touched { changed: ids.iter().map(|id| id.to_string()).collect(), removed: Vec::new() }
    }

    fn removed(ids: &[&str]) -> Touched {
        Touched { changed: Vec::new(), removed: ids.iter().map(|id| id.to_string()).collect() }
    }

    /// Each line as (text, final, pending).
    fn seen(lines: &Lines) -> Vec<(&str, bool, Option<&str>)> {
        lines.all().iter().map(|l| (l.text.as_str(), l.is_final, l.pending_text.as_deref())).collect()
    }

    #[test]
    fn a_final_replaces_its_interim_and_a_grown_one_stays_in_place() {
        let mut lines = Lines::default();
        assert_eq!(lines.hear(line(THEM, "We", false), 0), changed(&[THEM]));
        lines.hear(line(THEM, "We ship", true), 1);
        lines.hear(line(YOU, "other", true), 2);
        lines.hear(line(THEM, "We ship on Friday", true), 3);
        assert_eq!(seen(&lines), [("We ship on Friday", true, None), ("other", true, None)]);
    }

    #[test]
    fn interim_words_wait_next_to_the_final_line_they_extend() {
        let mut lines = Lines::default();
        lines.hear(line(THEM, "We ship", true), 0);
        assert_eq!(lines.hear(line(THEM, "We ship on fri", false), 1), changed(&[THEM]));
        assert_eq!(seen(&lines), [("We ship", true, Some("We ship on fri"))]);
        lines.hear(line(THEM, "We ship on Friday.", true), 2);
        assert_eq!(seen(&lines), [("We ship on Friday.", true, None)]);
    }

    #[test]
    fn an_empty_interim_takes_back_only_what_is_not_confirmed() {
        let mut lines = Lines::default();
        lines.hear(line(THEM, "Confirmed.", true), 0);
        lines.hear(line(THEM, "Confirmed. Maybe", false), 1);
        lines.hear(line(YOU, "Unconfirmed", false), 1);
        assert_eq!(lines.hear(line(THEM, "", false), 2), changed(&[THEM]));
        assert_eq!(lines.hear(line(YOU, "", false), 2), removed(&[YOU]));
        assert_eq!(seen(&lines), [("Confirmed.", true, None)]);
        // Nothing left to take back.
        assert_eq!(lines.hear(line(YOU, "", false), 3), Touched::default());
        assert_eq!(lines.hear(line(THEM, "", false), 3), Touched::default());

        lines.hear(line(THEM, "Confirmed. Yes.", true), 4);
        assert_eq!(seen(&lines), [("Confirmed. Yes.", true, None)]);
    }

    #[test]
    fn an_interim_no_final_followed_disappears_once_its_time_is_up() {
        let mut lines = Lines::default();
        lines.hear(line(YOU, "Good", false), 0);
        assert_eq!(lines.drop_stale(INTERIM_LIFETIME_MS - 1), Touched::default());
        assert_eq!(lines.drop_stale(INTERIM_LIFETIME_MS), removed(&[YOU]));
        assert!(lines.all().is_empty());
        assert_eq!(lines.drop_stale(INTERIM_LIFETIME_MS * 2), Touched::default());
    }

    #[test]
    fn an_update_gives_an_interim_its_whole_time_again() {
        let mut lines = Lines::default();
        lines.hear(line(YOU, "Good", false), 0);
        lines.hear(line(YOU, "Good morning", false), INTERIM_LIFETIME_MS - 1);
        assert_eq!(lines.drop_stale(INTERIM_LIFETIME_MS + 1), Touched::default());
        assert_eq!(seen(&lines), [("Good morning", false, None)]);
    }

    #[test]
    fn stale_words_leave_the_final_line_they_extended() {
        let mut lines = Lines::default();
        lines.hear(line(THEM, "We ship", true), 0);
        lines.hear(line(THEM, "We ship on fri", false), 1);
        assert_eq!(lines.drop_stale(INTERIM_LIFETIME_MS + 1), changed(&[THEM]));
        assert_eq!(seen(&lines), [("We ship", true, None)]);
    }

    #[test]
    fn a_final_that_comes_after_its_interim_was_dropped_adds_the_line_for_good() {
        let mut lines = Lines::default();
        lines.hear(line(THEM, "We ship", true), 0);
        lines.hear(line(YOU, "Good", false), 0);
        lines.drop_stale(INTERIM_LIFETIME_MS);
        lines.hear(line(YOU, "Good morning", true), INTERIM_LIFETIME_MS + 1);
        assert_eq!(lines.drop_stale(INTERIM_LIFETIME_MS * 5), Touched::default());
        assert_eq!(seen(&lines), [("We ship", true, None), ("Good morning", true, None)]);
    }

    #[test]
    fn committing_a_side_makes_its_open_words_final() {
        let mut lines = Lines::default();
        lines.hear(line(THEM, "We ship", true), 0);
        lines.hear(line(THEM, "We ship today", false), 0);
        lines.hear(line("them_1_acc_2", "And", false), 0);
        lines.hear(line(YOU, "Sure", false), 0);
        assert_eq!(lines.commit_open(Party::Them), changed(&[THEM, "them_1_acc_2"]));
        assert_eq!(seen(&lines), [("We ship today", true, None), ("And", true, None), ("Sure", false, None)]);
        // Committed words never go stale; the other side's still do.
        assert_eq!(lines.drop_stale(INTERIM_LIFETIME_MS), removed(&[YOU]));
        assert_eq!(lines.commit_open(Party::Them), Touched::default());
    }
}
