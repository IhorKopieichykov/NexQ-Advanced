//! The other side's sentences waiting for the classifier, judged one at a time
//! in the order they came. A sentence that grew ([`SentenceEvent::Grown`]):
//! - still waiting: is judged with its new text, in its old place;
//! - being judged: a "yes" carries the new text, anything else judges it again;
//! - skipped or failed: is judged again, at the end of the queue;
//! - already a "yes": nothing happens.
//!
//! Nothing is judged before the classifier is warm, so the first sentences don't
//! spend their timeout on a model still loading.
//!
//! Dropping the queue ends the session: the running call is cancelled, what
//! waits is discarded.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::pipeline::side::Party;

use super::sentences::{same_words, Sentence, SentenceEvent};

/// How many sentences are remembered; only judged ones are forgotten.
const KEPT: usize = 256;

/// How long the sentences wait for the classifier to warm up.
const WARM_UP_LIMIT: Duration = Duration::from_secs(60);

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

/// A question in the answer queue, waiting or being answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub id: String,
    pub text: String,
}

/// A "yes".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judgement {
    /// What to answer: the sentence, or the whole question it is a part of.
    pub question: String,
    /// Ids of the queued questions it takes the place of.
    pub replaces: Vec<String>,
}

#[async_trait]
pub trait Classifier: Send + Sync {
    /// Get ready for the first sentence, e.g. load the model.
    async fn warm_up(&self) -> Result<(), ClassifyError> {
        Ok(())
    }

    /// Whether `sentence` needs an answer, given the talk before it and the
    /// questions already queued (oldest first). `None` is a "no".
    async fn classify(
        &self,
        sentence: &str,
        context: &str,
        queued: &[Question],
    ) -> Result<Option<Judgement>, ClassifyError>;
}

/// The queue's other end: the answer queue.
pub trait Outbox: Send + Sync {
    /// Asked right before each call, oldest first.
    fn questions(&self) -> Vec<Question>;
    /// Called before the next sentence is judged, so that one sees the change.
    fn deliver(&self, classified: Classified);
    /// A sentence of the other side changed, judged or not. Called before a
    /// verdict can carry the new text.
    fn revise(&self, sentence: &Sentence);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Answer(Judgement),
    Skip,
    /// Not a "no": nobody knows whether the sentence needs an answer.
    Failed(ClassifyError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classified {
    pub sentence: Sentence,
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
}

#[derive(Default)]
struct State {
    /// By sentence id, which grows with every new sentence.
    entries: BTreeMap<u64, Entry>,
    waiting: VecDeque<u64>,
}

impl State {
    fn push(&mut self, event: SentenceEvent, context: String) {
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
                    },
                );
                self.waiting.push_back(id);
                self.forget_old();
            }
            SentenceEvent::Grown(sentence) => {
                let id = sentence.id;
                let Some(entry) = self.entries.get_mut(&id) else {
                    return;
                };
                entry.sentence = sentence;
                match entry.status {
                    Status::Running { .. } => entry.status = Status::Running { grown: true },
                    Status::Unanswered => {
                        entry.status = Status::Waiting;
                        self.waiting.push_back(id);
                    }
                    Status::Waiting | Status::Answered => {}
                }
            }
            // Too little to judge it again; a call still to come reads the new text.
            SentenceEvent::Revised(sentence) => {
                if let Some(entry) = self.entries.get_mut(&sentence.id) {
                    entry.sentence = sentence;
                }
            }
        }
    }

    /// The next sentence to judge and its context.
    fn start(&mut self) -> Option<(u64, String, String)> {
        let id = self.waiting.pop_front()?;
        let entry = self.entries.get_mut(&id)?;
        entry.status = Status::Running { grown: false };
        Some((id, entry.sentence.text.clone(), entry.context.clone()))
    }

    /// What to report; nothing when the sentence has to be judged again.
    /// `judged` is the text the call was made with.
    fn finish(
        &mut self,
        id: u64,
        judged: &str,
        result: Result<Option<Judgement>, ClassifyError>,
    ) -> Option<Classified> {
        let entry = self.entries.get_mut(&id)?;
        let grown = entry.status == Status::Running { grown: true };
        let verdict = match result {
            Ok(Some(mut judgement)) => {
                // Grown meanwhile and not rewritten: answer all of it.
                if same_words(&judgement.question, judged) {
                    judgement.question = entry.sentence.text.clone();
                }
                Verdict::Answer(judgement)
            }
            Ok(None) => Verdict::Skip,
            Err(error) => Verdict::Failed(error),
        };
        if matches!(verdict, Verdict::Answer(_)) {
            entry.status = Status::Answered;
        } else if grown {
            entry.status = Status::Waiting;
            self.waiting.push_back(id);
            return None;
        } else {
            entry.status = Status::Unanswered;
        }
        let classified = Classified {
            sentence: entry.sentence.clone(),
            context: entry.context.clone(),
            verdict,
        };
        self.forget_old();
        Some(classified)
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
    /// sentence; a grown one keeps the context it was queued with.
    pub fn push(&self, event: SentenceEvent, context: String) {
        self.shared.state().push(event, context);
        self.shared.changed.notify_one();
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
    warm_up(classifier.as_ref()).await;
    loop {
        let next = shared.state().start();
        let Some((id, text, context)) = next else {
            shared.changed.notified().await;
            continue;
        };
        let queued = outbox.questions();
        let started = Instant::now();
        let attempt = || async {
            tokio::time::timeout(timeout, classifier.classify(&text, &context, &queued))
                .await
                .unwrap_or(Err(ClassifyError::Timeout))
        };
        let mut result = attempt().await;
        if result == Err(ClassifyError::InvalidReply) {
            result = attempt().await;
        }
        let took = started.elapsed().as_millis();
        match &result {
            Ok(_) => log::info!("Sentence {id}: the classifier took {took} ms"),
            Err(error) => {
                log::warn!(
                    "Classification of sentence {id} failed after {took} ms: {}",
                    error.kind()
                );
                log::debug!("Sentence {id} error: {error:?}");
            }
        }
        let classified = shared.state().finish(id, &text, result);
        if let Some(classified) = classified {
            log_verdict(&classified);
            outbox.deliver(classified);
        }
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
    log::info!("Sentence {} verdict: {verdict}, {after} ms after it was ready", sentence.id);
    if let Verdict::Answer(judgement) = &classified.verdict {
        log::debug!("Sentence {} question: {}", sentence.id, judgement.question);
    }
}

/// A classifier that fails or takes too long gets the sentences anyway, each to
/// its own verdict.
async fn warm_up(classifier: &dyn Classifier) {
    let started = Instant::now();
    let result = tokio::time::timeout(WARM_UP_LIMIT, classifier.warm_up())
        .await
        .unwrap_or(Err(ClassifyError::Timeout));
    let took = started.elapsed().as_millis();
    match result {
        Ok(()) => log::info!("Classifier warm-up took {took} ms"),
        Err(error) => {
            log::warn!(
                "Classifier warm-up failed after {took} ms: {}",
                error.kind()
            );
            log::debug!("Classifier warm-up error: {error:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    type Reply = Result<Option<Judgement>, ClassifyError>;

    fn yes(question: &str) -> Reply {
        Ok(Some(judgement(question)))
    }

    fn judgement(question: &str) -> Judgement {
        Judgement {
            question: question.into(),
            replaces: Vec::new(),
        }
    }

    fn answer(question: &str) -> Verdict {
        Verdict::Answer(judgement(question))
    }

    struct Results(mpsc::UnboundedSender<Classified>);

    impl Outbox for Results {
        fn questions(&self) -> Vec<Question> {
            vec![Question {
                id: "q1".into(),
                text: "queued".into(),
            }]
        }

        fn deliver(&self, classified: Classified) {
            let _ = self.0.send(classified);
        }

        fn revise(&self, _: &Sentence) {}
    }

    /// Asks the test for every reply, so the test decides when a call ends.
    struct Fake(mpsc::UnboundedSender<Call>);

    struct Call {
        sentence: String,
        context: String,
        queued: Vec<Question>,
        reply: tokio::sync::oneshot::Sender<Reply>,
    }

    #[async_trait]
    impl Classifier for Fake {
        async fn classify(&self, sentence: &str, context: &str, queued: &[Question]) -> Reply {
            let (reply, answer) = tokio::sync::oneshot::channel();
            let call = Call {
                sentence: sentence.into(),
                context: context.into(),
                queued: queued.to_vec(),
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

        async fn classify(&self, sentence: &str, context: &str, queued: &[Question]) -> Reply {
            self.inner.classify(sentence, context, queued).await
        }
    }

    fn cold_rig(warm_up: Duration, outcome: Result<(), ClassifyError>) -> Rig {
        let (calls_tx, calls) = mpsc::unbounded_channel();
        let (results_tx, results) = mpsc::unbounded_channel();
        let classifier = Cold {
            warm_up,
            outcome,
            inner: Fake(calls_tx),
        };
        let queue = ClassificationQueue::start(
            Arc::new(classifier),
            Duration::from_secs(5),
            Arc::new(Results(results_tx)),
        );
        Rig {
            queue,
            results,
            calls,
        }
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
        let (results_tx, results) = mpsc::unbounded_channel();
        let queue = ClassificationQueue::start(
            Arc::new(Fake(calls_tx)),
            Duration::from_secs(5),
            Arc::new(Results(results_tx)),
        );
        Rig {
            queue,
            results,
            calls,
        }
    }

    impl Rig {
        fn ready(&self, id: u64, text: &str) {
            self.queue.push(
                SentenceEvent::Ready(sentence(id, text)),
                format!("before {id}"),
            );
        }

        fn grown(&self, id: u64, text: &str) {
            self.queue.push(
                SentenceEvent::Grown(sentence(id, text)),
                "later talk".into(),
            );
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
        }
    }

    #[tokio::test(start_paused = true)]
    async fn sentences_are_judged_one_at_a_time_in_order() {
        let mut rig = rig();
        rig.ready(1, "one");
        rig.ready(2, "two");
        let first = rig.call("one").await;
        assert_eq!(first.context, "before 1");
        assert_eq!(first.queued[0].id, "q1");
        // Queuing goes on while a call runs, and the next call waits for it.
        rig.ready(3, "three");
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(rig.calls.try_recv().is_err());

        first.reply.send(yes("one")).unwrap();
        rig.answer("two", Ok(None)).await;
        rig.answer("three", yes("three")).await;
        assert_eq!(rig.result().await, (1, "one".into(), answer("one")));
        assert_eq!(rig.result().await, (2, "two".into(), Verdict::Skip));
        assert_eq!(rig.result().await, (3, "three".into(), answer("three")));
        rig.assert_idle().await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_users_own_sentences_are_not_judged() {
        let mut rig = rig();
        let own = Sentence {
            party: Party::You,
            ..sentence(1, "mine")
        };
        rig.queue.push(SentenceEvent::Ready(own), String::new());
        rig.assert_idle().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_sentence_is_queued_only_once() {
        let mut rig = rig();
        rig.ready(1, "one");
        rig.ready(1, "one");
        rig.answer("one", yes("one")).await;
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
        rig.answer("one", Ok(None)).await;
        let second = rig.call("two, longer").await;
        assert_eq!(second.context, "before 2");
    }

    #[tokio::test(start_paused = true)]
    async fn a_skipped_or_failed_sentence_that_grew_is_judged_again() {
        for reply in [Ok(None), Err(ClassifyError::Failed("offline".into()))] {
            let mut rig = rig();
            rig.ready(1, "one");
            rig.answer("one", reply).await;
            rig.result().await;
            rig.ready(2, "two");
            rig.grown(1, "one, longer");
            rig.answer("two", Ok(None)).await;
            let again = rig.call("one, longer").await;
            assert_eq!(again.context, "before 1");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn growth_during_a_call_updates_a_yes_and_repeats_anything_else() {
        let mut rig = rig();
        rig.ready(1, "one");
        let call = rig.call("one").await;
        rig.grown(1, "one, longer");
        call.reply.send(yes("one")).unwrap();
        assert_eq!(
            rig.result().await,
            (1, "one, longer".into(), answer("one, longer"))
        );
        rig.assert_idle().await;

        rig.ready(2, "two");
        let call = rig.call("two").await;
        rig.grown(2, "two, longer");
        call.reply.send(Ok(None)).unwrap();
        rig.answer("two, longer", yes("two, longer")).await;
        // The outdated "no" was never reported.
        assert_eq!(
            rig.result().await,
            (2, "two, longer".into(), answer("two, longer"))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_invalid_reply_is_tried_once_more() {
        let mut rig = rig();
        rig.ready(1, "one");
        rig.answer("one", Err(ClassifyError::InvalidReply)).await;
        rig.answer("one", yes("one")).await;
        assert_eq!(rig.result().await.2, answer("one"));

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
        rig.answer("three", yes("three")).await;
        assert_eq!(rig.result().await.0, 3);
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

    #[test]
    fn only_judged_sentences_are_forgotten() {
        let mut state = State::default();
        for id in 1..=KEPT as u64 + 2 {
            state.push(SentenceEvent::Ready(sentence(id, "x")), String::new());
        }
        assert_eq!(state.entries.len(), KEPT + 2);
        for _ in 0..3 {
            let (id, ..) = state.start().unwrap();
            state.finish(id, "x", Ok(None));
        }
        assert_eq!(state.entries.len(), KEPT);
        assert_eq!(state.entries.keys().next(), Some(&3));
    }
}
