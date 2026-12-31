//! What the pipeline keeps for one meeting: both sides' turns become sentences
//! with the talk before them. It lives from the meeting's start to its end, so a
//! restart of the audio capture loses nothing. While question detection is on
//! they go to the classifier, and its verdicts to the meeting's questions. The
//! log has their text in its verbose mode alone.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use super::questions::classifier::{Dialogue, LocalClassifier, TIMEOUT, WINDOW};
use super::questions::model::ModelConfig;
use super::questions::queue::{ClassificationQueue, Classifier, Outbox};
use super::questions::sentences::{normalized, Sentence, SentenceEvent, SentenceTracker};
use super::questions::settings::ClassifierSettings;
use super::side::turns::{TurnEvent, TurnKind};
use super::side::Party;
use super::trace;
use crate::sentence_split::split;
use crate::stt::time::clock_time;

/// A new or changed sentence and the talk before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    pub event: SentenceEvent,
    pub context: String,
}

/// What a meeting classifies with, as the settings were when it started.
pub struct ClassifierSetup {
    /// Talk shown before the judged sentence.
    pub window: Duration,
    /// Time one call gets.
    pub timeout: Duration,
    /// `None` until the user sets the classifier up.
    pub classifier: Option<Arc<dyn Classifier>>,
}

impl Default for ClassifierSetup {
    fn default() -> Self {
        Self {
            window: WINDOW,
            timeout: TIMEOUT,
            classifier: None,
        }
    }
}

impl ClassifierSetup {
    pub fn from_settings(settings: &ClassifierSettings) -> Self {
        let classifier = if settings.model.trim().is_empty() {
            log::info!("The classifier is not set up: no model picked");
            None
        } else {
            let config = ModelConfig {
                provider: settings.provider.clone(),
                base_url: None,
                model: settings.model.clone(),
            };
            let (prompt, examples) = (settings.prompt.as_deref(), settings.examples.as_deref());
            log::info!(
                "Classifier: {} in {:?}, {} s of talk as context, {} s per call, {} instructions, {} examples",
                settings.model, settings.provider, settings.window_seconds, settings.timeout_seconds,
                if prompt.is_some() { "the user's" } else { "default" },
                if examples.is_some() { "the user's" } else { "default" },
            );
            match LocalClassifier::new(config, prompt, examples) {
                Ok(classifier) => Some(Arc::new(classifier) as Arc<dyn Classifier>),
                Err(error) => {
                    log::warn!("The classifier can't be used: {error:?}");
                    None
                }
            }
        };
        Self {
            window: Duration::from_secs(settings.window_seconds),
            timeout: Duration::from_secs(settings.timeout_seconds),
            classifier,
        }
    }
}

/// What one side has said, for the log.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Tally {
    turns: u64,
    sentences: u64,
}

struct State {
    sentences: SentenceTracker,
    dialogue: Dialogue,
    /// By [`Party::index`].
    said: [Tally; 2],
    /// The unfinished sentence last logged, by [`Party::index`].
    waiting: [String; 2],
    /// Every text of the open turns and when it came (epoch ms), for the log.
    versions: HashMap<u64, Vec<(u64, String)>>,
    /// The finished turns, for the log.
    finals: Vec<(u64, Party, String)>,
    /// Question Detection is on.
    detection: bool,
    /// `None` until the user sets the classifier up.
    classifier: Option<Arc<dyn Classifier>>,
    /// Time one call gets.
    timeout: Duration,
    /// There while question detection is on and the classifier is set up.
    queue: Option<ClassificationQueue>,
}

pub struct MeetingPipeline {
    meeting_id: String,
    /// Where the verdicts go.
    outbox: Arc<dyn Outbox>,
    /// The two sides report from their own tasks.
    state: Mutex<State>,
}

impl MeetingPipeline {
    fn new(meeting_id: &str, setup: ClassifierSetup, outbox: Arc<dyn Outbox>) -> Self {
        Self {
            meeting_id: meeting_id.to_string(),
            outbox,
            state: Mutex::new(State {
                sentences: SentenceTracker::default(),
                dialogue: Dialogue::new(setup.window),
                said: Default::default(),
                waiting: Default::default(),
                versions: HashMap::new(),
                finals: Vec::new(),
                detection: false,
                classifier: setup.classifier,
                timeout: setup.timeout,
                queue: None,
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Turn classification on or off; the same value again changes nothing.
    /// What was said while it was off is never judged. Turning it off cancels
    /// the running call and forgets the waiting sentences. Turning it on needs
    /// a tokio runtime.
    fn set_detection(&self, on: bool) {
        let mut state = self.state();
        state.detection = on;
        if on {
            self.classify(&mut state);
        } else if state.queue.take().is_some() {
            log::info!("Meeting {}: classification stopped", self.meeting_id);
            self.outbox.classifier_down(false);
        }
    }

    /// The user set the classifier up. A meeting that already has one keeps it.
    /// Needs a tokio runtime.
    fn set_up(&self, settings: &ClassifierSettings) {
        let mut state = self.state();
        if state.classifier.is_some() {
            return;
        }
        let setup = ClassifierSetup::from_settings(settings);
        state.dialogue.set_window(setup.window);
        (state.classifier, state.timeout) = (setup.classifier, setup.timeout);
        self.classify(&mut state);
    }

    /// Start classifying if it is wanted, possible and not running yet.
    fn classify(&self, state: &mut State) {
        if !state.detection || state.queue.is_some() {
            return;
        }
        if let Some(classifier) = state.classifier.clone() {
            log::info!("Meeting {}: classification started", self.meeting_id);
            state.queue = Some(ClassificationQueue::start(classifier, state.timeout, self.outbox.clone()));
        }
    }

    /// Take a turn of either side; the sentences it made or changed.
    pub fn apply(&self, turn: &TurnEvent, now_ms: u64) -> Vec<Heard> {
        let mut state = self.state();
        state.dialogue.apply(turn, now_ms);
        if turn.kind == TurnKind::Ended {
            state.said[turn.party.index()].turns += 1;
            if let Some(end_ms) = turn.end_ms {
                let after = now_ms.saturating_sub(end_ms);
                log::info!("{} turn {} closed {after} ms after its last speech, the silence that closes a turn included", turn.party.label(), turn.turn_id);
                if !trace::clock_moved(turn.party.label(), turn.start_ms) {
                    trace::sample(format!("turn ({}): last voice to closed", turn.party.label()), after);
                }
            }
        }
        let versions = state.versions.entry(turn.turn_id).or_default();
        if !turn.text.is_empty() && versions.last().is_none_or(|(_, text)| *text != turn.text) {
            versions.push((now_ms, turn.text.clone()));
        }
        let events = state.sentences.apply(turn, now_ms);
        if log::log_enabled!(log::Level::Debug) {
            let waiting = state.sentences.waiting(turn).unwrap_or_default().to_string();
            if !waiting.is_empty() && waiting != state.waiting[turn.party.index()] {
                log::debug!("{} turn {} waits for the next words: \"{waiting}\"", turn.party.label(), turn.turn_id);
            }
            state.waiting[turn.party.index()] = waiting;
        }
        let heard = events
            .into_iter()
            .map(|event| {
                let (kind, sentence) = match &event {
                    SentenceEvent::Ready(sentence) => {
                        state.said[sentence.party.index()].sentences += 1;
                        ("ready", sentence)
                    }
                    SentenceEvent::Grown(sentence) => ("grown", sentence),
                    SentenceEvent::Revised(sentence) => ("revised", sentence),
                };
                // Before the queue has it: see `Outbox::revise`.
                let changed = sentence.party == Party::Them && !matches!(event, SentenceEvent::Ready(_));
                let late = changed && self.outbox.revise(sentence);
                let context = state.dialogue.before(sentence);
                log_sentence(kind, sentence, &context, now_ms);
                log_times(kind, sentence, state.versions.get(&turn.turn_id), now_ms);
                if kind == "ready" {
                    let followed = turn.text.get(sentence.span.end..).is_some_and(|rest| rest.contains(char::is_alphanumeric));
                    let why = match turn.kind {
                        _ if followed => "it is settled and the next words appeared",
                        TurnKind::EagerEnd => "the speaker has probably finished; the turn is still open",
                        _ => "the turn ended",
                    };
                    log::debug!("Sentence {} is ready because {why}", sentence.id);
                }
                if let Some(queue) = &state.queue {
                    queue.push(event.clone(), context.clone(), late);
                }
                Heard { event, context }
            })
            .collect();
        if turn.kind == TurnKind::Ended {
            let versions = state.versions.remove(&turn.turn_id).unwrap_or_default();
            if let Some((_, text)) = versions.last() {
                state.finals.push((turn.start_ms, turn.party, text.clone()));
            }
            log_versions(turn, &versions);
            trace::turn_ended(turn.party.label(), turn.start_ms);
        }
        heard
    }

    /// The meeting is over: stop classifying and sum it up.
    fn close(&self) {
        self.set_detection(false);
        let mut finals = std::mem::take(&mut self.state().finals);
        finals.sort_by_key(|(start_ms, ..)| *start_ms);
        log::debug!("Meeting {}: FINAL TRANSCRIPT, {} turns", self.meeting_id, finals.len());
        for (start_ms, party, text) in finals {
            log::debug!("FINAL {} {}: {text}", clock_time(start_ms), party.label());
        }
        let [you, them] = self.state().said;
        log::info!(
            "Meeting {}: pipeline removed. You: {} turns, {} sentences; Them: {} turns, {} sentences",
            self.meeting_id, you.turns, you.sentences, them.turns, them.sentences
        );
    }
}

fn log_sentence(kind: &str, sentence: &Sentence, context: &str, now_ms: u64) {
    log::info!(
        "Sentence {} {kind}: {}, turn {}, {} chars, {} ms into the turn, {} context lines",
        sentence.id,
        sentence.party.label(),
        sentence.turn_id,
        sentence.text.chars().count(),
        now_ms.saturating_sub(sentence.turn_start_ms),
        context.lines().count()
    );
    log::debug!("Sentence {} text: {}", sentence.id, sentence.text);
}

/// When the sentence was said, first read as it does now, and was handed on.
fn log_times(kind: &str, sentence: &Sentence, versions: Option<&Vec<(u64, String)>>, now_ms: u64) {
    let side = sentence.party.label();
    // What the provider told is about the text as it was first ready.
    let told = sentence.spoken_ms.filter(|_| kind == "ready");
    let spoken = trace::spoken_at(side, sentence.turn_start_ms, sentence.span.end).or(told);
    let words: Vec<String> = normalized(&sentence.text).collect();
    let whole = |text: &str| split(text).into_iter().any(|span| normalized(&text[span]).eq(words.iter().cloned()));
    let seen = versions.into_iter().flatten().find(|(_, text)| whole(text)).map_or(now_ms, |(at, _)| *at);
    if kind != "revised" {
        trace::ready(sentence.id, side, sentence.turn_start_ms, spoken, now_ms);
    }
    if kind == "ready" && !trace::clock_moved(side, sentence.turn_start_ms) {
        if let Some(spoken) = spoken {
            trace::sample("sentence: speech end to whole text", seen.saturating_sub(spoken));
            trace::sample("sentence: speech end to ready", now_ms.saturating_sub(spoken));
        }
        trace::sample("sentence: whole text to ready", now_ms.saturating_sub(seen));
    }
    let after = |at: u64| spoken.map_or("unknown".to_string(), |spoken| at.saturating_sub(spoken).to_string());
    log::info!(
        "Sentence {} times: speech ended at {} | the text was whole {} ms after that, at {} | {kind} {} ms after the speech, {} ms after the whole text",
        sentence.id,
        spoken.map_or("unknown".into(), clock_time),
        after(seen),
        clock_time(seen),
        after(now_ms),
        now_ms.saturating_sub(seen),
    );
}

/// The turn's final text, and for each of its sentences how it read on the way.
fn log_versions(turn: &TurnEvent, versions: &[(u64, String)]) {
    if !log::log_enabled!(log::Level::Debug) || !crate::logging::verbose() {
        return;
    }
    let Some((_, last)) = versions.last() else { return };
    let (side, id) = (turn.party.label(), turn.turn_id);
    log::debug!("{side} turn {id} FINAL after {} versions: \"{last}\"", versions.len());
    let spans = split(last);
    for (index, span) in spans.iter().enumerate() {
        let words: Vec<String> = normalized(&last[span.clone()]).collect();
        let mut history: Vec<(u64, &str)> = Vec::new();
        for (at, text) in versions {
            let alike = split(text)
                .into_iter()
                .map(|part| {
                    let same = normalized(&text[part.clone()]).filter(|word| words.contains(word)).count();
                    (same, usize::MAX - part.start.abs_diff(span.start), part)
                })
                .max_by_key(|(same, near, _)| (*same, *near));
            let Some((same, _, part)) = alike else { continue };
            // Something else was there before this sentence.
            let count = normalized(&text[part.clone()]).count();
            if same * 2 >= count.max(1) && history.last().is_none_or(|(_, before)| *before != &text[part.clone()]) {
                history.push((*at, &text[part]));
            }
        }
        log::debug!("{side} turn {id} sentence {}/{}: {} versions", index + 1, spans.len(), history.len());
        for (at, text) in history {
            log::debug!("    {} \"{text}\"", clock_time(at));
        }
    }
}

/// The running meeting's pipeline, if a meeting runs.
#[derive(Default)]
pub struct LivePipeline(Mutex<Option<Arc<MeetingPipeline>>>);

impl LivePipeline {
    /// Start the pipeline of `meeting_id`, dropping one still there.
    /// `detection` is the Question Detection setting; the verdicts go to `outbox`.
    pub fn start(
        &self,
        meeting_id: &str,
        setup: ClassifierSetup,
        detection: bool,
        outbox: Arc<dyn Outbox>,
    ) {
        let mut slot = self.slot();
        if let Some(previous) = slot.take() {
            previous.close();
        }
        let pipeline = Arc::new(MeetingPipeline::new(meeting_id, setup, outbox));
        log::info!("Meeting {meeting_id}: pipeline created");
        pipeline.set_detection(detection);
        *slot = Some(pipeline);
    }

    /// Question Detection was switched; without a meeting nothing happens.
    pub fn set_detection(&self, on: bool) {
        if let Some(pipeline) = self.slot().as_ref() {
            pipeline.set_detection(on);
        }
    }

    /// The classifier's settings changed: a meeting without one takes it now,
    /// any other from the next meeting. Needs a tokio runtime.
    pub fn set_up(&self, settings: &ClassifierSettings) {
        if let Some(pipeline) = self.slot().as_ref() {
            pipeline.set_up(settings);
        }
    }

    /// Drop the pipeline of `meeting_id`; another id changes nothing.
    pub fn end(&self, meeting_id: &str) {
        let mut slot = self.slot();
        if slot
            .as_ref()
            .is_some_and(|pipeline| pipeline.meeting_id == meeting_id)
        {
            if let Some(pipeline) = slot.take() {
                pipeline.close();
            }
        }
    }

    /// The running meeting's pipeline, for whoever feeds it. Weak: what a
    /// meeting's capture still hears after it ended reaches nothing, not even
    /// the next meeting.
    pub fn current(&self) -> Weak<MeetingPipeline> {
        self.slot().as_ref().map(Arc::downgrade).unwrap_or_default()
    }

    fn slot(&self) -> MutexGuard<'_, Option<Arc<MeetingPipeline>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests;
