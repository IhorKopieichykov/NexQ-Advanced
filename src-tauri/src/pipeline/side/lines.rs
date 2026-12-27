//! A side's transcript task: provider results become transcript lines, which
//! leave through the side's output (see `events`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use tauri::{AppHandle, Manager};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::diarize::live::{LineLabeler, LiveDiarizer};
use crate::state::AppState;
use crate::stt::provider::{ProviderTurn, SttEvent, TranscriptResult};
use crate::stt::segment_accumulator::{AccumulatorOutput, SegmentAccumulator};

use super::events::{Line, SideOutput, SideSubscriber};
use super::subscribers::{LiveFeatures, Pipeline, Questions, TagLearner, Tally, Transcribe};
use super::swap::{SwapSignal, Tagged};
use super::voice_numbers::VoiceNumbers;
use super::Party;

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

/// Who reads what a side hears.
fn subscribers(app: &AppHandle, party: Party, options: &LinesOptions) -> Vec<Box<dyn SideSubscriber>> {
    let mut list: Vec<Box<dyn SideSubscriber>> = Vec::new();
    if let Some(diarizer) = options.tag_learner.clone() {
        list.push(Box::new(TagLearner(diarizer)));
    }
    list.push(Box::new(Tally::new(party, &options.provider_id)));
    let state = app.state::<AppState>();
    list.push(Box::new(Transcribe(state.live_transcript.current())));
    list.push(Box::new(Pipeline(state.live_pipeline.current())));
    // Question detection and the live features read the remote side only.
    if party == Party::Them {
        if let Some(engine) = state.intelligence.clone() {
            list.push(Box::new(Questions(engine)));
        }
        list.push(Box::new(LiveFeatures));
    }
    list
}

/// What a transcript task hands on, in the order it happened.
pub(super) enum Pumped<'a, L> {
    Heard(&'a TranscriptResult),
    Report(ProviderTurn),
    Line(L),
}

/// Turn a side's results into lines until its result channel closes.
pub fn spawn(app: AppHandle, party: Party, mut rx: mpsc::Receiver<Tagged>, signal: Arc<SwapSignal>, options: LinesOptions) -> JoinHandle<()> {
    let pause_threshold = app.state::<AppState>().pause_threshold_ms.clone();
    let mut numbers = VoiceNumbers::new(app.state::<AppState>().live_transcript.current());
    let mut output = SideOutput::new(party, subscribers(&app, party, &options));
    // Namespaced by side so the two sides' ids never collide.
    let prefix = format!("{}_{}", party.id_prefix(), options.session);

    tokio::spawn(async move {
        if options.merge {
            let mut accumulator = SegmentAccumulator::new(pause_threshold.load(Ordering::Relaxed));
            let merged = |line: AccumulatorOutput| Line::merged(format!("{prefix}_{}", line.id), line);
            pump_accumulated(&mut rx, &signal, &mut accumulator, &pause_threshold, options.labeler.as_deref(), &mut numbers, |pumped| match pumped {
                Pumped::Heard(result) => output.heard(result),
                Pumped::Report(report) => output.report(report),
                Pumped::Line(line) => output.line(merged(line)),
            })
            .await;
            // The line still open when the meeting ends.
            if let Some(line) = accumulator.flush() {
                output.line(merged(line));
            }
        } else {
            let mut counter = 0u64;
            pump_direct(&mut rx, &signal, |pumped| match pumped {
                Pumped::Heard(result) => output.heard(result),
                Pumped::Report(report) => output.report(report),
                Pumped::Line((generation, result)) => {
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
                    output.line(Line::direct(id, result));
                }
            })
            .await;
        }
        // No provider is left to end the turn still open.
        output.report(ProviderTurn::Cut);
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
///
/// Without a labeler that works, the engine's own speaker tags stand, as `numbers`
/// counts them; the labeler's numbers hold for the whole meeting by themselves.
pub(super) async fn pump_accumulated(
    rx: &mut mpsc::Receiver<Tagged>,
    signal: &SwapSignal,
    accumulator: &mut SegmentAccumulator,
    pause_threshold: &AtomicU64,
    labeler: Option<&crate::diarize::live::LineLabeler>,
    numbers: &mut VoiceNumbers,
    mut on: impl FnMut(Pumped<'_, AccumulatorOutput>),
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
                    on(Pumped::Report(ProviderTurn::Cut));
                    advance_accumulated_boundary(
                        accumulator,
                        signal,
                        &mut current,
                        generation,
                        &mut |line| on(Pumped::Line(line)),
                    );
                }
                let mut result = match event {
                    SttEvent::Transcript(result) => result,
                    SttEvent::Turn(report) => {
                        on(Pumped::Report(report));
                        continue;
                    }
                    SttEvent::SpeakersRenumbered => {
                        numbers.restart();
                        continue;
                    }
                };
                if labeler.is_none_or(|labeler| labeler.diarizer().is_failed()) {
                    numbers.tag(&mut result.speaker_tag);
                } else if let Some(labeler) = labeler {
                    if result.is_final {
                        // A result already waiting behind ends the wait of an engine that hurries.
                        let mut hurried = labeler.ends_wait_early() && !held.is_empty();
                        if !hurried {
                            let mut waiting = Box::pin(labeler.label(&mut result));
                            let mut open = true;
                            loop {
                                tokio::select! {
                                    _ = &mut waiting => break,
                                    next = rx.recv(), if open => match next {
                                        // Turns don't wait for the speaker's name.
                                        Some(Tagged { generation, event: SttEvent::Turn(report) }) if generation == current => {
                                            on(Pumped::Report(report));
                                        }
                                        next => {
                                            open = next.is_some();
                                            held.extend(next);
                                            if labeler.ends_wait_early() {
                                                hurried = true;
                                                break;
                                            }
                                        }
                                    },
                                }
                            }
                        }
                        if hurried {
                            labeler.label_without_waiting(&mut result);
                        }
                    }
                }
                on(Pumped::Heard(&result));
                // Live-update the threshold from settings changes.
                accumulator.set_pause_threshold(pause_threshold.load(Ordering::Relaxed));
                for output in accumulator.feed_result(result) {
                    on(Pumped::Line(output));
                }
            }
            _ = signal.flush.notified() => {
                let swapped_to = signal.generation();
                if current < swapped_to {
                    on(Pumped::Report(ProviderTurn::Cut));
                    advance_accumulated_boundary(
                        accumulator,
                        signal,
                        &mut current,
                        swapped_to,
                        &mut |line| on(Pumped::Line(line)),
                    );
                }
            }
        }
    }
}

/// The transcript task of a side whose provider makes its own segments (no
/// accumulator). `Pumped::Line` carries each result with the generation of the provider
/// that made it. When the provider is swapped, the interim line it left open is
/// passed on once more as a final.
async fn pump_direct(
    rx: &mut mpsc::Receiver<Tagged>,
    signal: &SwapSignal,
    mut on: impl FnMut(Pumped<'_, (u32, TranscriptResult)>),
) {
    let mut current = 0u32;
    let mut open: Option<(u32, TranscriptResult)> = None;
    loop {
        tokio::select! {
            biased;
            received = rx.recv() => {
                let Some(Tagged { generation, event }) = received else { break };
                if generation > current {
                    on(Pumped::Report(ProviderTurn::Cut));
                    if let Some((generation, mut line)) = open.take() {
                        line.is_final = true;
                        on(Pumped::Line((generation, line)));
                    }
                    current = generation;
                }
                let result = match event {
                    SttEvent::Transcript(result) => result,
                    SttEvent::Turn(report) => {
                        on(Pumped::Report(report));
                        continue;
                    }
                    // Only the user's own side comes here: one speaker.
                    SttEvent::SpeakersRenumbered => continue,
                };
                on(Pumped::Heard(&result));
                if result.is_final {
                    if open.as_ref().is_some_and(|(_, line)| line.segment_id == result.segment_id) {
                        open = None;
                    }
                } else if generation == current {
                    open = Some((generation, result.clone()));
                }
                on(Pumped::Line((generation, result)));
            }
            _ = signal.flush.notified() => {
                let swapped_to = signal.generation();
                if current < swapped_to {
                    on(Pumped::Report(ProviderTurn::Cut));
                    if let Some((generation, mut line)) = open.take() {
                        line.is_final = true;
                        on(Pumped::Line((generation, line)));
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
    use std::sync::Mutex;

    /// A pump callback that only looks at the lines.
    pub(crate) fn only_lines<L>(mut on_line: impl FnMut(L)) -> impl FnMut(Pumped<'_, L>) {
        move |pumped| {
            if let Pumped::Line(line) = pumped {
                on_line(line);
            }
        }
    }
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
            pump_accumulated(&mut rx, &signal, &mut acc, &pause, Some(&labeler), &mut VoiceNumbers::default(), move |pumped| {
                let Pumped::Heard(r) = pumped else { return };
                seen.lock().unwrap().push((r.text.clone(), r.is_final, Instant::now()));
            })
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
        pump_accumulated(&mut rx, &signal, &mut acc, &pause, None, &mut VoiceNumbers::default(), only_lines(move |o: AccumulatorOutput| {
            sink.lock().unwrap().push((format!("{}:{}", o.id, o.text), o.is_final));
        }))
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
                pump_direct(&mut rx, &signal, only_lines(move |(generation, r): (u32, TranscriptResult)| {
                    sink.lock().unwrap().push((generation, r.text, r.is_final));
                }))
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
        pump_accumulated(&mut rx, &signal, &mut accumulator, &pause, None, &mut VoiceNumbers::default(), |pumped| {
            if let Pumped::Report(report) = pumped {
                reports.push(report);
            }
        })
        .await;
        assert_eq!(reports, [started, ProviderTurn::Cut, next]);
    }

    #[tokio::test]
    async fn a_turn_report_is_not_held_back_by_the_speaker_labeler() {
        let (tx, mut rx) = mpsc::channel(8);
        let labeler = crate::diarize::live::lagging_labeler_for_test(0, false);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let task = tokio::spawn(async move {
            let mut accumulator = SegmentAccumulator::new(3_000);
            let pause = AtomicU64::new(3_000);
            let signal = SwapSignal::default();
            pump_accumulated(&mut rx, &signal, &mut accumulator, &pause, Some(&labeler), &mut VoiceNumbers::default(), move |pumped| {
                let what = match pumped {
                    Pumped::Heard(_) => "heard",
                    Pumped::Report(_) => "turn",
                    Pumped::Line(_) => return,
                };
                sink.lock().unwrap().push(what);
            })
            .await;
        });
        tx.send(tag(0, result("the first line", true, 1_000))).await.unwrap();
        tx.send(Tagged { generation: 0, event: ProviderTurn::Cut.into() }).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(*seen.lock().unwrap(), ["turn"]);
        drop(tx);
        task.await.unwrap();
        assert_eq!(*seen.lock().unwrap(), ["turn", "heard"]);
    }

    /// The speaker tags of the lines a side makes of `events`, each line once.
    async fn tags(labeler: Option<&LineLabeler>, mut numbers: VoiceNumbers, events: &[&str]) -> Vec<String> {
        let (tx, mut rx) = mpsc::channel(32);
        for (at, event) in (1u64..).zip(events) {
            let event = match *event {
                "again" => SttEvent::SpeakersRenumbered,
                who => TranscriptResult { speaker_tag: Some(who.into()), ..result(who, true, at * 1_000) }.into(),
            };
            tx.send(Tagged { generation: 0, event }).await.unwrap();
        }
        drop(tx);
        let mut heard = Vec::new();
        let mut accumulator = SegmentAccumulator::new(3_000);
        pump_accumulated(&mut rx, &SwapSignal::default(), &mut accumulator, &AtomicU64::new(3_000), labeler, &mut numbers, |pumped| {
            if let Pumped::Heard(result) = pumped {
                heard.push(result.speaker_tag.clone().unwrap_or_default());
            }
        })
        .await;
        heard
    }

    #[tokio::test]
    async fn a_new_connection_gives_no_voice_a_number_someone_had() {
        let events = ["again", "S1", "S2", "again", "S1", "S1", "again", "S2", "S1"];
        assert_eq!(tags(None, VoiceNumbers::default(), &events).await, ["S1", "S2", "S3", "S3", "S5", "S4"]);
        // Where the voices are told apart on this PC, their numbers hold.
        let labeler = crate::diarize::live::labeler_that_heard_for_test(0, 60_000, 1);
        assert_eq!(tags(Some(&labeler), VoiceNumbers::default(), &["again", "S1", "again", "S1"]).await, ["S2", "S2"]);
    }

    #[tokio::test]
    async fn a_new_capture_counts_on_and_the_name_and_joins_stay_with_the_first_voices() {
        use crate::transcript::live::{Edit, MeetingTranscript};
        use crate::transcript::{Heard, Place};
        let transcript = Arc::new(MeetingTranscript::new("m", Place::Online, Box::new(|_| {})));
        let say = |id: &str, tag: &str| {
            let heard = Heard {
                id: id.into(), text: id.into(), party: Party::Them, speaker_id: None, speaker_tag: Some(tag.into()),
                timestamp_ms: 1, is_final: true, confidence: 1.0,
            };
            transcript.change(|t| t.hear(heard, 1));
        };
        say("a", "S1");
        say("b", "S2");
        transcript.edit(Edit::Rename { key: "them:S1".into(), name: "Alice".into() });
        transcript.edit(Edit::Join { from: "them:S2".into(), into: "them:S1".into() });
        let numbers = VoiceNumbers::new(Arc::downgrade(&transcript));
        let tags = tags(None, numbers, &["again", "S1"]).await;
        assert_eq!(tags, ["S3"]);
        say("c", &tags[0]);
        // Joining the new number once is enough, also for lines to come.
        transcript.edit(Edit::Join { from: "them:S3".into(), into: "them:S1".into() });
        say("d", "S3");
        let shown: Vec<_> = transcript.everything().lines.into_iter().map(|line| line.speaker_tag.unwrap()).collect();
        assert_eq!(shown, ["S1"; 4]);
        transcript.edit(Edit::UndoJoin { from: "them:S3".into() });
        let list = transcript.everything().speakers.unwrap().list;
        let name = |key: &str| list.iter().find(|person| person.id == key).unwrap().display_name.clone();
        assert_eq!((name("them:S1"), name("them:S3")), ("Alice".into(), "Speaker 3".into()));
    }
}
