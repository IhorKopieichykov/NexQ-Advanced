//! What the detailed log knows about a meeting as a whole: when each sentence
//! was said, judged and answered, what an answer is busy with, and how loaded
//! the machine is. Only the log reads it; nothing here changes what the app does.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crate::llm::provider::StreamUsage;
use crate::stt::time::epoch_ms;

/// How often the load of the machine is logged.
const LOAD_EVERY: Duration = Duration::from_secs(5);

/// Further apart than this, the system clock was set or the machine slept.
const CLOCK_MOVED_BY: i64 = 100;

/// How far (ms) the system clock has run ahead of the steady one since the
/// first call. It says nothing by itself: a change means that times taken from
/// the system clock before and after it can't be compared.
fn clock_lead() -> i64 {
    static FIRST: OnceLock<(u64, Instant)> = OnceLock::new();
    let (first_ms, first) = FIRST.get_or_init(|| (epoch_ms(), Instant::now()));
    epoch_ms() as i64 - *first_ms as i64 - first.elapsed().as_millis() as i64
}

/// The moments of one sentence as it reads by now (epoch ms) and what its
/// classification took.
#[derive(Debug, Default, Clone, Copy)]
pub struct SentenceTimes {
    pub spoken: Option<u64>,
    pub ready: Option<u64>,
    /// Of its last classification.
    pub judge_waited: Option<u64>,
    pub judge_took: Option<u64>,
    pub verdict: Option<u64>,
    /// [`clock_lead`] when its turn began: the audio is dated from there.
    pub clock_lead: Option<i64>,
}

/// A side's open turn, by the side and the time it started.
type TurnKey = (String, u64);

#[derive(Default)]
struct State {
    /// The running meeting and when it started.
    meeting: Option<(String, Instant)>,
    /// The id of a turn, and [`clock_lead`] when it began.
    turns: HashMap<TurnKey, (u64, i64)>,
    /// Where each word of the turn's text ends (bytes) and when it was said.
    words: HashMap<TurnKey, Vec<(usize, u64)>>,
    sentences: HashMap<u64, SentenceTimes>,
    samples: BTreeMap<String, Vec<u64>>,
    /// Tokens per second of each finished answer: of all, and by the company it had.
    speeds: BTreeMap<String, Vec<u64>>,
    /// The last value and the highest one.
    gauges: BTreeMap<&'static str, (usize, usize)>,
    counts: BTreeMap<String, u64>,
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
        fn at(sorted: &[u64], share: f64) -> u64 {
            sorted[((sorted.len() - 1) as f64 * share).round() as usize]
        }
        let samples = self.samples.into_iter().map(|(name, mut values)| {
            values.sort_unstable();
            let at = |share: f64| at(&values, share);
            let sum: u64 = values.iter().sum();
            format!(
                "{name}: {} times, median {} ms, p90 {} ms, max {} ms, {sum} ms in all ({}% of the meeting)",
                values.len(), at(0.5), at(0.9), at(1.0), sum * 100 / lasted
            )
        });
        let speeds = self.speeds.into_iter().map(|(name, mut speeds)| {
            speeds.sort_unstable();
            format!("{name}: {} times, median {}, slowest {}, fastest {}", speeds.len(), at(&speeds, 0.5), at(&speeds, 0.0), at(&speeds, 1.0))
        });
        let gauges = self.gauges.into_iter().map(|(name, (_, most))| format!("{name}: at most {most}"));
        let counts = self.counts.into_iter().map(|(name, count)| format!("{name}: {count}"));
        samples.chain(speeds).chain(gauges).chain(counts).collect()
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

pub fn count(name: impl Into<String>) {
    *state().get().counts.entry(name.into()).or_default() += 1;
}

/// The turn that `side` started at `start_ms` goes by `id` from now on.
pub fn turn_started(side: &str, start_ms: u64, id: u64) {
    let lead = clock_lead();
    state().get().turns.insert((side.into(), start_ms), (id, lead));
}

pub fn turn_id(side: &str, start_ms: u64) -> Option<u64> {
    state().get().turns.get(&(side.to_string(), start_ms)).map(|(id, _)| *id)
}

/// Whether the system clock was set, or the machine slept, since this turn
/// began: times of its speech can't be compared with the present then.
pub fn clock_moved(side: &str, start_ms: u64) -> bool {
    let began = state().get().turns.get(&(side.to_string(), start_ms)).map(|(_, lead)| *lead);
    began.is_some_and(|began| (clock_lead() - began).abs() > CLOCK_MOVED_BY)
}

/// The sentence of this turn was handed on as it reads now.
pub fn ready(sentence: u64, side: &str, turn_start_ms: u64, spoken: Option<u64>, now_ms: u64) {
    let mut locked = state();
    let state = locked.get();
    let clock_lead = state.turns.get(&(side.to_string(), turn_start_ms)).map(|(_, lead)| *lead);
    let times = state.sentences.entry(sentence).or_default();
    (times.spoken, times.ready, times.clock_lead) = (spoken, Some(now_ms), clock_lead);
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

/// How an answer ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    Answered,
    Failed,
    /// It ran into the time an automatic answer gets.
    TimeLimit,
    /// The model wrote as much as it may.
    LengthLimit,
    /// By the user, or because its question went on.
    Stopped,
}

impl Ending {
    fn label(self) -> &'static str {
        match self {
            Self::Answered => "ANSWERED",
            Self::Failed => "FAILED",
            Self::TimeLimit => "STOPPED at the time limit",
            Self::LengthLimit => "CUT at the length limit",
            Self::Stopped => "STOPPED",
        }
    }

    fn counted_as(self) -> &'static str {
        match self {
            Self::Answered => "answers finished",
            Self::Failed => "answers failed",
            Self::TimeLimit => "answers stopped at the time limit",
            Self::LengthLimit => "answers cut at the length limit",
            Self::Stopped => "answers stopped",
        }
    }
}

struct Progress {
    /// Each stage and when it began.
    stages: Vec<(&'static str, Instant)>,
    text: String,
    first_word: Option<Instant>,
    first_useful: Option<Instant>,
    last_word: Option<Instant>,
    /// Pieces of text the stream came in; a server may put any number of
    /// tokens into one.
    pieces: u64,
    /// The model was thinking, and the server's own count.
    thought: bool,
    usage: Option<StreamUsage>,
}

impl Progress {
    /// Tokens of the text itself per second, from its first word to its last.
    fn tokens_per_second(&self) -> Option<u64> {
        let usage = self.usage.as_ref()?;
        // How many of them were thinking nobody told.
        if self.thought && usage.thinking_tokens == 0 {
            return None;
        }
        // The first token is there when the time starts.
        let written = usage.output_tokens.checked_sub(usage.thinking_tokens)?.checked_sub(1)?;
        let took = self.last_word?.saturating_duration_since(self.first_word?).as_millis() as u64;
        (written * 1_000).checked_div(took)
    }

    fn written(&self) -> String {
        let Some(usage) = &self.usage else {
            return format!("{} stream pieces (no token count)", self.pieces);
        };
        let thinking = match usage.thinking_tokens {
            0 if self.thought => ", thinking included".to_string(),
            0 => String::new(),
            count => format!(", {count} of them thinking"),
        };
        let speed = self.tokens_per_second().map_or(String::new(), |speed| format!(", {speed} tokens/s"));
        format!("{} tokens{thinking}{speed}", usage.output_tokens)
    }
}

/// How an answer went.
struct Report {
    /// What it was busy with and for how long; adds up to the total.
    line: String,
    /// For the meeting's summary.
    samples: Vec<(String, u64)>,
    tokens_per_second: Option<u64>,
    clock_moved: bool,
}

/// What an answer goes by in the log: what it is to, and the start of its request id.
pub fn answer_name(what: &str, request_id: &str) -> String {
    format!("{what}/{}", short(request_id))
}

/// Enough of a request id to find its answer in the log.
pub fn short(request_id: &str) -> &str {
    request_id.get(..8).unwrap_or(request_id)
}

/// The name of the answer this task works on, if any. The logger puts it on every line.
pub fn answering() -> Option<String> {
    ANSWER.try_with(|answer| answer.name.clone()).ok()
}

/// One answer on its way, from the queue to its last word. Everything since it
/// began is timed by the steady clock, whatever happens to the system's.
pub struct Answer {
    name: String,
    /// The same moment on both clocks.
    started_ms: u64,
    began: Instant,
    /// The meeting it belongs to, see [`RUN`].
    run: u64,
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

/// The model of this task's answer is thinking.
pub fn thought() {
    let _ = ANSWER.try_with(|answer| answer.progress().thought = true);
}

/// The server's token count for this task's answer.
pub fn tokens(usage: StreamUsage) {
    let _ = ANSWER.try_with(|answer| answer.progress().usage = Some(usage));
}

impl Answer {
    /// `name`: see [`answer_name`].
    pub fn begin(name: String) -> Arc<Self> {
        Arc::new(Self::starting(name, epoch_ms(), Instant::now()))
    }

    fn starting(name: String, started_ms: u64, began: Instant) -> Self {
        let progress = Progress { stages: vec![("preparing", began)], text: String::new(), first_word: None, first_useful: None, last_word: None, pieces: 0, thought: false, usage: None };
        Self { name, started_ms, began, run: RUN.load(Ordering::SeqCst), progress: Mutex::new(progress) }
    }

    /// Runs `work` as this answer, so that [`stage`] and the logger find it.
    pub fn run<F: Future>(self: &Arc<Self>, work: F) -> impl Future<Output = F::Output> {
        ANSWER.scope(self.clone(), work)
    }

    fn progress(&self) -> MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stage(&self, name: &'static str) {
        self.progress().stages.push((name, Instant::now()));
    }

    /// The model wrote `token`.
    pub fn wrote(&self, token: &str) {
        self.wrote_at(token, Instant::now());
    }

    fn wrote_at(&self, token: &str, now: Instant) {
        let mut progress = self.progress();
        if progress.first_word.is_none() {
            progress.first_word = Some(now);
            progress.stages.push(("model writing", now));
        }
        progress.last_word = Some(now);
        progress.pieces += 1;
        progress.text.push_str(token);
        if progress.first_useful.is_none() && has_more_than_marker(&progress.text) {
            progress.first_useful = Some(now);
        }
    }

    pub fn current_stage(&self) -> &'static str {
        self.progress().stages.last().map_or("nothing", |(name, _)| *name)
    }

    pub fn text(&self) -> String {
        self.progress().text.clone()
    }

    /// Logs how the answer ended and where all the time went. `asked` has the
    /// moments of its question, unless the user asked for the answer: how long
    /// ago the question was heard says nothing then. `summed_up`: it answers a
    /// question of the meeting, and counts in the meeting's summary. `beside`:
    /// the most other answers that ran at the same time, where several may.
    pub fn finish(&self, ending: Ending, asked: Option<SentenceTimes>, summed_up: bool, beside: Option<usize>) {
        let Report { line, samples, tokens_per_second, clock_moved } = self.report(ending, asked, Instant::now(), clock_lead());
        let company = beside.map(company);
        log::info!("{} | {line}{}", ending.label(), company.as_ref().map_or(String::new(), |company| format!(" | {company}")));
        if let Some(SentenceTimes { judge_waited: Some(waited), judge_took: Some(took), .. }) = asked {
            log::info!("The last classification of its question waited {waited} ms and took {took} ms");
        }
        log::debug!("Answer text:\n{}", self.text());
        // One that outlives its meeting says nothing about the next one.
        if !summed_up || self.run != RUN.load(Ordering::SeqCst) {
            return;
        }
        for (name, ms) in samples {
            if let Some(company) = company.as_ref().filter(|_| SLOWED_BY_OTHERS.contains(&name.as_str())) {
                sample(format!("{name}, {company}"), ms);
            }
            sample(name, ms);
        }
        if let Some(speed) = tokens_per_second {
            const SPEED: &str = "answer: tokens per second";
            let mut locked = state();
            let speeds = &mut locked.get().speeds;
            speeds.entry(SPEED.into()).or_default().push(speed);
            if let Some(company) = company {
                speeds.entry(format!("{SPEED}, {company}")).or_default().push(speed);
            }
        }
        if clock_moved {
            count("questions left out, the system clock moved");
        }
        count(ending.counted_as());
    }

    fn report(&self, ending: Ending, asked: Option<SentenceTimes>, now: Instant, clock_lead: i64) -> Report {
        // Whole ms since the start: the stages between them add up to the total.
        let ms = |at: Instant| at.saturating_duration_since(self.began).as_millis() as u64;
        let progress = self.progress();
        let mut samples = Vec::new();

        let mut parts: Vec<(&'static str, u64)> = Vec::new();
        for (index, (name, from)) in progress.stages.iter().enumerate() {
            let until = progress.stages.get(index + 1).map_or(now, |(_, at)| *at);
            let took = ms(until).saturating_sub(ms(*from));
            match parts.iter_mut().find(|(known, _)| known == name) {
                Some((_, sum)) => *sum += took,
                None => parts.push((name, took)),
            }
        }
        if ending == Ending::Answered {
            samples.extend(parts.iter().map(|(name, took)| (format!("answer: {name}"), *took)));
        }

        let path = asked.and_then(|times| Path::of(times, self.started_ms));
        let lead = path.as_ref().map_or(0, Path::total);
        let after = |at: Option<Instant>| at.map_or("unknown".to_string(), |at| (lead + ms(at)).to_string());
        let clock_moved = asked.and_then(|times| Some(clock_lead - times.clock_lead?)).filter(|moved| moved.abs() > CLOCK_MOVED_BY);
        let mut line = String::new();
        if let Some(path) = &path {
            line = match path.speech_to_ready {
                Some(took) => format!("speech end to ready {took} + "),
                None => "speech end to ready unknown + ".into(),
            };
            line += &format!("ready to verdict {} + waiting for its turn {} + ", path.ready_to_verdict, path.waiting);
            if clock_moved.is_none() {
                let to_first_word = match path.speech_to_ready {
                    Some(_) => "speech end to first word",
                    None => "ready to first word (ESTIMATE, speech end unknown)",
                };
                let first_word = progress.first_word.map(|at| lead + ms(at));
                if ending == Ending::Answered {
                    samples.extend(path.speech_to_ready.map(|took| ("question: speech end to ready".into(), took)));
                    samples.push(("question: ready to verdict".into(), path.ready_to_verdict));
                    samples.push(("question: waiting for its turn".into(), path.waiting));
                    samples.extend(first_word.map(|took| (format!("question: {to_first_word}"), took)));
                } else {
                    samples.extend(first_word.map(|took| (format!("question, answer not finished: {to_first_word}"), took)));
                }
            }
        }
        line += &parts.iter().map(|(name, took)| format!("{name} {took}")).collect::<Vec<_>>().join(" + ");
        let from = match &path {
            Some(Path { speech_to_ready: Some(_), .. }) => "the speech end",
            Some(_) => "the ready sentence, ESTIMATE: the speech end is unknown",
            None => "the answer's start",
        };
        let mut line = format!(
            "total {} ms = {line} | first word after {}, first useful word after {} (counted from {from}) | {}",
            lead + ms(now),
            after(progress.first_word),
            after(progress.first_useful),
            progress.written(),
        );
        if let Some(moved) = clock_moved {
            line += &format!(" | CLOCK MOVED by {moved} ms on the way: the times before \"preparing\", the total and the words are wrong");
        }
        let tokens_per_second = progress.tokens_per_second().filter(|_| ending == Ending::Answered);
        Report { line, samples, tokens_per_second, clock_moved: clock_moved.is_some() }
    }
}

/// What the summary also tells by the company an answer had.
const SLOWED_BY_OTHERS: [&str; 3] = ["answer: model: until the first word", "answer: model writing", "question: speech end to first word"];

fn company(others: usize) -> String {
    match others {
        0 => "alone".into(),
        1 => "beside 1 other".into(),
        others => format!("beside up to {others} others"),
    }
}

/// The way of a question to its answer's start, in ms.
struct Path {
    /// `None` when the recognizer doesn't tell when the speech ended.
    speech_to_ready: Option<u64>,
    ready_to_verdict: u64,
    waiting: u64,
}

impl Path {
    fn of(times: SentenceTimes, started: u64) -> Option<Self> {
        let ready = times.ready?;
        // A question takes words that come after its verdict: judged already then.
        let verdict = times.verdict.unwrap_or(ready).max(ready);
        Some(Self {
            speech_to_ready: times.spoken.and_then(|spoken| ready.checked_sub(spoken)),
            ready_to_verdict: verdict - ready,
            waiting: started.saturating_sub(verdict),
        })
    }

    fn total(&self) -> u64 {
        self.speech_to_ready.unwrap_or(0) + self.ready_to_verdict + self.waiting
    }
}

/// Whether `text` says more than the line about the documents it may start with.
fn has_more_than_marker(text: &str) -> bool {
    let text = text.trim_start();
    let rest = if text.starts_with('[') { text.split_once(']').map_or("", |(_, rest)| rest) } else { text };
    !rest.trim().is_empty()
}

// ── What the models are busy with ───────────────────────────────────────

/// Who else asks a model something while the classifier works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asker {
    /// An answer in the meeting.
    Answer,
    /// Notes, the brief, a chat and the like.
    Background,
}

struct Request {
    id: u64,
    asker: Asker,
    what: String,
    ended: Option<Instant>,
}

/// The requests that run, and those that ended lately. Apart from the meeting's
/// state: a request may outlive a meeting.
static REQUESTS: Mutex<Vec<Request>> = Mutex::new(Vec::new());
/// Longer than any call to the classifier.
const REQUESTS_KEPT: Duration = Duration::from_secs(300);

fn requests() -> MutexGuard<'static, Vec<Request>> {
    REQUESTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The request runs while this is held.
#[must_use = "the request counts as over when this is dropped"]
pub struct Running(u64);

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(request) = requests().iter_mut().find(|request| request.id == self.0) {
            request.ended = Some(Instant::now());
        }
    }
}

/// A request to a model on this machine starts; `what` names it in the log.
pub fn request(asker: Asker, what: String) -> Running {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut requests = requests();
    requests.retain(|request| request.ended.is_none_or(|at| at.elapsed() < REQUESTS_KEPT));
    requests.push(Request { id, asker, what, ended: None });
    Running(id)
}

/// The requests that ran at any moment since `since`.
pub fn requests_since(since: Instant) -> Vec<(Asker, String)> {
    let requests = requests();
    let ran = requests.iter().filter(|request| request.ended.is_none_or(|at| at >= since));
    ran.map(|request| (request.asker, request.what.clone())).collect()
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
        state.counts.insert("failures".into(), 4);
        state.speeds.insert("answer: tokens per second".into(), vec![70, 90, 80]);
        assert_eq!(
            state.summary(1_000),
            [
                "call: 3 times, median 200 ms, p90 300 ms, max 300 ms, 600 ms in all (60% of the meeting)",
                "answer: tokens per second: 3 times, median 80, slowest 70, fastest 90",
                "queue: at most 2",
                "failures: 4",
            ]
        );
    }

    const ASKED: SentenceTimes =
        SentenceTimes { spoken: Some(1_000), ready: Some(1_300), verdict: Some(1_700), judge_waited: None, judge_took: None, clock_lead: Some(0) };

    /// An answer that began at 2,000 ms, searched for 60 ms, waited 500 ms for
    /// the model and wrote for 1,000 ms; and when that was over.
    fn answer() -> (Answer, Instant) {
        let began = Instant::now();
        let at = |us: u64| began + Duration::from_micros(us);
        let answer = Answer::starting("s1/a".into(), 2_000, began);
        // Fractions of a ms, which must not get lost in the sum.
        answer.progress().stages.extend([("rag: search", at(700)), ("model: until the first word", at(60_900))]);
        answer.wrote_at("[From your documents]", at(560_800));
        answer.wrote_at(" Yes", at(600_100));
        (answer, at(1_560_900))
    }

    fn sampled(report: &Report, name: &str) -> Option<u64> {
        report.samples.iter().find(|(known, _)| known == name).map(|(_, ms)| *ms)
    }

    /// The total of the line, and the sum of its stages.
    fn sums(line: &str) -> (u64, u64) {
        let (total, stages) = line.split(" | ").next().unwrap().split_once(" ms = ").unwrap();
        let stages = stages.split(" + ").filter_map(|stage| stage.rsplit(' ').next()?.parse::<u64>().ok()).sum();
        (total.trim_start_matches("total ").parse().unwrap(), stages)
    }

    #[test]
    fn the_stages_add_up_to_the_time_since_the_speech_ended() {
        let (answer, end) = answer();
        let report = answer.report(Ending::Answered, Some(ASKED), end, 0);
        assert_eq!(
            report.line,
            "total 2560 ms = speech end to ready 300 + ready to verdict 400 + waiting for its turn 300 + preparing 0 + rag: search 60 \
             + model: until the first word 500 + model writing 1000 | first word after 1560, first useful word after 1600 (counted from the speech end) | 2 stream pieces (no token count)"
        );
        assert_eq!(sums(&report.line), (2_560, 2_560));
        assert_eq!(sampled(&report, "question: speech end to first word"), Some(1_560));
        assert_eq!(sampled(&report, "answer: model writing"), Some(1_000));
    }

    #[test]
    fn without_the_speech_end_the_time_is_an_estimate_with_a_name_of_its_own() {
        let (answer, end) = answer();
        let report = answer.report(Ending::Answered, Some(SentenceTimes { spoken: None, ..ASKED }), end, 0);
        assert!(report.line.contains("speech end to ready unknown") && report.line.contains("ESTIMATE"), "{}", report.line);
        assert_eq!(sums(&report.line), (2_260, 2_260));
        assert_eq!(sampled(&report, "question: speech end to first word"), None);
        assert_eq!(sampled(&report, "question: ready to first word (ESTIMATE, speech end unknown)"), Some(1_260));
    }

    #[test]
    fn words_taken_after_the_verdict_move_the_start_and_the_sum_holds() {
        let (answer, end) = answer();
        let grown = SentenceTimes { spoken: Some(1_600), ready: Some(1_900), ..ASKED };
        let report = answer.report(Ending::Answered, Some(grown), end, 0);
        assert!(report.line.contains("speech end to ready 300 + ready to verdict 0 + waiting for its turn 100 +"), "{}", report.line);
        assert_eq!(sums(&report.line), (1_960, 1_960));
    }

    #[test]
    fn an_answer_the_user_asked_for_is_timed_from_its_start() {
        let (answer, end) = answer();
        let report = answer.report(Ending::Answered, None, end, 0);
        assert_eq!(sums(&report.line), (1_560, 1_560));
        assert!(report.line.contains("(counted from the answer's start)"));
        assert!(report.samples.iter().all(|(name, _)| name.starts_with("answer: ")));
    }

    #[test]
    fn a_moved_clock_is_told_and_keeps_the_question_out_of_the_summary() {
        let (answer, end) = answer();
        let report = answer.report(Ending::Answered, Some(ASKED), end, -3_000);
        assert!(report.clock_moved && report.line.contains("CLOCK MOVED by -3000 ms"), "{}", report.line);
        assert!(report.samples.iter().all(|(name, _)| name.starts_with("answer: ")));
        assert!(!answer.report(Ending::Answered, Some(ASKED), end, 20).clock_moved, "a clock being corrected bit by bit");
    }

    #[test]
    fn an_unfinished_answer_has_only_its_first_word_in_the_summary() {
        let (answer, end) = answer();
        for ending in [Ending::Stopped, Ending::TimeLimit, Ending::LengthLimit, Ending::Failed] {
            let report = answer.report(ending, Some(ASKED), end, 0);
            assert_eq!(report.samples, [("question, answer not finished: speech end to first word".to_string(), 1_560)]);
        }
        let silent = Answer::starting("s1/a".into(), 2_000, end);
        assert!(silent.report(Ending::Failed, Some(ASKED), end, 0).samples.is_empty());
    }

    #[test]
    fn the_speed_needs_the_servers_count_of_the_words_alone() {
        let written = |output_tokens, thinking_tokens, thought| {
            let (answer, end) = answer();
            // The last word 1,000 ms after the first.
            let first_word = answer.progress().first_word.unwrap();
            answer.wrote_at(".", first_word + Duration::from_secs(1));
            let mut progress = answer.progress();
            progress.usage = Some(StreamUsage { output_tokens, thinking_tokens, ..Default::default() });
            progress.thought = thought;
            drop(progress);
            let report = answer.report(Ending::Answered, Some(ASKED), end, 0);
            assert_eq!(answer.report(Ending::Stopped, Some(ASKED), end, 0).tokens_per_second, None);
            (report.line.rsplit(" | ").next().unwrap().to_string(), report.tokens_per_second)
        };
        assert_eq!(written(81, 0, false), ("81 tokens, 80 tokens/s".into(), Some(80)));
        assert_eq!(written(281, 200, true), ("281 tokens, 200 of them thinking, 80 tokens/s".into(), Some(80)));
        assert_eq!(written(281, 0, true), ("281 tokens, thinking included".into(), None));
    }

    #[test]
    fn a_request_counts_when_any_of_it_ran_meanwhile() {
        let ran = |since| -> Vec<String> {
            // Other tests ask, too.
            let ours = requests_since(since).into_iter().map(|(_, what)| what).filter(|what| what.starts_with("overlap"));
            ours.collect()
        };
        let before = request(Asker::Background, "overlap: before".into());
        drop(before);
        std::thread::sleep(Duration::from_millis(2));
        let ending = request(Asker::Background, "overlap: ending".into());
        let since = Instant::now();
        drop(ending);
        let starting = request(Asker::Answer, "overlap: starting".into());
        assert_eq!(ran(since), ["overlap: ending", "overlap: starting"]);
        drop(starting);
        assert_eq!(ran(since), ["overlap: ending", "overlap: starting"], "it ran for a part of the time");
    }

    #[tokio::test]
    async fn two_answers_at_once_keep_their_own_stages_and_words() {
        let both = Arc::new(tokio::sync::Barrier::new(2));
        let run = |name: &'static str, word: &'static str| {
            let (answer, both) = (Answer::begin(name.into()), both.clone());
            async move {
                let work = async {
                    both.wait().await;
                    stage(name);
                    both.wait().await;
                    assert_eq!(answering().as_deref(), Some(name));
                    answer.wrote(word);
                    tokens(StreamUsage { output_tokens: word.len() as u64 * 100, ..Default::default() });
                    both.wait().await;
                    both.wait().await;
                };
                answer.run(work).await;
                let stages: Vec<_> = answer.progress().stages.iter().map(|(name, _)| *name).collect();
                let written = answer.progress().usage.as_ref().map(|usage| usage.output_tokens);
                (stages, answer.text(), written)
            }
        };
        let (first, second) = tokio::join!(tokio::spawn(run("prompt", "one")), tokio::spawn(run("rag: search", "three")));
        assert_eq!(first.unwrap(), (vec!["preparing", "prompt", "model writing"], "one".to_string(), Some(300)));
        assert_eq!(second.unwrap(), (vec!["preparing", "rag: search", "model writing"], "three".to_string(), Some(500)));
    }

    #[test]
    fn an_answer_is_named_by_what_it_is_to_and_its_request() {
        assert_eq!(answer_name("s3", "1f2e3d4c-aaaa-bbbb"), "s3/1f2e3d4c");
        assert_eq!(answer_name("Recap", "mine"), "Recap/mine");
        assert!(answering().is_none(), "no answer runs here");
        assert_eq!([0, 1, 3].map(company), ["alone", "beside 1 other", "beside up to 3 others"]);
    }

    #[test]
    fn a_sentence_that_went_on_is_timed_by_its_new_end() {
        turn_started("grown", 5, 77);
        ready(9_000_001, "grown", 5, Some(100), 200);
        let running = sentence(9_000_001);
        ready(9_000_001, "grown", 5, Some(900), 950);
        let times = sentence(9_000_001);
        assert_eq!((times.spoken, times.ready, times.clock_lead.is_some()), (Some(900), Some(950), true));
        assert_eq!(running.spoken, Some(100), "the answer already running has its own copy");
        assert!(!clock_moved("grown", 5));
        state().get().turns.insert(("grown".into(), 5), (77, clock_lead() - 60_000));
        assert!(clock_moved("grown", 5));
    }
}
