//! The other side's sentences waiting for the classifier, judged one at a time
//! in the order they came. A sentence that grew, at once ([`SentenceEvent::Grown`])
//! or by several small changes since it was judged:
//! - still waiting: is judged with its new text, in its old place;
//! - being judged: a "yes" carries the new text, anything else judges it again;
//! - skipped or failed: is judged again, at the end of the queue;
//! - already a "yes": is judged again when its answer started without the new
//!   words; before that its question takes them.
//!
//! Nothing is judged before the classifier is warm, so the first sentences don't
//! spend their timeout on a model still loading.
//!
//! The outbox is told when the classifier stops answering and when it is back.
//! While it is away and nothing waits, it is tried from time to time.
//!
//! Dropping the queue ends the session: the running call is cancelled, what
//! waits is discarded.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::intelligence::interview::Category;
use crate::pipeline::side::Party;

use crate::pipeline::trace::{self, Asker};

use super::sentences::{went_on, Sentence, SentenceEvent};

/// How many sentences are remembered; only judged ones are forgotten.
const KEPT: usize = 256;

/// How long the sentences wait for the classifier to warm up.
const WARM_UP_LIMIT: Duration = Duration::from_secs(60);

/// Failed calls in a row that mean the classifier is down: a single one may only
/// have been slow.
const DOWN_AFTER: usize = 2;

/// How long a classifier that is down is left alone before it is tried again.
const RETRY_AFTER: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClassifyError {
    /// The model answered something else than a verdict. Tried once more.
    InvalidReply,
    Timeout,
    Failed(String),
}

impl ClassifyError {
    /// Without the server's words, which may quote the transcript.
    fn kind(&self) -> &'static str {
        match self {
            Self::InvalidReply => "invalid reply",
            Self::Timeout => "timeout",
            Self::Failed(_) => "request failed",
        }
    }
}

/// What the classifier says about a sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Judgement {
    pub category: Category,
    /// It is the rest of the other side's previous sentence, which the speech
    /// recognizer cut in two.
    #[serde(default)]
    pub continues: bool,
}

impl Judgement {
    /// Whether `sentence`, judged so, gets an answer.
    pub fn verdict(self, sentence: &str) -> Verdict {
        match self.category {
            category if category.needs_answer() => Verdict::Answer(Some(category)),
            // The two contradict each other, and a missed question is the worse mistake.
            Category::Statement if sentence.ends_with('?') => Verdict::Answer(None),
            _ => Verdict::Skip,
        }
    }
}

#[async_trait]
pub trait Classifier: Send + Sync {
    /// Get ready for the first sentence, e.g. load the model.
    async fn warm_up(&self) -> Result<(), ClassifyError> {
        Ok(())
    }

    /// What `sentence` is, given the talk before it and the other side's
    /// `previous` sentence.
    async fn classify(
        &self,
        sentence: &str,
        context: &str,
        previous: Option<&str>,
    ) -> Result<Judgement, ClassifyError>;
}

/// The queue's other end: the answer queue.
pub trait Outbox: Send + Sync {
    fn deliver(&self, classified: Classified);
    /// A sentence of the other side changed, judged or not. Called before a
    /// verdict can carry the new text. Whether an answer started without words
    /// the sentence has now, so that it needs another look.
    fn revise(&self, sentence: &Sentence) -> bool;
    /// The classifier stopped answering, or answers again.
    fn classifier_down(&self, down: bool);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Without a category only the need for an answer is known.
    Answer(Option<Category>),
    Skip,
    /// Not a "no": nobody knows whether the sentence needs an answer.
    Failed(ClassifyError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classified {
    pub sentence: Sentence,
    /// The sentences this one continues, oldest first: with it they are one.
    pub pieces: Vec<Sentence>,
    /// As it was when the sentence was queued.
    pub context: String,
    pub verdict: Verdict,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Waiting,
    Running {
        grown: bool,
    },
    Answered,
    /// Skipped or failed: a longer version is worth another look.
    Unanswered,
}

struct Entry {
    sentence: Sentence,
    context: String,
    status: Status,
    /// The text of the last call.
    judged: String,
    /// Since when it waits, why, and how often it was judged; for the log.
    since: Instant,
    why: &'static str,
    calls: usize,
    /// The sentence this one is the rest of.
    continues: Option<u64>,
}

/// A sentence to judge, as it goes to the classifier.
struct Job {
    id: u64,
    text: String,
    context: String,
    /// The other side's sentence before it.
    previous: Option<(u64, String)>,
    waited: Duration,
    why: &'static str,
    call: usize,
    /// Sentences still waiting behind it.
    behind: usize,
}

#[derive(Default)]
struct State {
    /// By sentence id, which grows with every new sentence.
    entries: BTreeMap<u64, Entry>,
    waiting: VecDeque<u64>,
}

impl State {
    fn push(&mut self, event: SentenceEvent, context: String, late: bool) {
        match event {
            SentenceEvent::Ready(sentence) => {
                let id = sentence.id;
                // The user's own words are only context.
                if sentence.party != Party::Them {
                    return;
                }
                if self.entries.contains_key(&id) {
                    return;
                }
                self.entries.insert(
                    id,
                    Entry {
                        sentence,
                        context,
                        status: Status::Waiting,
                        judged: String::new(),
                        since: Instant::now(),
                        why: "a new sentence",
                        calls: 0,
                        continues: None,
                    },
                );
                self.waiting.push_back(id);
                self.forget_old();
            }
            SentenceEvent::Grown(sentence) => self.change(sentence, true, late),
            SentenceEvent::Revised(sentence) => self.change(sentence, false, late),
        }
    }

    /// `late`: its answer started without the new words.
    fn change(&mut self, sentence: Sentence, grown: bool, late: bool) {
        let id = sentence.id;
        let Some(entry) = self.entries.get_mut(&id) else {
            return;
        };
        let more = grown || went_on(&entry.judged, &sentence.text);
        entry.sentence = sentence;
        match entry.status {
            Status::Running { grown } => entry.status = Status::Running { grown: grown || more },
            Status::Unanswered if more => self.wait_again(id, "it went on after a \"no\" or a failure"),
            Status::Answered if late => self.wait_again(id, "it went on after its answer had started"),
            // A call still to come reads the new text.
            Status::Waiting | Status::Answered | Status::Unanswered => {}
        }
    }

    fn wait_again(&mut self, id: u64, why: &'static str) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.status = Status::Waiting;
            (entry.since, entry.why) = (Instant::now(), why);
            self.waiting.push_back(id);
            log::info!("Sentence {id} is judged again: {why}, {} waiting", self.waiting.len());
        }
    }

    /// The next sentence to judge.
    fn start(&mut self) -> Option<Job> {
        let id = self.waiting.pop_front()?;
        let previous = self.entries.range(..id).next_back();
        let previous = previous.map(|(&id, entry)| (id, entry.sentence.text.clone()));
        let entry = self.entries.get_mut(&id)?;
        entry.status = Status::Running { grown: false };
        entry.judged = entry.sentence.text.clone();
        entry.calls += 1;
        Some(Job {
            id,
            text: entry.sentence.text.clone(),
            context: entry.context.clone(),
            previous,
            waited: entry.since.elapsed(),
            why: entry.why,
            call: entry.calls,
            behind: self.waiting.len(),
        })
    }

    /// What to report; nothing when the sentence has to be judged again.
    fn finish(
        &mut self,
        job: &Job,
        result: Result<Judgement, ClassifyError>,
    ) -> Option<Classified> {
        let entry = self.entries.get_mut(&job.id)?;
        let grown = entry.status == Status::Running { grown: true };
        let continues = result.as_ref().is_ok_and(|judgement| judgement.continues);
        entry.continues = job.previous.as_ref().map(|(id, _)| *id).filter(|_| continues);
        let verdict = result.map_or_else(Verdict::Failed, |judgement| judgement.verdict(&job.text));
        if verdict == Verdict::Answer(None) {
            log::info!("Sentence {}: \"statement\" is overruled, a sentence with a question mark is a question", job.id);
        }
        // Grown meanwhile: a "yes" is for all of it.
        if matches!(verdict, Verdict::Answer(_)) {
            entry.status = Status::Answered;
        } else if grown {
            entry.status = Status::Waiting;
            (entry.since, entry.why) = (Instant::now(), "it went on during the call");
            self.waiting.push_back(job.id);
            log::info!("Sentence {}: the verdict is dropped, it went on during the call and waits again", job.id);
            return None;
        } else {
            entry.status = Status::Unanswered;
        }
        let classified = Classified {
            sentence: entry.sentence.clone(),
            context: entry.context.clone(),
            pieces: self.pieces(job.id),
            verdict,
        };
        self.forget_old();
        Some(classified)
    }

    /// The sentences `id` continues, oldest first.
    fn pieces(&self, id: u64) -> Vec<Sentence> {
        let before = |id: &u64| self.entries.get(id)?.continues;
        let mut pieces: Vec<Sentence> = std::iter::successors(before(&id), before)
            .filter_map(|id| self.entries.get(&id))
            .map(|entry| entry.sentence.clone())
            .collect();
        pieces.reverse();
        pieces
    }

    fn forget_old(&mut self) {
        while self.entries.len() > KEPT {
            let judged = |(_, entry): &(&u64, &Entry)| {
                matches!(entry.status, Status::Answered | Status::Unanswered)
            };
            let Some(id) = self.entries.iter().find(judged).map(|(id, _)| *id) else {
                return;
            };
            self.entries.remove(&id);
        }
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Notify,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One meeting's classification queue and the task that works it off.
pub struct ClassificationQueue {
    shared: Arc<Shared>,
    worker: JoinHandle<()>,
}

impl ClassificationQueue {
    /// Warms `classifier` up at once; each attempt then gets `timeout`. Needs a
    /// tokio runtime.
    pub fn start(
        classifier: Arc<dyn Classifier>,
        timeout: Duration,
        outbox: Arc<dyn Outbox>,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let worker = tokio::spawn(work(shared.clone(), classifier, timeout, outbox));
        Self { shared, worker }
    }

    /// Never waits for the classifier. `context` is the talk before a new
    /// sentence; a changed one keeps the context it was queued with. `late` is
    /// what [`Outbox::revise`] said about it.
    pub fn push(&self, event: SentenceEvent, context: String, late: bool) {
        let mut state = self.shared.state();
        state.push(event, context, late);
        trace::gauge("classifier queue", state.waiting.len());
        let waits = !state.waiting.is_empty();
        drop(state);
        if waits {
            self.shared.changed.notify_one();
        }
    }
}

impl Drop for ClassificationQueue {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

async fn work(
    shared: Arc<Shared>,
    classifier: Arc<dyn Classifier>,
    timeout: Duration,
    outbox: Arc<dyn Outbox>,
) {
    let mut health = Health { outbox: outbox.clone(), failures: 0, down: false };
    if !warm_up(classifier.as_ref()).await {
        health.set_down(true);
    }
    let mut first = true;
    loop {
        let next = shared.state().start();
        let Some(job) = next else {
            tokio::select! {
                biased;
                _ = shared.changed.notified() => {}
                _ = answers_again(classifier.as_ref(), timeout), if health.down => health.set_down(false),
            }
            continue;
        };
        let id = job.id;
        let previous = job.previous.as_ref().map(|(_, text)| text.as_str());
        let waited = job.waited.as_millis() as u64;
        trace::gauge("classifier queue", job.behind);
        trace::sample("classifier: waiting", waited);
        log::info!(
            "Sentence {id} goes to the classifier: call {}, because it is {}, waited {waited} ms, {} more waiting, {} context lines, previous sentence {}",
            job.call,
            job.why,
            job.behind,
            job.context.lines().count(),
            job.previous.as_ref().map_or("none".into(), |(id, _)| id.to_string()),
        );
        let started = Instant::now();
        let called = std::time::Instant::now();
        let attempt = || async {
            tokio::time::timeout(timeout, classifier.classify(&job.text, &job.context, previous))
                .await
                .unwrap_or(Err(ClassifyError::Timeout))
        };
        let mut result = attempt().await;
        if result == Err(ClassifyError::InvalidReply) {
            log::warn!("Sentence {id}: the classifier's reply could not be read after {} ms, asking once more", started.elapsed().as_millis());
            trace::count("classifier retries");
            result = attempt().await;
        }
        let took = started.elapsed().as_millis() as u64;
        let beside = trace::requests_since(called);
        trace::sample(sampled_as(&result, &beside), took);
        if std::mem::take(&mut first) {
            trace::sample("classifier: first call, waiting", waited);
            trace::sample("classifier: first call", took);
        }
        let beside: Vec<String> = beside.into_iter().map(|(_, what)| what).collect();
        let beside = if beside.is_empty() { "alone".into() } else { format!("beside {}", beside.join(", ")) };
        trace::note(id, |times| (times.judge_waited, times.judge_took) = (Some(waited), Some(took)));
        match &result {
            Ok(judgement) => log::info!(
                "Sentence {id}: the classifier took {took} ms, {beside}: {:?}, continues the previous: {}",
                judgement.category,
                judgement.continues
            ),
            Err(error) => {
                trace::count(format!("classifier failures, {}", error.kind()));
                log::warn!(
                    "Classification of sentence {id} failed after {took} ms, {beside}: {}",
                    error.kind()
                );
                log::debug!("Sentence {id} error: {error:?}");
            }
        }
        health.called(result.is_ok());
        let classified = shared.state().finish(&job, result);
        if let Some(classified) = classified {
            log_verdict(&classified);
            outbox.deliver(classified);
        }
    }
}

/// Whether the classifier answers, as far as its calls tell.
struct Health {
    outbox: Arc<dyn Outbox>,
    /// Failed calls in a row.
    failures: usize,
    down: bool,
}

impl Health {
    fn called(&mut self, answered: bool) {
        self.failures = if answered { 0 } else { self.failures + 1 };
        if answered || self.failures >= DOWN_AFTER {
            self.set_down(!answered);
        }
    }

    fn set_down(&mut self, down: bool) {
        if self.down == down {
            return;
        }
        (self.down, self.failures) = (down, 0);
        if down {
            trace::count("classifier outages");
            log::warn!("The classifier is not answering: every sentence counts as a question until it is back");
        } else {
            log::info!("The classifier answers again");
        }
        self.outbox.classifier_down(down);
    }
}

/// Ends once the classifier gives a verdict in time: a server that is back may
/// still have to load the model, or be too slow with it.
async fn answers_again(classifier: &dyn Classifier, timeout: Duration) {
    loop {
        tokio::time::sleep(RETRY_AFTER).await;
        if !matches!(tokio::time::timeout(WARM_UP_LIMIT, classifier.warm_up()).await, Ok(Ok(()))) {
            continue;
        }
        if matches!(tokio::time::timeout(timeout, classifier.classify("Hello.", "", None)).await, Ok(Ok(_))) {
            return;
        }
    }
}

/// The summary's name for a call: what ran beside it on this machine may have
/// slowed it down.
fn sampled_as(result: &Result<Judgement, ClassifyError>, beside: &[(Asker, String)]) -> String {
    let count = |asker| beside.iter().filter(|(who, _)| *who == asker).count();
    match result {
        Err(_) => "classifier: failed calls".into(),
        Ok(_) if count(Asker::Background) > 0 => "classifier: calls beside a background request".into(),
        Ok(_) => match count(Asker::Answer) {
            0 => "classifier: calls alone".into(),
            1 => "classifier: calls beside an answer".into(),
            answers => format!("classifier: calls beside {answers} answers"),
        },
    }
}

fn log_verdict(classified: &Classified) {
    let sentence = &classified.sentence;
    let now_ms = chrono::Utc::now().timestamp_millis() as u64;
    let after = now_ms.saturating_sub(sentence.ready_at_ms);
    let verdict = match &classified.verdict {
        Verdict::Answer(_) => "yes",
        Verdict::Skip => "no",
        Verdict::Failed(_) => "failed",
    };
    trace::note(sentence.id, |times| times.verdict = Some(now_ms));
    log::info!(
        "Sentence {} verdict: {verdict}, continues {} sentences, {after} ms after it was first ready",
        sentence.id,
        classified.pieces.len()
    );
}

/// A classifier that fails or takes too long gets the sentences anyway, each to
/// its own verdict. Whether it answered.
async fn warm_up(classifier: &dyn Classifier) -> bool {
    let started = Instant::now();
    let result = tokio::time::timeout(WARM_UP_LIMIT, classifier.warm_up())
        .await
        .unwrap_or(Err(ClassifyError::Timeout));
    let took = started.elapsed().as_millis() as u64;
    match &result {
        Ok(()) => {
            trace::sample("classifier: warm-up", took);
            log::info!("Classifier warm-up took {took} ms");
        }
        Err(error) => {
            trace::sample("classifier: failed warm-up", took);
            log::warn!(
                "Classifier warm-up failed after {took} ms: {}",
                error.kind()
            );
            log::debug!("Classifier warm-up error: {error:?}");
        }
    }
    result.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    type Reply = Result<Judgement, ClassifyError>;

    const YES: Reply = Ok(Judgement { category: Category::SystemDesign, continues: false });
    const NO: Reply = Ok(Judgement { category: Category::SmallTalk, continues: false });
    const ANSWER: Verdict = Verdict::Answer(Some(Category::SystemDesign));

    struct Results {
        verdicts: mpsc::UnboundedSender<Classified>,
        /// Every report about the classifier, in order.
        down: Arc<Mutex<Vec<bool>>>,
    }

    impl Outbox for Results {
        fn deliver(&self, classified: Classified) {
            let _ = self.verdicts.send(classified);
        }

        fn revise(&self, _: &Sentence) -> bool {
            false
        }

        fn classifier_down(&self, down: bool) {
            self.down.lock().unwrap().push(down);
        }
    }

    /// Asks the test for every reply, so the test decides when a call ends.
    struct Fake(mpsc::UnboundedSender<Call>);

    struct Call {
        sentence: String,
        context: String,
        previous: Option<String>,
        reply: tokio::sync::oneshot::Sender<Reply>,
    }

    #[async_trait]
    impl Classifier for Fake {
        async fn classify(&self, sentence: &str, context: &str, previous: Option<&str>) -> Reply {
            let (reply, answer) = tokio::sync::oneshot::channel();
            let call = Call {
                sentence: sentence.into(),
                context: context.into(),
                previous: previous.map(str::to_owned),
                reply,
            };
            self.0.send(call).unwrap();
            answer
                .await
                .unwrap_or(Err(ClassifyError::Failed("dropped".into())))
        }
    }

    struct Rig {
        queue: ClassificationQueue,
        results: mpsc::UnboundedReceiver<Classified>,
        calls: mpsc::UnboundedReceiver<Call>,
        down: Arc<Mutex<Vec<bool>>>,
    }

    /// Warms up as long as it is told to, then as it is told to.
    struct Cold {
        warm_up: Duration,
        outcome: Result<(), ClassifyError>,
        inner: Fake,
    }

    #[async_trait]
    impl Classifier for Cold {
        async fn warm_up(&self) -> Result<(), ClassifyError> {
            tokio::time::sleep(self.warm_up).await;
            self.outcome.clone()
        }

        async fn classify(&self, sentence: &str, context: &str, previous: Option<&str>) -> Reply {
            self.inner.classify(sentence, context, previous).await
        }
    }

    fn cold_rig(warm_up: Duration, outcome: Result<(), ClassifyError>) -> Rig {
        let (calls_tx, calls) = mpsc::unbounded_channel();
        rig_of(Cold { warm_up, outcome, inner: Fake(calls_tx) }, calls)
    }

    fn rig_of(classifier: impl Classifier + 'static, calls: mpsc::UnboundedReceiver<Call>) -> Rig {
        let (verdicts, results) = mpsc::unbounded_channel();
        let down = Arc::default();
        let outbox = Results { verdicts, down: Arc::clone(&down) };
        let queue = ClassificationQueue::start(Arc::new(classifier), Duration::from_secs(5), Arc::new(outbox));
        Rig { queue, results, calls, down }
    }

    /// The first call for `sentence`, and how long after `since` it was made.
    async fn called_after(rig: &mut Rig, sentence: &str, since: Instant) -> (Call, Duration) {
        let call = rig.call(sentence).await;
        (call, since.elapsed())
    }

    #[tokio::test(start_paused = true)]
    async fn sentences_wait_for_the_warm_up_and_get_their_whole_timeout_after_it() {
        let mut rig = cold_rig(Duration::from_secs(30), Ok(()));
        let started = Instant::now();
        rig.ready(1, "one");
        let (_call, waited) = called_after(&mut rig, "one", started).await;
        assert_eq!(waited, Duration::from_secs(30));
        assert_eq!(rig.result().await.2, Verdict::Failed(ClassifyError::Timeout));
        assert_eq!(started.elapsed(), Duration::from_secs(35));
    }

    #[test]
    fn a_call_is_named_by_what_ran_beside_it() {
        let beside = |askers: &[Asker]| askers.iter().map(|asker| (*asker, String::new())).collect::<Vec<_>>();
        assert_eq!(sampled_as(&YES, &[]), "classifier: calls alone");
        assert_eq!(sampled_as(&YES, &beside(&[Asker::Answer])), "classifier: calls beside an answer");
        assert_eq!(sampled_as(&YES, &beside(&[Asker::Answer; 2])), "classifier: calls beside 2 answers");
        assert_eq!(sampled_as(&NO, &beside(&[Asker::Answer, Asker::Background])), "classifier: calls beside a background request");
        assert_eq!(sampled_as(&Err(ClassifyError::Timeout), &beside(&[Asker::Answer])), "classifier: failed calls");
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_warm_up_holds_nothing_back() {
        let offline = ClassifyError::Failed("offline".into());
        let mut rig = cold_rig(Duration::ZERO, Err(offline));
        let started = Instant::now();
        rig.ready(1, "one");
        let (_call, waited) = called_after(&mut rig, "one", started).await;
        assert_eq!(waited, Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn a_warm_up_that_hangs_is_given_up_on() {
        let mut rig = cold_rig(Duration::from_secs(3_600), Ok(()));
        let started = Instant::now();
        rig.ready(1, "one");
        let (_call, waited) = called_after(&mut rig, "one", started).await;
        assert_eq!(waited, WARM_UP_LIMIT);
    }

    fn rig() -> Rig {
        let (calls_tx, calls) = mpsc::unbounded_channel();
        rig_of(Fake(calls_tx), calls)
    }

    impl Rig {
        fn ready(&self, id: u64, text: &str) {
            self.queue.push(
                SentenceEvent::Ready(sentence(id, text)),
                format!("before {id}"),
                false,
            );
        }

        fn grown(&self, id: u64, text: &str) {
            self.queue.push(
                SentenceEvent::Grown(sentence(id, text)),
                "later talk".into(),
                false,
            );
        }

        fn revised(&self, id: u64, text: &str, late: bool) {
            self.queue.push(SentenceEvent::Revised(sentence(id, text)), "later talk".into(), late);
        }

        async fn call(&mut self, expected: &str) -> Call {
            let call = self.calls.recv().await.unwrap();
            assert_eq!(call.sentence, expected);
            call
        }

        async fn answer(&mut self, expected: &str, reply: Reply) {
            self.call(expected).await.reply.send(reply).unwrap();
        }

        async fn result(&mut self) -> (u64, String, Verdict) {
            let result = self.results.recv().await.unwrap();
            (result.sentence.id, result.sentence.text, result.verdict)
        }

        /// What was told about the classifier so far.
        fn reports(&self) -> Vec<bool> {
            self.down.lock().unwrap().clone()
        }

        /// Nothing left to judge or to report.
        async fn assert_idle(&mut self) {
            tokio::time::sleep(Duration::from_secs(1)).await;
            assert!(self.calls.try_recv().is_err());
            assert!(self.results.try_recv().is_err());
        }
    }

    fn sentence(id: u64, text: &str) -> Sentence {
        Sentence {
            id,
            party: Party::Them,
            turn_id: 1,
            text: text.into(),
            span: 0..text.len(),
            turn_start_ms: 0,
            ready_at_ms: 0,
            spoken_ms: None,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn sentences_are_judged_one_at_a_time_in_order() {
        let mut rig = rig();
        rig.ready(1, "one");
        rig.ready(2, "two");
        let first = rig.call("one").await;
        assert_eq!(first.context, "before 1");
        // Queuing goes on while a call runs, and the next call waits for it.
        rig.ready(3, "three");
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(rig.calls.try_recv().is_err());

        first.reply.send(YES).unwrap();
        rig.answer("two", NO).await;
        rig.answer("three", YES).await;
        assert_eq!(rig.result().await, (1, "one".into(), ANSWER));
        assert_eq!(rig.result().await, (2, "two".into(), Verdict::Skip));
        assert_eq!(rig.result().await, (3, "three".into(), ANSWER));
        rig.assert_idle().await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_users_own_sentences_are_not_judged() {
        let mut rig = rig();
        let own = Sentence {
            party: Party::You,
            ..sentence(1, "mine")
        };
        rig.queue.push(SentenceEvent::Ready(own), String::new(), false);
        rig.assert_idle().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_sentence_is_queued_only_once() {
        let mut rig = rig();
        rig.ready(1, "one");
        rig.ready(1, "one");
        rig.answer("one", YES).await;
        rig.result().await;
        rig.ready(1, "one");
        rig.grown(1, "one and more");
        rig.grown(9, "never queued");
        rig.assert_idle().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_waiting_sentence_that_grew_keeps_its_place_and_context() {
        let mut rig = rig();
        rig.ready(1, "one");
        rig.ready(2, "two");
        rig.ready(3, "three");
        rig.grown(2, "two, longer");
        rig.answer("one", NO).await;
        let second = rig.call("two, longer").await;
        assert_eq!(second.context, "before 2");
    }

    #[tokio::test(start_paused = true)]
    async fn a_skipped_or_failed_sentence_that_grew_is_judged_again() {
        for reply in [NO, Err(ClassifyError::Failed("offline".into()))] {
            let mut rig = rig();
            rig.ready(1, "one");
            rig.answer("one", reply).await;
            rig.result().await;
            rig.ready(2, "two");
            rig.grown(1, "one, longer");
            rig.answer("two", NO).await;
            let again = rig.call("one, longer").await;
            assert_eq!(again.context, "before 1");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn small_changes_that_add_up_are_judged_again() {
        let mut rig = rig();
        rig.ready(1, "16.");
        rig.answer("16.", NO).await;
        rig.result().await;
        rig.revised(1, "16", false);
        rig.revised(1, "16 Why", false);
        rig.assert_idle().await;
        rig.revised(1, "16 Why Rust?", false);
        rig.revised(1, "16. Why Rust?", false);
        let call = rig.call("16. Why Rust?").await;
        // The same while it is judged.
        rig.revised(1, "16. Why Rust and Go?", false);
        call.reply.send(NO).unwrap();
        rig.answer("16. Why Rust and Go?", YES).await;
        assert_eq!(rig.result().await.2, ANSWER);
        rig.assert_idle().await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_answered_sentence_is_judged_again_only_when_its_answer_came_too_early() {
        let mut rig = rig();
        rig.ready(1, "16.");
        rig.answer("16.", YES).await;
        rig.result().await;
        rig.revised(1, "16 Why did you leave?", false);
        rig.assert_idle().await;
        rig.revised(1, "16. Why did you leave?", true);
        rig.revised(1, "16. Why did you leave it?", true);
        rig.answer("16. Why did you leave it?", YES).await;
        assert_eq!(rig.result().await.2, ANSWER);
        rig.assert_idle().await;
    }

    #[tokio::test(start_paused = true)]
    async fn growth_during_a_call_updates_a_yes_and_repeats_anything_else() {
        let mut rig = rig();
        rig.ready(1, "one");
        let call = rig.call("one").await;
        rig.grown(1, "one, longer");
        call.reply.send(YES).unwrap();
        assert_eq!(
            rig.result().await,
            (1, "one, longer".into(), ANSWER)
        );
        rig.assert_idle().await;

        rig.ready(2, "two");
        let call = rig.call("two").await;
        rig.grown(2, "two, longer");
        call.reply.send(NO).unwrap();
        rig.answer("two, longer", YES).await;
        // The outdated "no" was never reported.
        assert_eq!(
            rig.result().await,
            (2, "two, longer".into(), ANSWER)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_invalid_reply_is_tried_once_more() {
        let mut rig = rig();
        rig.ready(1, "one");
        rig.answer("one", Err(ClassifyError::InvalidReply)).await;
        rig.answer("one", YES).await;
        assert_eq!(rig.result().await.2, ANSWER);

        rig.ready(2, "two");
        rig.answer("two", Err(ClassifyError::InvalidReply)).await;
        rig.answer("two", Err(ClassifyError::InvalidReply)).await;
        assert_eq!(
            rig.result().await.2,
            Verdict::Failed(ClassifyError::InvalidReply)
        );
        rig.assert_idle().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_failure_or_timeout_is_reported_and_the_queue_goes_on() {
        let mut rig = rig();
        rig.ready(1, "one");
        rig.ready(2, "two");
        rig.ready(3, "three");
        let offline = ClassifyError::Failed("offline".into());
        rig.answer("one", Err(offline.clone())).await;
        assert_eq!(rig.result().await.2, Verdict::Failed(offline));

        let _hanging = rig.call("two").await;
        assert_eq!(
            rig.result().await.2,
            Verdict::Failed(ClassifyError::Timeout)
        );
        rig.answer("three", YES).await;
        assert_eq!(rig.result().await.0, 3);
    }

    #[tokio::test(start_paused = true)]
    async fn an_outage_is_told_once_after_two_failures_in_a_row() {
        let mut rig = rig();
        let replies = [(Err(ClassifyError::Timeout), vec![]), (YES, vec![]), (Err(ClassifyError::Timeout), vec![]),
            (Err(ClassifyError::Timeout), vec![true]), (Err(ClassifyError::Timeout), vec![true]), (NO, vec![true, false])];
        for (id, (reply, told)) in (1..).zip(replies) {
            rig.ready(id, "x");
            rig.answer("x", reply).await;
            rig.result().await;
            assert_eq!(rig.reports(), told, "after call {id}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_classifier_that_is_down_is_tried_until_it_gives_a_verdict() {
        let mut rig = rig();
        for id in 1..=2 {
            rig.ready(id, "x");
            rig.answer("x", Err(ClassifyError::Timeout)).await;
            rig.result().await;
        }
        let since = Instant::now();
        let (call, waited) = called_after(&mut rig, "Hello.", since).await;
        assert_eq!(waited, RETRY_AFTER);
        // The user's own words don't disturb the try, and a bad reply is no recovery.
        let own = Sentence { party: Party::You, ..sentence(3, "mine") };
        rig.queue.push(SentenceEvent::Ready(own), String::new(), false);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!call.reply.is_closed());
        call.reply.send(Err(ClassifyError::InvalidReply)).unwrap();
        rig.answer("Hello.", NO).await;
        rig.assert_idle().await;
        assert_eq!(rig.reports(), [true, false]);
        // It is not tried any more, and the tries gave no verdicts.
        tokio::time::sleep(RETRY_AFTER * 3).await;
        rig.assert_idle().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_sentence_does_not_wait_for_the_try_of_a_classifier_that_is_down() {
        let mut rig = cold_rig(Duration::from_secs(30), Err(ClassifyError::Timeout));
        // The warm-up fails after 30 s, the first try starts 10 s later.
        tokio::time::sleep(Duration::from_secs(45)).await;
        assert_eq!(rig.reports(), [true]);
        let since = Instant::now();
        rig.ready(1, "one");
        let (call, waited) = called_after(&mut rig, "one", since).await;
        assert_eq!(waited, Duration::ZERO);
        call.reply.send(YES).unwrap();
        rig.result().await;
        assert_eq!(rig.reports(), [true, false]);
    }

    #[tokio::test(start_paused = true)]
    async fn dropping_the_queue_cancels_the_call_and_discards_the_rest() {
        let mut rig = rig();
        rig.ready(1, "one");
        rig.ready(2, "two");
        let mut call = rig.call("one").await;
        drop(rig.queue);
        call.reply.closed().await;
        assert!(rig.results.recv().await.is_none());
        assert!(rig.calls.recv().await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn a_sentence_is_judged_beside_the_other_sides_previous_one() {
        let mut rig = rig();
        rig.ready(1, "How would you.");
        let own = Sentence { party: Party::You, ..sentence(2, "Yes?") };
        rig.queue.push(SentenceEvent::Ready(own), String::new(), false);
        rig.ready(3, "Test a service?");
        let first = rig.call("How would you.").await;
        assert_eq!(first.previous, None);
        rig.grown(1, "How would you, well.");
        first.reply.send(YES).unwrap();
        let second = rig.call("Test a service?").await;
        assert_eq!(second.previous.as_deref(), Some("How would you, well."));
    }

    #[tokio::test(start_paused = true)]
    async fn the_rest_of_a_sentence_comes_with_all_its_pieces() {
        let rest = |category| Ok(Judgement { category, continues: true });
        let mut rig = rig();
        for (id, text) in [(1, "One."), (2, "Two."), (3, "Three."), (4, "Four?")] {
            rig.ready(id, text);
        }
        // Nothing is before the first one, whatever the classifier says.
        rig.answer("One.", rest(Category::Statement)).await;
        rig.answer("Two.", NO).await;
        rig.answer("Three.", rest(Category::Statement)).await;
        rig.answer("Four?", rest(Category::SystemDesign)).await;
        let mut pieces = Vec::new();
        for _ in 0..4 {
            let classified = rig.results.recv().await.unwrap();
            pieces.push(classified.pieces.iter().map(|piece| piece.id).collect::<Vec<_>>());
        }
        assert_eq!(pieces, [vec![], vec![], vec![2], vec![2, 3]]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_statement_with_a_question_mark_is_answered() {
        let statement = Ok(Judgement { category: Category::Statement, continues: false });
        let mut rig = rig();
        rig.ready(1, "We use Go.");
        rig.ready(2, "Into the browser?");
        rig.answer("We use Go.", statement.clone()).await;
        rig.answer("Into the browser?", statement).await;
        assert_eq!(rig.result().await.2, Verdict::Skip);
        assert_eq!(rig.result().await.2, Verdict::Answer(None));
    }

    #[test]
    fn only_judged_sentences_are_forgotten() {
        let mut state = State::default();
        for id in 1..=KEPT as u64 + 2 {
            state.push(SentenceEvent::Ready(sentence(id, "x")), String::new(), false);
        }
        assert_eq!(state.entries.len(), KEPT + 2);
        for _ in 0..3 {
            let job = state.start().unwrap();
            state.finish(&job, NO);
        }
        assert_eq!(state.entries.len(), KEPT);
        assert_eq!(state.entries.keys().next(), Some(&3));
    }
}
