//! What the detailed log knows about a meeting as a whole: when each sentence
//! was said, judged and answered, what an answer is busy with, and how loaded
//! the machine is. Only the log reads it; nothing here changes what the app does.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::stt::time::epoch_ms;

/// How often the load of the machine is logged.
const LOAD_EVERY: Duration = Duration::from_secs(5);

/// The moments of one sentence (epoch ms) and what its classification took.
#[derive(Debug, Default, Clone, Copy)]
pub struct SentenceTimes {
    pub spoken: Option<u64>,
    pub ready: Option<u64>,
    /// Of its last classification.
    pub judge_waited: Option<u64>,
    pub judge_took: Option<u64>,
    pub verdict: Option<u64>,
}

/// A side's open turn, by the side and the time it started.
type TurnKey = (String, u64);

#[derive(Default)]
struct State {
    /// The running meeting and when it started.
    meeting: Option<(String, Instant)>,
    turn_ids: HashMap<TurnKey, u64>,
    /// Where each word of the turn's text ends (bytes) and when it was said.
    words: HashMap<TurnKey, Vec<(usize, u64)>>,
    sentences: HashMap<u64, SentenceTimes>,
    samples: BTreeMap<String, Vec<u64>>,
    /// The last value and the highest one.
    gauges: BTreeMap<&'static str, (usize, usize)>,
    counts: BTreeMap<&'static str, u64>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// Tells the load monitor that its meeting is over.
static RUN: AtomicU64 = AtomicU64::new(0);

struct Locked(MutexGuard<'static, Option<State>>);

impl Locked {
    fn get(&mut self) -> &mut State {
        self.0.get_or_insert_with(State::default)
    }
}

fn state() -> Locked {
    Locked(STATE.lock().unwrap_or_else(PoisonError::into_inner))
}

/// A meeting starts: everything before it is forgotten.
pub fn start(meeting_id: &str) {
    *state().get() = State { meeting: Some((meeting_id.into(), Instant::now())), ..Default::default() };
    let run = RUN.fetch_add(1, Ordering::SeqCst) + 1;
    let spawned = std::thread::Builder::new().name("load-log".into()).spawn(move || watch_load(run));
    if let Err(error) = spawned {
        log::warn!("The load of the machine is not logged: {error}");
    }
}

/// The meeting is over: sum it up.
pub fn finish(meeting_id: &str) {
    let mut locked = state();
    let state = locked.get();
    if state.meeting.as_ref().is_none_or(|(id, _)| id != meeting_id) {
        return;
    }
    RUN.fetch_add(1, Ordering::SeqCst);
    let state = std::mem::take(state);
    drop(locked);
    let lasted = state.meeting.as_ref().map_or(1, |(_, at)| at.elapsed().as_millis().max(1) as u64);
    log::info!("===== SUMMARY of meeting {meeting_id}, {} s =====", lasted / 1000);
    for line in state.summary(lasted) {
        log::info!("SUMMARY {line}");
    }
}

impl State {
    /// The lines that sum up a meeting of `lasted` ms.
    fn summary(self, lasted: u64) -> Vec<String> {
        let samples = self.samples.into_iter().map(|(name, mut values)| {
            values.sort_unstable();
            let at = |share: f64| values[((values.len() - 1) as f64 * share).round() as usize];
            let sum: u64 = values.iter().sum();
            format!(
                "{name}: {} times, median {} ms, p90 {} ms, max {} ms, {sum} ms in all ({}% of the meeting)",
                values.len(), at(0.5), at(0.9), at(1.0), sum * 100 / lasted
            )
        });
        let gauges = self.gauges.into_iter().map(|(name, (_, most))| format!("{name}: at most {most}"));
        let counts = self.counts.into_iter().map(|(name, count)| format!("{name}: {count}"));
        samples.chain(gauges).chain(counts).collect()
    }
}

/// Adds a duration to the meeting's summary.
pub fn sample(name: impl Into<String>, ms: u64) {
    state().get().samples.entry(name.into()).or_default().push(ms);
}

/// How long a queue is now.
pub fn gauge(name: &'static str, value: usize) {
    let mut locked = state();
    let gauge = locked.get().gauges.entry(name).or_default();
    *gauge = (value, gauge.1.max(value));
}

pub fn count(name: &'static str) {
    *state().get().counts.entry(name).or_default() += 1;
}

/// The turn that `side` started at `start_ms` goes by `id` from now on.
pub fn turn_started(side: &str, start_ms: u64, id: u64) {
    state().get().turn_ids.insert((side.into(), start_ms), id);
}

pub fn turn_id(side: &str, start_ms: u64) -> Option<u64> {
    state().get().turn_ids.get(&(side.to_string(), start_ms)).copied()
}

/// Where each word of the turn's current text ends, and when it was said (epoch ms).
pub fn heard(side: &str, start_ms: u64, words: Vec<(usize, u64)>) {
    state().get().words.insert((side.into(), start_ms), words);
}

/// When the text of the turn up to the byte `end` had been said.
pub fn spoken_at(side: &str, start_ms: u64, end: usize) -> Option<u64> {
    let mut locked = state();
    let words = locked.get().words.get(&(side.to_string(), start_ms))?;
    words.iter().take_while(|(at, _)| *at <= end).last().map(|(_, ms)| *ms)
}

pub fn turn_ended(side: &str, start_ms: u64) {
    state().get().words.remove(&(side.to_string(), start_ms));
}

pub fn note(sentence: u64, change: impl FnOnce(&mut SentenceTimes)) {
    change(state().get().sentences.entry(sentence).or_default());
}

pub fn sentence(id: u64) -> SentenceTimes {
    state().get().sentences.get(&id).copied().unwrap_or_default()
}

// ── What an answer is busy with ─────────────────────────────────────────

struct Progress {
    /// Each stage and when it began.
    stages: Vec<(&'static str, Instant)>,
    text: String,
    first_word: Option<u64>,
    first_useful: Option<u64>,
}

/// How an answer went.
struct Report {
    /// What it was busy with and for how long; adds up to the total.
    line: String,
    /// For the meeting's summary.
    samples: Vec<(String, u64)>,
}

/// One answer on its way, from the queue to its last word.
pub struct Answer {
    started_ms: u64,
    progress: Mutex<Progress>,
}

tokio::task_local! {
    static ANSWER: Arc<Answer>;
}

/// Marks what the answer of this task does from now on. Outside an answer of
/// the queue it does nothing.
pub fn stage(name: &'static str) {
    let _ = ANSWER.try_with(|answer| answer.stage(name));
}

impl Answer {
    pub fn begin() -> Arc<Self> {
        let progress = Progress {
            stages: vec![("preparing", Instant::now())],
            text: String::new(),
            first_word: None,
            first_useful: None,
        };
        Arc::new(Self { started_ms: epoch_ms(), progress: Mutex::new(progress) })
    }

    /// Runs `work` as this answer, so that [`stage`] finds it.
    pub fn run<F: Future>(self: &Arc<Self>, work: F) -> impl Future<Output = F::Output> {
        ANSWER.scope(self.clone(), work)
    }

    fn progress(&self) -> MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stage(&self, name: &'static str) {
        self.progress().stages.push((name, Instant::now()));
    }

    /// The model wrote `token`; whether it is the first one.
    pub fn wrote(&self, token: &str) -> bool {
        let now = epoch_ms();
        let mut progress = self.progress();
        let first = progress.first_word.is_none();
        if first {
            progress.first_word = Some(now);
            progress.stages.push(("model writing", Instant::now()));
        }
        progress.text.push_str(token);
        if progress.first_useful.is_none() && has_more_than_marker(&progress.text) {
            progress.first_useful = Some(now);
        }
        first
    }

    pub fn current_stage(&self) -> &'static str {
        self.progress().stages.last().map_or("nothing", |(name, _)| *name)
    }

    pub fn text(&self) -> String {
        self.progress().text.clone()
    }

    /// Logs how the answer ended and where all the time went.
    pub fn finish(&self, question: &str, how: &str, asked: Option<(u64, SentenceTimes)>) {
        let Report { line, samples } = self.report(asked, Instant::now(), epoch_ms());
        log::info!("Question {question} {how} | {line}");
        for (name, ms) in samples {
            sample(name, ms);
        }
        if let Some((_, SentenceTimes { judge_waited: Some(waited), judge_took: Some(took), .. })) = asked {
            log::info!("Question {question}: its last classification waited {waited} ms and took {took} ms");
        }
        log::debug!("Question {question} answer text:\n{}", self.text());
        count(match how {
            "ANSWERED" => "answers finished",
            "FAILED" => "answers failed",
            _ => "answers stopped",
        });
    }

    fn report(&self, asked: Option<(u64, SentenceTimes)>, now: Instant, now_ms: u64) -> Report {
        let (stages, first_word, first_useful) = {
            let progress = self.progress();
            (progress.stages.clone(), progress.first_word, progress.first_useful)
        };
        let mut samples = Vec::new();
        let mut parts: Vec<(&'static str, u64)> = Vec::new();
        for (index, (name, from)) in stages.iter().enumerate() {
            let until = stages.get(index + 1).map_or(now, |(_, at)| *at);
            let took = until.duration_since(*from).as_millis() as u64;
            match parts.iter_mut().find(|(known, _)| known == name) {
                Some((_, sum)) => *sum += took,
                None => parts.push((name, took)),
            }
        }
        for (name, took) in &parts {
            samples.push((format!("answer: {name}"), *took));
        }
        let mut before: Vec<(&'static str, Option<u64>)> = Vec::new();
        let mut from = self.started_ms;
        if let Some((ready_ms, times)) = asked {
            let gap = |to: Option<u64>, from: Option<u64>| Some(to?.saturating_sub(from?));
            before = vec![
                ("speech end to ready", gap(Some(ready_ms), times.spoken)),
                ("ready to verdict", gap(times.verdict, Some(ready_ms))),
                ("waiting for its turn", gap(Some(self.started_ms), times.verdict)),
            ];
            from = times.spoken.unwrap_or(ready_ms);
            for (name, took) in &before {
                if let Some(took) = took {
                    samples.push((format!("question: {name}"), *took));
                }
            }
            if let Some(first) = first_word {
                samples.push(("question: speech end to first word".into(), first.saturating_sub(from)));
            }
        }
        let shown = |ms: Option<u64>| ms.map_or("unknown".to_string(), |ms| ms.to_string());
        let before = before.iter().map(|(name, ms)| format!("{name} {}", shown(*ms)));
        let during = parts.iter().map(|(name, ms)| format!("{name} {ms}"));
        let line = before.chain(during).collect::<Vec<_>>().join(" + ");
        let since = |at: Option<u64>| shown(at.map(|at| at.saturating_sub(from)));
        let line = format!(
            "total {} ms = {line} | first word after {}, first useful word after {} (counted from {})",
            now_ms.saturating_sub(from),
            since(first_word),
            since(first_useful),
            if from == self.started_ms { "the answer's start" } else { "the speech end, or the ready sentence without one" },
        );
        Report { line, samples }
    }
}

/// Whether `text` says more than the line about the documents it may start with.
fn has_more_than_marker(text: &str) -> bool {
    let text = text.trim_start();
    let rest = if text.starts_with('[') { text.split_once(']').map_or("", |(_, rest)| rest) } else { text };
    !rest.trim().is_empty()
}

// ── Load of the machine ─────────────────────────────────────────────────

fn watch_load(run: u64) {
    let mut before = cpu_times();
    loop {
        std::thread::sleep(LOAD_EVERY);
        if RUN.load(Ordering::SeqCst) != run {
            return;
        }
        if !log::log_enabled!(log::Level::Debug) || !crate::logging::verbose() {
            continue;
        }
        let now = cpu_times();
        let cpu = match (before, now) {
            (Some(old), Some(new)) => {
                let total = new.total.saturating_sub(old.total).max(1);
                let cpus = std::thread::available_parallelism().map_or(1, |n| n.get()) as u64;
                format!(
                    "CPU {}% of the machine, NexQ {}% of one core",
                    new.busy.saturating_sub(old.busy) * 100 / total,
                    new.own.saturating_sub(old.own) * 100 * cpus / total
                )
            }
            _ => "CPU unknown".into(),
        };
        before = now;
        let gauges = {
            let mut locked = state();
            let gauges = locked.get().gauges.iter().map(|(name, (now, most))| format!("{name} {now} (most {most})"));
            gauges.collect::<Vec<_>>().join(", ")
        };
        log::debug!("LOAD {cpu} | {} | {} | {gauges}", memory(), gpu());
    }
}

#[derive(Clone, Copy)]
struct CpuTimes {
    total: u64,
    busy: u64,
    own: u64,
}

/// In clock ticks, summed over the cores. Linux only.
fn cpu_times() -> Option<CpuTimes> {
    let all = std::fs::read_to_string("/proc/stat").ok()?;
    let fields: Vec<u64> = all.lines().next()?.split_whitespace().skip(1).take(8).filter_map(|n| n.parse().ok()).collect();
    let total: u64 = fields.iter().sum();
    let idle = fields.get(3)? + fields.get(4)?;
    let own = std::fs::read_to_string("/proc/self/stat").ok()?;
    // The name before the last bracket may have spaces in it.
    let own: Vec<&str> = own.rsplit_once(')')?.1.split_whitespace().collect();
    let own = own.get(11)?.parse::<u64>().ok()? + own.get(12)?.parse::<u64>().ok()?;
    Some(CpuTimes { total, busy: total - idle, own })
}

fn memory() -> String {
    let field = |file: &str, name: &str| -> Option<u64> {
        let text = std::fs::read_to_string(file).ok()?;
        let line = text.lines().find(|line| line.starts_with(name))?;
        Some(line.split_whitespace().nth(1)?.parse::<u64>().ok()? / 1024)
    };
    match (field("/proc/self/status", "VmRSS:"), field("/proc/meminfo", "MemAvailable:")) {
        (Some(own), Some(free)) => format!("memory NexQ {own} MB, free {free} MB"),
        _ => "memory unknown".into(),
    }
}

/// Of an NVIDIA card, with what each process holds there.
fn gpu() -> String {
    let ask = |query: &str| -> Option<String> {
        let mut command = std::process::Command::new("nvidia-smi");
        command.args([query, "--format=csv,noheader"]);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            // No console window.
            command.creation_flags(0x0800_0000);
        }
        let output = command.output().ok().filter(|output| output.status.success())?;
        let text = String::from_utf8_lossy(&output.stdout).trim().lines().map(str::trim).collect::<Vec<_>>().join("; ");
        Some(text)
    };
    match ask("--query-gpu=utilization.gpu,memory.used,memory.total,temperature.gpu") {
        Some(card) => {
            let processes = ask("--query-compute-apps=process_name,used_memory").unwrap_or_default();
            format!("GPU (use, memory used, memory, °C) {card} [{processes}]")
        }
        None => "GPU unknown".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_about_the_documents_is_not_a_useful_word() {
        for text in ["", "[From your", "[From your documents]", "[From your documents]\n"] {
            assert!(!has_more_than_marker(text), "{text}");
        }
        assert!(has_more_than_marker("[From your documents]\nYes"));
        assert!(has_more_than_marker("Yes"));
    }

    #[test]
    fn a_sentence_ends_with_its_last_word() {
        heard("test", 5, vec![(3, 100), (10, 200), (14, 300)]);
        assert_eq!(spoken_at("test", 5, 11), Some(200));
        assert_eq!(spoken_at("test", 5, 2), None);
    }

    #[test]
    fn the_summary_has_every_sample_gauge_and_count() {
        let mut state = State::default();
        state.samples.insert("call".into(), vec![300, 100, 200]);
        state.gauges.insert("queue", (0, 2));
        state.counts.insert("failures", 4);
        assert_eq!(
            state.summary(1_000),
            ["call: 3 times, median 200 ms, p90 300 ms, max 300 ms, 600 ms in all (60% of the meeting)", "queue: at most 2", "failures: 4"]
        );
    }
}
