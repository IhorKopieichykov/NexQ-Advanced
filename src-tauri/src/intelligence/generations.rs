//! What the models are writing for the user, each under its own request id and
//! with its own cancel token: stopping or ending one never touches another.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::ai_runs::{LiveBusy, LiveGate, LiveTarget};
use crate::llm::provider::CancelToken;
use crate::pipeline::trace::{self, Asker};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// An answer of the running meeting. How many run at once is up to its queue.
    Live,
    /// What the user asked for elsewhere, e.g. about a past meeting: one at a time.
    Asked,
    /// The automatic summary. No answer waits for it or is refused because of it.
    Background,
}

struct Running {
    kind: Kind,
    cancel_token: Arc<CancelToken>,
}

/// The generations on their way, by request id.
#[derive(Default, Clone)]
pub struct Generations(Arc<Mutex<HashMap<String, Running>>>);

/// Held while a generation runs; dropping it, on any way out, forgets it.
pub struct Generation {
    id: String,
    generations: Generations,
    cancel_token: Arc<CancelToken>,
    /// Tells `ai_runs` a live answer runs, so notes, chats and the brief on
    /// the same local server wait or stop. An atomic add: no added latency.
    _live: Option<LiveBusy>,
    _running: Option<trace::Running>,
}

impl Generation {
    /// Fires when this generation is stopped.
    pub fn cancel_token(&self) -> Arc<CancelToken> {
        self.cancel_token.clone()
    }
}

impl Drop for Generation {
    fn drop(&mut self) {
        let mut running = self.generations.lock();
        // Only its own entry: a newer one with the same id stays.
        if running.get(&self.id).is_some_and(|entry| Arc::ptr_eq(&entry.cancel_token, &self.cancel_token)) {
            running.remove(&self.id);
        }
    }
}

impl Generations {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Running>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn begin_live(&self, request_id: &str) -> Generation {
        self.enter(&mut self.lock(), request_id, Kind::Live)
    }

    /// `None` while another one of this kind runs.
    pub fn begin_asked(&self, request_id: &str) -> Option<Generation> {
        let mut running = self.lock();
        let busy = running.values().any(|entry| entry.kind == Kind::Asked);
        (!busy).then(|| self.enter(&mut running, request_id, Kind::Asked))
    }

    pub fn begin_background(&self, request_id: &str) -> Generation {
        self.enter(&mut self.lock(), request_id, Kind::Background)
    }

    fn enter(&self, running: &mut HashMap<String, Running>, request_id: &str, kind: Kind) -> Generation {
        let cancel_token = Arc::new(CancelToken::new());
        running.insert(request_id.into(), Running { kind, cancel_token: cancel_token.clone() });
        let (live, asker, what) = match kind {
            Kind::Live | Kind::Asked => (Some(LiveGate::global().enter()), Asker::Answer, "an answer"),
            Kind::Background => (None, Asker::Background, "a summary"),
        };
        Generation {
            id: request_id.into(),
            generations: self.clone(),
            cancel_token,
            _live: live,
            _running: log_request(asker, &format!("{what} {}", trace::short(request_id))),
        }
    }

    /// Asks this one to stop. Whether that was news: it runs, and nobody has stopped it yet.
    pub fn stop(&self, request_id: &str) -> bool {
        self.lock().get(request_id).is_some_and(stop)
    }

    /// Asks the one the user started outside the meeting's queue to stop; its request id.
    pub fn stop_asked(&self) -> Option<String> {
        let running = self.lock();
        let asked = running.iter().find(|(_, entry)| entry.kind == Kind::Asked && stop(entry));
        asked.map(|(id, _)| id.clone())
    }
}

fn stop(entry: &Running) -> bool {
    let news = !entry.cancel_token.is_cancelled();
    entry.cancel_token.cancel();
    news
}

/// For the meeting's log: an answer on a local server may slow the classifier down.
fn log_request(asker: Asker, what: &str) -> Option<trace::Running> {
    match LiveGate::global().target() {
        LiveTarget::NoLocalServer => None,
        LiveTarget::Unknown => Some(trace::request(asker, what.into())),
        LiveTarget::Server(server) => Some(trace::request(asker, format!("{what} on {server}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopping_or_ending_one_answer_leaves_the_others_running() {
        let generations = Generations::default();
        let [a, b, c] = ["a", "b", "c"].map(|id| generations.begin_live(id));
        assert!(generations.stop("a"));
        drop(b);
        assert!(a.cancel_token().is_cancelled());
        assert!(!c.cancel_token().is_cancelled());
        assert!(!generations.stop("b"), "it is over");
        assert!(generations.stop("c"));
    }

    #[test]
    fn one_is_stopped_once_and_then_still_runs_out() {
        let generations = Generations::default();
        let asked = generations.begin_asked("a").unwrap();
        assert_eq!(generations.stop_asked().as_deref(), Some("a"));
        assert_eq!(generations.stop_asked(), None);
        assert!(!generations.stop("a"));
        assert!(generations.begin_asked("b").is_none(), "the stopped one has not ended yet");
        drop(asked);
        let next = generations.begin_asked("b").unwrap();
        assert!(!next.cancel_token().is_cancelled());
    }

    #[test]
    fn only_what_is_asked_outside_the_meeting_waits_its_turn() {
        let generations = Generations::default();
        let summary = generations.begin_background("summary");
        let live = generations.begin_live("live");
        let _asked = generations.begin_asked("asked").expect("neither is in its way");
        assert!(generations.begin_asked("second").is_none());
        // A stop with no id is for that one alone.
        assert_eq!(generations.stop_asked().as_deref(), Some("asked"));
        assert!(!summary.cancel_token().is_cancelled() && !live.cancel_token().is_cancelled());
        assert!(generations.stop("summary"));
    }

    #[test]
    fn it_is_forgotten_on_an_early_way_out() {
        fn failing(generations: &Generations) -> Result<(), String> {
            let _generation = generations.begin_asked("a").ok_or("busy")?;
            Err("no active provider".to_string())
        }
        let generations = Generations::default();
        assert!(failing(&generations).is_err());
        assert!(generations.begin_asked("b").is_some());
    }

    #[test]
    fn an_older_one_does_not_forget_a_newer_one_with_its_id() {
        let generations = Generations::default();
        let older = generations.begin_background("summary");
        let newer = generations.begin_background("summary");
        drop(older);
        assert!(generations.stop("summary"));
        assert!(newer.cancel_token().is_cancelled());
    }

    #[test]
    fn an_answer_keeps_the_live_gate_busy() {
        // The gate is shared by every test in the process: only "busy while held" is stable.
        let answer = Generations::default().begin_live("a");
        assert!(LiveGate::global().is_busy());
        drop(answer);
    }
}
