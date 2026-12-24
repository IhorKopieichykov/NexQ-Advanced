//! A side's transcript: provider results become transcript lines, which go to
//! the windows and, for the remote side, to the parts of the app that read what
//! was said.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::diarize::live::{LineLabeler, LiveDiarizer};
use crate::intelligence::IntelligenceEngine;
use crate::state::AppState;
use crate::stt::provider::{ProviderTurn, SttEvent, TranscriptResult};
use crate::stt::segment_accumulator::{AccumulatorOutput, SegmentAccumulator};

use super::swap::{SwapSignal, Tagged};
use super::turns::TurnTracker;
use super::Party;

/// One transcript line, whichever way it was put together.
struct Line {
    id: String,
    text: String,
    speaker_tag: Option<String>,
    timestamp_ms: u64,
    is_final: bool,
    confidence: f32,
}

impl Line {
    /// A line of the accumulator.
    fn merged(id: String, output: AccumulatorOutput) -> Self {
        Self {
            id,
            text: output.text,
            speaker_tag: output.speaker_tag,
            timestamp_ms: output.timestamp_ms,
            is_final: output.is_final,
            confidence: output.confidence,
        }
    }

    /// A line straight from a provider that segments on its own.
    fn direct(id: String, result: TranscriptResult) -> Self {
        Self {
            id,
            text: result.text,
            speaker_tag: result.speaker_tag,
            timestamp_ms: result.timestamp_ms,
            is_final: result.is_final,
            confidence: result.confidence,
        }
    }

    /// An unconfirmed hypothesis taken back.
    fn is_interim_clear(&self) -> bool {
        !self.is_final && self.text.is_empty()
    }

    /// The `segment` of a `transcript_update` / `transcript_final` payload. A
    /// diarized line also carries `speaker_tag` ("S1") and, for in-person mode,
    /// the matching `speaker_id` ("speaker_0").
    fn segment_json(&self, speaker: &str) -> serde_json::Value {
        let mut seg = serde_json::json!({
            "id": self.id,
            "text": self.text,
            "speaker": speaker,
            "timestamp_ms": self.timestamp_ms,
            "is_final": self.is_final,
            "confidence": self.confidence
        });
        if let Some(ref tag) = self.speaker_tag {
            seg["speaker_tag"] = serde_json::json!(tag);
            if let Some(speaker_id) = crate::stt::provider::diarized_speaker_id(tag) {
                seg["speaker_id"] = serde_json::json!(speaker_id);
            }
        }
        seg
    }
}

/// Counts a side's STT results for the log (no text): the first one, and a
/// summary when the meeting's stream ends. "Audio flowing, no transcript"
/// shows up as a missing "first transcript" line.
struct TranscriptTally {
    party: &'static str,
    provider: String,
    results: u64,
    finals: u64,
}

impl TranscriptTally {
    fn new(party: &'static str, provider: &str) -> Self {
        Self { party, provider: provider.to_string(), results: 0, finals: 0 }
    }

    fn record(&mut self, result: &TranscriptResult) {
        if result.is_interim_clear() {
            return;
        }
        self.results += 1;
        if result.is_final {
            self.finals += 1;
        }
        if self.results == 1 {
            log::info!("First '{}' transcript result from {}", self.party, self.provider);
        }
    }
}

impl Drop for TranscriptTally {
    fn drop(&mut self) {
        if self.results == 0 {
            log::warn!("'{}' STT ({}) ended without producing any transcript", self.party, self.provider);
        } else {
            log::info!(
                "'{}' STT ({}) ended: {} results, {} final",
                self.party, self.provider, self.results, self.finals
            );
        }
    }
}

/// Where a side's lines go.
struct LineSink {
    app: AppHandle,
    party: Party,
    /// Question detection and the live features read the remote side only.
    engine: Option<Arc<Mutex<IntelligenceEngine>>>,
}

impl LineSink {
    fn note_language(&self, result: &TranscriptResult) {
        // On Auto-detect the engine says what it heard; question detection reads with that language.
        if let (Some(language), Some(engine), false) =
            (result.language.as_deref(), self.engine.as_ref(), result.is_interim_clear())
        {
            if let Ok(mut engine) = engine.lock() {
                engine.note_reported_language(self.party.label(), language);
            }
        }
    }

    fn publish(&self, line: Line) {
        let event_name = if line.is_final { "transcript_final" } else { "transcript_update" };
        let payload = serde_json::json!({ "segment": line.segment_json(self.party.speaker()) });
        let _ = self.app.emit(event_name, &payload);

        if self.party != Party::Them || line.is_interim_clear() {
            return;
        }
        if let Some(Ok(mut engine)) = self.engine.as_ref().map(|engine| engine.lock()) {
            // A new line from Them replaces the old detected question.
            engine.note_them_line(&line.id, &line.text, line.is_final);
            if line.is_final {
                engine.push_transcript(line.text.clone(), "Them".to_string(), line.timestamp_ms, true);
            }
        }
        if line.is_final {
            if let Some(runtime) = crate::live_runtime::global() {
                runtime.feed_current("Them", &line.text, line.timestamp_ms);
            }
        }
    }
}

/// How a side's lines are made.
pub struct LinesOptions {
    pub provider_id: String,
    /// Tells this capture's line ids from those of an earlier one.
    pub session: String,
    /// Merge results into paragraphs; off for a provider that segments on its own.
    pub merge: bool,
    /// Names the speaker of each final line (local speaker detection).
    pub labeler: Option<Arc<LineLabeler>>,
    /// Learns the provider's speaker tag of each final line.
    pub tag_learner: Option<Arc<LiveDiarizer>>,
}

/// Turn a side's results into lines until its result channel closes.
pub fn spawn(app: AppHandle, party: Party, mut rx: mpsc::Receiver<Tagged>, signal: Arc<SwapSignal>, options: LinesOptions) -> JoinHandle<()> {
    let state = app.state::<AppState>();
    let pause_threshold = state.pause_threshold_ms.clone();
    let engine = (party == Party::Them).then(|| state.intelligence.clone()).flatten();
    let sink = LineSink { app: app.clone(), party, engine };
    let mut tally = TranscriptTally::new(party.label(), &options.provider_id);
    // Namespaced by side so the two sides' ids never collide.
    let prefix = format!("{}_{}", party.id_prefix(), options.session);

    tokio::spawn(async move {
        let mut on_result = |result: &TranscriptResult| {
            if let (Some(diarizer), true, Some(tag)) = (options.tag_learner.as_ref(), result.is_final, result.speaker_tag.as_deref()) {
                let (start, end) = crate::diarize::live::line_window(result);
                diarizer.note_line(tag, start, end);
            }
            tally.record(result);
            sink.note_language(result);
        };
        let mut turns = TurnTracker::new(party);
        let mut on_turn = |report: ProviderTurn| {
            for turn in turns.apply(report) {
                log::debug!("{} turn {}: {:?}", party.label(), turn.turn_id, turn.kind);
            }
        };
        if options.merge {
            let mut accumulator = SegmentAccumulator::new(pause_threshold.load(Ordering::Relaxed));
            let publish = |output: AccumulatorOutput| {
                let id = format!("{prefix}_{}", output.id);
                sink.publish(Line::merged(id, output));
            };
            pump_accumulated(&mut rx, &signal, &mut accumulator, &pause_threshold, options.labeler.as_deref(), &mut on_result, &mut on_turn, publish).await;
            // The line still open when the meeting ends.
            if let Some(output) = accumulator.flush() {
                let id = format!("{prefix}_{}", output.id);
                sink.publish(Line::merged(id, output));
            }
        } else {
            let mut counter = 0u64;
            pump_direct(&mut rx, &signal, &mut on_result, &mut on_turn, |generation, result| {
                // A swapped provider's ids carry its generation, so they can't reuse the old one's.
                let prefix = generation_prefix(&prefix, generation);
                let id = match result.segment_id {
                    Some(ref custom_id) => format!("{prefix}_{custom_id}"),
                    None if result.is_final => {
                        counter += 1;
                        format!("{prefix}_{counter}")
                    }
                    None => format!("{prefix}_{}", counter + 1),
                };
                sink.publish(Line::direct(id, result));
            })
            .await;
        }
        // No provider is left to end the turn still open.
        on_turn(ProviderTurn::Cut);
    })
}

/// Apply every provider boundary up to `target_generation`. A MAI outgoing
/// generation first withdraws any remaining hypothesis, then finalizes only
/// the accumulator's confirmed text. Other providers keep close_line semantics.
fn advance_accumulated_boundary(
    accumulator: &mut SegmentAccumulator,
    signal: &SwapSignal,
    current: &mut u32,
    target_generation: u32,
    on_output: &mut impl FnMut(AccumulatorOutput),
) {
    while *current < target_generation {
        if signal.take_preserve_only(*current) {
            if let Some(output) = accumulator.discard_interim() {
                on_output(output);
            }
            if let Some(output) = accumulator.flush() {
                on_output(output);
            }
        } else if let Some(output) = accumulator.close_line() {
            on_output(output);
        }
        *current += 1;
    }
}

/// Run a side's transcript task until its result channel closes: feed every
/// result to the accumulator, and end the open line when the side's provider
/// is swapped, interim words included, so the new provider starts a line of its
/// own. A result of an older generation than the current one arrives too late
/// and is dropped. The caller flushes at the end.
///
/// The labeler never delays a partial. A final waits for the speaker worker
/// (up to a second). With a local engine a result that arrives behind it in the
/// meantime ends that wait: the final is named from what the worker has settled
/// so far, then goes on, and the result behind it follows at once, in order. A
/// cloud engine streams interims constantly, so its finals keep the full wait
/// (see `LineLabeler::ends_wait_early`).
// The inputs of one side and its three outputs; a parameter struct would only restate them.
#[allow(clippy::too_many_arguments)]
pub(super) async fn pump_accumulated(
    rx: &mut mpsc::Receiver<Tagged>,
    signal: &SwapSignal,
    accumulator: &mut SegmentAccumulator,
    pause_threshold: &AtomicU64,
    labeler: Option<&crate::diarize::live::LineLabeler>,
    mut on_result: impl FnMut(&TranscriptResult),
    mut on_turn: impl FnMut(ProviderTurn),
    mut on_output: impl FnMut(AccumulatorOutput),
) {
    let mut current = 0u32;
    // Results that arrived while a final waited for its label.
    let mut held: std::collections::VecDeque<Tagged> = std::collections::VecDeque::new();
    loop {
        let from_held = held.pop_front();
        tokio::select! {
            biased;
            received = async { match from_held { Some(t) => Some(t), None => rx.recv().await } } => {
                let Some(Tagged { generation, event }) = received else { break };
                if generation < current {
                    log::debug!("Dropping an event of an earlier STT provider (generation {generation} < {current})");
                    continue;
                }
                if generation > current {
                    // The new provider is already talking: apply every skipped
                    // boundary before accepting its first event.
                    on_turn(ProviderTurn::Cut);
                    advance_accumulated_boundary(
                        accumulator,
                        signal,
                        &mut current,
                        generation,
                        &mut on_output,
                    );
                }
                let mut result = match event {
                    SttEvent::Transcript(result) => result,
                    SttEvent::Turn(report) => {
                        on_turn(report);
                        continue;
                    }
                };
                if let Some(labeler) = labeler {
                    if result.is_final {
                        if labeler.ends_wait_early() {
                            let mut waiting = Box::pin(labeler.label(&mut result));
                            let behind = tokio::select! {
                                _ = &mut waiting => None,
                                next = rx.recv() => Some(next),
                            };
                            drop(waiting);
                            if let Some(next) = behind {
                                labeler.label_without_waiting(&mut result);
                                held.extend(next);
                            }
                        } else {
                            labeler.label(&mut result).await;
                        }
                    }
                }
                on_result(&result);
                // Live-update the threshold from settings changes.
                accumulator.set_pause_threshold(pause_threshold.load(Ordering::Relaxed));
                for output in accumulator.feed_result(result) {
                    on_output(output);
                }
            }
            _ = signal.flush.notified() => {
                let swapped_to = signal.generation();
                if current < swapped_to {
                    on_turn(ProviderTurn::Cut);
                    advance_accumulated_boundary(
                        accumulator,
                        signal,
                        &mut current,
                        swapped_to,
                        &mut on_output,
                    );
                }
            }
        }
    }
}

/// The transcript task of a side whose provider makes its own segments (no
/// accumulator). `on_line` gets each result with the generation of the provider
/// that made it. When the provider is swapped, the interim line it left open is
/// passed on once more as a final.
async fn pump_direct(
    rx: &mut mpsc::Receiver<Tagged>,
    signal: &SwapSignal,
    mut on_result: impl FnMut(&TranscriptResult),
    mut on_turn: impl FnMut(ProviderTurn),
    mut on_line: impl FnMut(u32, TranscriptResult),
) {
    let mut current = 0u32;
    let mut open: Option<(u32, TranscriptResult)> = None;
    loop {
        tokio::select! {
            biased;
            received = rx.recv() => {
                let Some(Tagged { generation, event }) = received else { break };
                if generation > current {
                    on_turn(ProviderTurn::Cut);
                    if let Some((generation, mut line)) = open.take() {
                        line.is_final = true;
                        on_line(generation, line);
                    }
                    current = generation;
                }
                let result = match event {
                    SttEvent::Transcript(result) => result,
                    SttEvent::Turn(report) => {
                        on_turn(report);
                        continue;
                    }
                };
                on_result(&result);
                if result.is_final {
                    if open.as_ref().is_some_and(|(_, line)| line.segment_id == result.segment_id) {
                        open = None;
                    }
                } else if generation == current {
                    open = Some((generation, result.clone()));
                }
                on_line(generation, result);
            }
            _ = signal.flush.notified() => {
                let swapped_to = signal.generation();
                if current < swapped_to {
                    on_turn(ProviderTurn::Cut);
                    if let Some((generation, mut line)) = open.take() {
                        line.is_final = true;
                        on_line(generation, line);
                    }
                    current = swapped_to;
                }
            }
        }
    }
}

/// The part of a result id that tells which provider made it: the session
/// prefix, then `s<generation>` once a side's provider has been swapped.
fn generation_prefix(prefix: &str, generation: u32) -> String {
    if generation == 0 {
        prefix.to_string()
    } else {
        format!("{prefix}s{generation}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn result(text: &str, is_final: bool, at: u64) -> TranscriptResult {
        TranscriptResult {
            text: text.into(),
            is_final,
            confidence: 0.9,
            timestamp_ms: at,
            speaker: None,
            language: None,
            segment_id: None,
            duration_ms: Some(500),
            speaker_tag: None,
        }
    }

    // ---- the speaker labeler stays off the result path

    /// Runs a labelled transcript task over a channel; the results it saw, with when.
    fn labelled_task(
        mut rx: mpsc::Receiver<Tagged>,
        labeler: crate::diarize::live::LineLabeler,
        seen: Arc<Mutex<Vec<(String, bool, Instant)>>>,
    ) -> JoinHandle<()> {
        tokio::spawn(async move {
            let pause = AtomicU64::new(60_000);
            let mut acc = SegmentAccumulator::new(60_000);
            let signal = SwapSignal::default();
            pump_accumulated(&mut rx, &signal, &mut acc, &pause, Some(&labeler), move |r| {
                seen.lock().unwrap().push((r.text.clone(), r.is_final, Instant::now()));
            }, |_| {}, |_| {})
            .await;
        })
    }

    #[tokio::test]
    async fn a_partial_is_never_held_up_by_the_speaker_labeler_with_a_local_engine() {
        // A worker that has settled nothing: its final waits the full second for it.
        let labeler = crate::diarize::live::lagging_labeler_for_test(0, true);
        let (tx, rx) = mpsc::channel(8);
        let seen: Arc<Mutex<Vec<(String, bool, Instant)>>> = Default::default();
        let task = labelled_task(rx, labeler, seen.clone());

        let sent = Instant::now();
        tx.send(tag(0, result("the first line", true, 1_000))).await.unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        tx.send(tag(0, result("the next one starts", false, 1_600))).await.unwrap();

        // Both must come through well inside the worker's second (the old inline wait held the partial for all of it).
        let deadline = Instant::now() + Duration::from_millis(800);
        while seen.lock().unwrap().len() < 2 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let during = seen.lock().unwrap().clone();
        assert_eq!(
            during.iter().map(|s| (s.0.as_str(), s.1)).collect::<Vec<_>>(),
            vec![("the first line", true), ("the next one starts", false)],
            "both came through, in order, before the labeler's second is up"
        );
        let waited = during[1].2 - sent;
        assert!(waited < Duration::from_millis(800), "the partial waited {waited:?} behind the final's label");
        drop(tx);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn a_cloud_engines_final_keeps_the_full_wait_however_many_interims_follow() {
        // Deepgram streams interims all the time: an interim behind the final must
        // not cut the wait short, or no line would ever be named by the worker.
        let labeler = crate::diarize::live::lagging_labeler_for_test(0, false);
        let (tx, rx) = mpsc::channel(8);
        let seen: Arc<Mutex<Vec<(String, bool, Instant)>>> = Default::default();
        let task = labelled_task(rx, labeler, seen.clone());

        let sent = Instant::now();
        tx.send(tag(0, result("the first line", true, 1_000))).await.unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        tx.send(tag(0, result("the next one starts", false, 1_600))).await.unwrap();

        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(seen.lock().unwrap().is_empty(), "the final is still waiting for the worker, and the interim is behind it");

        let deadline = Instant::now() + Duration::from_secs(3);
        while seen.lock().unwrap().len() < 2 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let got = seen.lock().unwrap().clone();
        assert_eq!(
            got.iter().map(|s| (s.0.as_str(), s.1)).collect::<Vec<_>>(),
            vec![("the first line", true), ("the next one starts", false)],
            "both come after the wait, in order"
        );
        assert!(got[0].2 - sent >= Duration::from_millis(900), "the final waited only {:?}", got[0].2 - sent);
        drop(tx);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn a_partial_goes_through_without_a_wait_even_when_the_worker_lags() {
        let labeler = crate::diarize::live::lagging_labeler_for_test(0, false);
        let mut partial = result("still talking", false, 50_000);
        let started = Instant::now();
        labeler.label(&mut partial).await;
        assert!(started.elapsed() < Duration::from_millis(50), "labelling a partial waited {:?}", started.elapsed());
        assert_eq!(partial.speaker_tag, None, "a partial is never named");
    }

    #[tokio::test]
    async fn a_final_with_nothing_behind_it_still_waits_for_the_worker() {
        let labeler = crate::diarize::live::lagging_labeler_for_test(0, true);
        let (tx, rx) = mpsc::channel(8);
        let seen: Arc<Mutex<Vec<(String, bool, Instant)>>> = Default::default();
        let task = labelled_task(rx, labeler, seen.clone());
        let sent = Instant::now();
        tx.send(tag(0, result("a lone line", true, 1_000))).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(seen.lock().unwrap().is_empty(), "the line is held while the worker could still name it");
        let deadline = Instant::now() + Duration::from_secs(3);
        while seen.lock().unwrap().is_empty() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let seen_at = seen.lock().unwrap().first().map(|s| s.2).expect("the line comes after the wait");
        assert!(seen_at - sent >= Duration::from_millis(900), "waited only {:?}", seen_at - sent);
        drop(tx);
        task.await.unwrap();
    }

    // ---- the open line of a swapped side

    /// Run a side's transcript task over a channel until it is closed; returns its outputs.
    async fn run_side(
        mut rx: mpsc::Receiver<Tagged>,
        signal: Arc<SwapSignal>,
        out: Arc<Mutex<Vec<(String, bool)>>>,
    ) {
        let pause = AtomicU64::new(60_000);
        let mut acc = SegmentAccumulator::new(60_000);
        let sink = out.clone();
        pump_accumulated(&mut rx, &signal, &mut acc, &pause, None, |_| {}, |_| {}, move |o| {
            sink.lock().unwrap().push((format!("{}:{}", o.id, o.text), o.is_final));
        })
        .await;
        if let Some(o) = acc.flush() {
            out.lock().unwrap().push((format!("{}:{}", o.id, o.text), o.is_final));
        }
    }

    /// Let the spawned transcript tasks work through what they were sent.
    async fn settle() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    fn tag(generation: u32, result: TranscriptResult) -> Tagged {
        Tagged { generation, event: result.into() }
    }

    #[tokio::test]
    async fn the_open_line_of_a_swapped_side_ends_before_the_new_providers_first_line() {
        let (tx, rx) = mpsc::channel(8);
        let signal: Arc<SwapSignal> = Arc::default();
        let out: Arc<Mutex<Vec<(String, bool)>>> = Default::default();
        let task = tokio::spawn(run_side(rx, signal.clone(), out.clone()));

        tx.send(tag(0, result("hello there", true, 1_000))).await.unwrap();
        tx.send(tag(0, result("how are you", true, 1_600))).await.unwrap();
        settle().await;
        signal.swapped();
        settle().await;
        tx.send(tag(1, result("hola amigo", true, 2_200))).await.unwrap();
        drop(tx);
        task.await.unwrap();

        let lines = out.lock().unwrap().clone();
        let finals: Vec<&str> = lines.iter().filter(|(_, f)| *f).map(|(l, _)| l.as_str()).collect();
        assert!(finals.iter().any(|l| l.starts_with("acc_1:") && l.contains("hello there") && l.contains("how are you")), "{finals:?}");
        assert!(finals.iter().any(|l| l.starts_with("acc_2:") && l.ends_with("hola amigo")), "{finals:?}");
        assert!(!finals.iter().any(|l| l.contains("how are you") && l.contains("hola amigo")), "{finals:?}");
    }

    #[tokio::test]
    async fn interim_only_words_of_the_old_provider_become_their_own_final_line() {
        let (tx, rx) = mpsc::channel(8);
        let signal: Arc<SwapSignal> = Arc::default();
        let out: Arc<Mutex<Vec<(String, bool)>>> = Default::default();
        let task = tokio::spawn(run_side(rx, signal.clone(), out.clone()));

        // No final yet: the old provider only guessed.
        tx.send(tag(0, result("good mor", false, 1_000))).await.unwrap();
        settle().await;
        signal.swapped();
        settle().await;
        tx.send(tag(1, result("buenos dias", true, 2_000))).await.unwrap();
        drop(tx);
        task.await.unwrap();

        let lines = out.lock().unwrap().clone();
        // The interim ("acc_1") is closed as a final with its words, and the new one gets "acc_2".
        assert!(lines.contains(&("acc_1:good mor".to_string(), true)), "{lines:?}");
        assert!(lines.contains(&("acc_2:buenos dias".to_string(), true)), "{lines:?}");
        assert!(!lines.contains(&("acc_1:buenos dias".to_string(), true)), "{lines:?}");
    }

    #[tokio::test]
    async fn a_new_providers_result_that_beats_the_swap_notice_still_starts_a_new_line() {
        let (tx, rx) = mpsc::channel(8);
        let signal: Arc<SwapSignal> = Arc::default();
        let out: Arc<Mutex<Vec<(String, bool)>>> = Default::default();
        let task = tokio::spawn(run_side(rx, signal.clone(), out.clone()));

        tx.send(tag(0, result("hello there", true, 1_000))).await.unwrap();
        // Both the new provider's result and, only after it, the notice are queued before the task runs.
        tx.send(tag(1, result("hola amigo", true, 2_000))).await.unwrap();
        signal.swapped();
        drop(tx);
        task.await.unwrap();

        let lines = out.lock().unwrap().clone();
        assert!(lines.contains(&("acc_2:hola amigo".to_string(), true)), "{lines:?}");
        assert!(!lines.iter().any(|(l, _)| l.contains("hello there") && l.contains("hola amigo")), "{lines:?}");
    }

    #[tokio::test]
    async fn a_late_result_of_the_old_provider_never_joins_the_new_line() {
        let (tx, rx) = mpsc::channel(8);
        let signal: Arc<SwapSignal> = Arc::default();
        let out: Arc<Mutex<Vec<(String, bool)>>> = Default::default();
        let task = tokio::spawn(run_side(rx, signal.clone(), out.clone()));

        tx.send(tag(0, result("hello there", true, 1_000))).await.unwrap();
        settle().await;
        signal.swapped();
        settle().await;
        tx.send(tag(1, result("hola amigo", true, 2_000))).await.unwrap();
        tx.send(tag(0, result("too late", true, 1_900))).await.unwrap();
        drop(tx);
        task.await.unwrap();

        let lines = out.lock().unwrap().clone();
        assert!(!lines.iter().any(|(l, _)| l.contains("too late")), "{lines:?}");
        assert!(lines.contains(&("acc_2:hola amigo".to_string(), true)), "{lines:?}");
    }

    #[tokio::test]
    async fn swapping_one_side_leaves_the_other_sides_open_line_open() {
        let (you_tx, you_rx) = mpsc::channel(8);
        let (them_tx, them_rx) = mpsc::channel(8);
        let (you_signal, them_signal): (Arc<SwapSignal>, Arc<SwapSignal>) = (Arc::default(), Arc::default());
        type Out = Arc<Mutex<Vec<(String, bool)>>>;
        let (you_out, them_out): (Out, Out) =
            (Default::default(), Default::default());
        let you_task = tokio::spawn(run_side(you_rx, you_signal.clone(), you_out.clone()));
        let them_task = tokio::spawn(run_side(them_rx, them_signal.clone(), them_out.clone()));

        you_tx.send(tag(0, result("you open line", true, 1_000))).await.unwrap();
        them_tx.send(tag(0, result("them open line", true, 1_000))).await.unwrap();
        settle().await;
        // Only Them is swapped.
        them_signal.swapped();
        settle().await;
        // Both sides then get their next words: Them starts a new line, You's line goes on.
        you_tx.send(tag(0, result("you more", true, 1_400))).await.unwrap();
        them_tx.send(tag(1, result("them new words", true, 1_400))).await.unwrap();
        settle().await;
        let last_id = |out: &Arc<Mutex<Vec<(String, bool)>>>| {
            out.lock().unwrap().last().unwrap().0.split(':').next().unwrap().to_string()
        };
        assert_eq!(last_id(&them_out), "acc_2", "Them's open line ended at the swap");
        assert_eq!(last_id(&you_out), "acc_1", "You's open line is still open");

        drop((you_tx, them_tx));
        you_task.await.unwrap();
        them_task.await.unwrap();
    }

    #[tokio::test]
    async fn a_direct_sides_open_interim_line_is_finalized_at_the_swap() {
        let (tx, mut rx) = mpsc::channel(8);
        let signal: Arc<SwapSignal> = Arc::default();
        let lines: Arc<Mutex<Vec<(u32, String, bool)>>> = Default::default();
        let sink = lines.clone();
        let task = {
            let signal = signal.clone();
            tokio::spawn(async move {
                pump_direct(&mut rx, &signal, |_| {}, |_| {}, move |generation, r| {
                    sink.lock().unwrap().push((generation, r.text, r.is_final));
                })
                .await;
            })
        };

        tx.send(tag(0, result("good mor", false, 1_000))).await.unwrap();
        settle().await;
        signal.swapped();
        settle().await;
        drop(tx);
        task.await.unwrap();

        let got = lines.lock().unwrap().clone();
        assert_eq!(got, [(0, "good mor".to_string(), false), (0, "good mor".to_string(), true)]);
    }

    #[test]
    fn accumulator_clear_is_an_empty_interim_update_payload() {
        let clear = Line { id: "them_x_acc_1".into(), text: String::new(), speaker_tag: None, timestamp_ms: 5, is_final: false, confidence: 1.0 };
        assert!(clear.is_interim_clear());
        let segment = clear.segment_json("Them");
        assert_eq!(segment["text"], "");
        assert_eq!(segment["is_final"], false);
    }

    #[test]
    fn ids_of_a_swapped_provider_get_their_own_prefix() {
        assert_eq!(generation_prefix("a3", 0), "a3");
        assert_eq!(generation_prefix("a3", 2), "a3s2");
    }

    #[tokio::test]
    async fn a_provider_swap_cuts_the_turn_before_the_new_providers_reports() {
        let (tx, mut rx) = mpsc::channel(8);
        let signal = SwapSignal::default();
        let started = ProviderTurn::Started { text: "old".into(), start_ms: 1 };
        let next = ProviderTurn::Started { text: "new".into(), start_ms: 2 };
        tx.send(Tagged { generation: 0, event: started.clone().into() }).await.unwrap();
        tx.send(Tagged { generation: 1, event: next.clone().into() }).await.unwrap();
        drop(tx);
        let mut reports = Vec::new();
        let mut accumulator = SegmentAccumulator::new(3_000);
        let pause = AtomicU64::new(3_000);
        pump_accumulated(&mut rx, &signal, &mut accumulator, &pause, None, |_| {}, |report| reports.push(report), |_| {}).await;
        assert_eq!(reports, [started, ProviderTurn::Cut, next]);
    }
}
