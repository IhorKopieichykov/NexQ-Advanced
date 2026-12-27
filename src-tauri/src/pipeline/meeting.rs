//! What the pipeline keeps for one meeting: both sides' turns become sentences
//! with the talk before them. It lives from the meeting's start to its end, so a
//! restart of the audio capture loses nothing. While question detection is on
//! they go to the classifier, whose verdicts only show in the log for now. The
//! log has their text in its verbose mode alone.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use super::questions::classifier::{Dialogue, LocalClassifier, TIMEOUT, WINDOW};
use super::questions::model::ModelConfig;
use super::questions::queue::{
    ClassificationQueue, Classified, Classifier, Outbox, Question, Verdict,
};
use super::questions::sentences::{Sentence, SentenceEvent, SentenceTracker};
use super::questions::settings::ClassifierSettings;
use super::side::turns::{TurnEvent, TurnKind};

/// A new or grown sentence and the talk before it.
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
    /// There while question detection is on and the classifier is set up.
    queue: Option<ClassificationQueue>,
}

/// Where the verdicts go until the answer queue takes them: the log.
struct LogOutbox;

impl Outbox for LogOutbox {
    fn questions(&self) -> Vec<Question> {
        Vec::new()
    }

    fn deliver(&self, classified: Classified) {
        let id = classified.sentence.id;
        let now_ms = chrono::Utc::now().timestamp_millis() as u64;
        let after = now_ms.saturating_sub(classified.sentence.ready_at_ms);
        let verdict = match &classified.verdict {
            Verdict::Answer(_) => "yes",
            Verdict::Skip => "no",
            Verdict::Failed(_) => "failed",
        };
        log::info!("Sentence {id} verdict: {verdict}, {after} ms after it was ready");
        if let Verdict::Answer(judgement) = &classified.verdict {
            log::debug!("Sentence {id} question: {}", judgement.question);
        }
    }
}

pub struct MeetingPipeline {
    meeting_id: String,
    classifier: Option<Arc<dyn Classifier>>,
    timeout: Duration,
    /// The two sides report from their own tasks.
    state: Mutex<State>,
}

impl MeetingPipeline {
    fn new(meeting_id: &str, setup: ClassifierSetup) -> Self {
        Self {
            meeting_id: meeting_id.to_string(),
            classifier: setup.classifier,
            timeout: setup.timeout,
            state: Mutex::new(State {
                sentences: SentenceTracker::default(),
                dialogue: Dialogue::new(setup.window),
                said: Default::default(),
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
        if !on {
            if state.queue.take().is_some() {
                log::info!("Meeting {}: classification stopped", self.meeting_id);
            }
            return;
        }
        let Some(classifier) = self.classifier.clone() else {
            return;
        };
        if state.queue.is_none() {
            log::info!("Meeting {}: classification started", self.meeting_id);
            let outbox = Arc::new(LogOutbox);
            state.queue = Some(ClassificationQueue::start(classifier, self.timeout, outbox));
        }
    }

    /// Take a turn of either side; the sentences it made or lengthened.
    pub fn apply(&self, turn: &TurnEvent, now_ms: u64) -> Vec<Heard> {
        let mut state = self.state();
        state.dialogue.apply(turn, now_ms);
        if turn.kind == TurnKind::Ended {
            state.said[turn.party.index()].turns += 1;
        }
        let events = state.sentences.apply(turn, now_ms);
        events
            .into_iter()
            .map(|event| {
                let (kind, sentence) = match &event {
                    SentenceEvent::Ready(sentence) => {
                        state.said[sentence.party.index()].sentences += 1;
                        ("ready", sentence)
                    }
                    SentenceEvent::Grown(sentence) => ("grown", sentence),
                };
                let context = state.dialogue.before(sentence);
                log_sentence(kind, sentence, &context, now_ms);
                if let Some(queue) = &state.queue {
                    queue.push(event.clone(), context.clone());
                }
                Heard { event, context }
            })
            .collect()
    }

    /// The meeting is over: stop classifying and sum it up.
    fn close(&self) {
        self.set_detection(false);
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

/// The running meeting's pipeline, if a meeting runs.
#[derive(Default)]
pub struct LivePipeline(Mutex<Option<Arc<MeetingPipeline>>>);

impl LivePipeline {
    /// Start the pipeline of `meeting_id`, dropping one still there.
    /// `detection` is the Question Detection setting.
    pub fn start(&self, meeting_id: &str, setup: ClassifierSetup, detection: bool) {
        let mut slot = self.slot();
        if let Some(previous) = slot.take() {
            previous.close();
        }
        let pipeline = Arc::new(MeetingPipeline::new(meeting_id, setup));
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
