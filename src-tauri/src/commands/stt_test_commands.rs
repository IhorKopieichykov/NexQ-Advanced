//! Settings → Test speech: the person talks into the microphone and sees what a
//! side's speech-to-text writes. The provider is made and its results become
//! lines as in a meeting, but nothing leaves this test: no transcript, no
//! questions, no recording.

use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{command, AppHandle, State};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::audio::vad::calculate_rms;
use crate::audio::{AudioCaptureManager, AudioChunk, PartyAudioConfig, PartyRole};
use crate::llm::provider::CancelToken;
use crate::pipeline::side::events::{SideEvent, SideOutput, SideSubscriber};
use crate::pipeline::side::lines::{self, LinesOptions};
use crate::pipeline::side::swap::SwapSignal;
use crate::pipeline::side::Party;
use crate::state::AppState;
use crate::stt::provider::{STTProvider, STTProviderType};
use crate::stt::status::{ConnectionStatusEvent, Listener, ProviderNotice};
use crate::stt::{factory, user_error_or};
use crate::user_error::UserError;

use super::model_commands::begin_check;

/// A forgotten test must not go on costing money. Counted from when it listens.
const LIMIT: Duration = Duration::from_secs(120);
/// How often the loudness is told.
const LEVEL_EVERY: Duration = Duration::from_millis(100);
/// Quieter than this (RMS of 16-bit samples) is no sound, as in the device test.
const SOUND_RMS: f32 = 100.0;
/// The RMS that fills the level bar, as in the device test.
const FULL_RMS: f32 = 3000.0;
/// How long the last lines get once the provider has stopped.
const LAST_LINES_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SttTestEvent {
    /// The model is loaded or the service connected: what is said now is recognized.
    Listening,
    /// The connection was lost; the provider is trying again.
    Reconnecting,
    /// A line is new or reads differently now. Without text it is taken back.
    Line { id: String, text: String },
    /// The microphone's loudness, 0 to 1, and whether it is a sound at all.
    Level { level: f32, sound: bool },
    /// Something to know that doesn't end the test.
    Warning { warning: UserError },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SttTestResult {
    /// It ended by itself, not by Stop.
    limit_reached: bool,
}

type Tell = Arc<dyn Fn(SttTestEvent) + Send + Sync>;

/// Shows the lines instead of writing them into a transcript.
struct Show {
    tell: Tell,
    /// The latest line as last confirmed: what is left when its newer words are taken back.
    confirmed: (String, String),
}

impl SideSubscriber for Show {
    fn receive(&mut self, _: Party, event: &SideEvent<'_>) {
        let SideEvent::Line(line) = event else { return };
        if line.is_final {
            self.confirmed = (line.id.clone(), line.text.clone());
        }
        let text = if line.is_interim_clear() && self.confirmed.0 == line.id { &self.confirmed.1 } else { &line.text };
        (self.tell)(SttTestEvent::Line { id: line.id.clone(), text: text.clone() });
    }
}

/// The error a provider told about.
fn told_error(status: ConnectionStatusEvent) -> UserError {
    UserError {
        code: status.code.unwrap_or_default(),
        params: status.params.unwrap_or_default(),
        message: status.message.unwrap_or_default(),
    }
}

/// Runs `provider` on the microphone `open_mic` opens until it is stopped, the
/// limit is reached or something fails. The last words are waited for.
async fn run(
    provider: &mut dyn STTProvider,
    mut notices: mpsc::UnboundedReceiver<ProviderNotice>,
    open_mic: impl FnOnce() -> Result<mpsc::Receiver<AudioChunk>, UserError>,
    close_mic: impl FnOnce(),
    pause_threshold: Arc<AtomicU64>,
    stop: &CancelToken,
    tell: Tell,
) -> Result<SttTestResult, UserError> {
    let (tx, results) = mpsc::channel(256);
    let signal = Arc::<SwapSignal>::default();
    let started = async {
        // Says at once that a key is refused; opening the stream would try for half a minute.
        if provider.provider_type() != STTProviderType::ParakeetTdt {
            provider.test_connection().await.map_err(|e| user_error_or(e.as_ref(), "stt.connectionTestFailed"))?;
        }
        provider.start_stream(signal.attach(&tx)).await.map_err(|e| user_error_or(e.as_ref(), "stt.startFailed"))
    };
    let started = tokio::select! {
        biased;
        _ = stop.cancelled() => None,
        started = started => Some(started),
    };
    drop(tx);
    match started {
        Some(Ok(())) => {}
        Some(Err(error)) => return Err(error),
        None => {
            let _ = provider.stop_stream().await;
            return Ok(SttTestResult { limit_reached: false });
        }
    }

    let options = LinesOptions { provider_id: provider.provider_type().as_str().into(), session: "test".into(), labeler: None };
    let output = SideOutput::new(Party::You, vec![Box::new(Show { tell: tell.clone(), confirmed: Default::default() })]);
    let lines = lines::spawn_into(output, Party::You, results, signal, pause_threshold, options);

    let ended = match open_mic() {
        Ok(mut audio) => {
            let ended = listen(provider, &mut notices, &mut audio, stop, &tell).await;
            close_mic();
            // What the microphone heard up to now.
            while let Ok(chunk) = audio.try_recv() {
                let _ = provider.feed_audio(chunk).await;
            }
            ended
        }
        Err(error) => Err(error),
    };
    let _ = provider.stop_stream().await;
    if tokio::time::timeout(LAST_LINES_WAIT, lines).await.is_err() {
        log::warn!("Speech test: the last lines did not come in time");
    }
    ended
}

async fn listen(
    provider: &mut dyn STTProvider,
    notices: &mut mpsc::UnboundedReceiver<ProviderNotice>,
    audio: &mut mpsc::Receiver<AudioChunk>,
    stop: &CancelToken,
    tell: &Tell,
) -> Result<SttTestResult, UserError> {
    let mut deadline = Instant::now() + LIMIT;
    let mut listening = false;
    let mut loudest = 0.0f32;
    let mut level_told = Instant::now();
    loop {
        tokio::select! {
            biased;
            _ = stop.cancelled() => return Ok(SttTestResult { limit_reached: false }),
            _ = tokio::time::sleep_until(deadline) => return Ok(SttTestResult { limit_reached: true }),
            Some(notice) = notices.recv() => {
                let ProviderNotice::Status(status) = notice else { continue };
                match status.status.as_str() {
                    "connected" | "ready" => {
                        if !std::mem::replace(&mut listening, true) {
                            deadline = Instant::now() + LIMIT;
                        }
                        tell(SttTestEvent::Listening);
                    }
                    "reconnecting" => tell(SttTestEvent::Reconnecting),
                    "on_processor" => tell(SttTestEvent::Warning { warning: told_error(status) }),
                    "error" => return Err(told_error(status)),
                    _ => {}
                }
            }
            chunk = audio.recv() => {
                let Some(chunk) = chunk else {
                    return Err(UserError::new("stt.testMicClosed"));
                };
                loudest = loudest.max(calculate_rms(&chunk.pcm_data));
                if level_told.elapsed() >= LEVEL_EVERY {
                    tell(SttTestEvent::Level { level: (loudest / FULL_RMS).min(1.0), sound: loudest > SOUND_RMS });
                    (loudest, level_told) = (0.0, Instant::now());
                }
                provider.feed_audio(chunk).await.map_err(|e| user_error_or(e.as_ref(), "stt.writeError"))?;
            }
        }
    }
}

/// Test the speech-to-text of a side as set up in `config`, with the microphone
/// `mic_device`. Answers when the test is over.
#[command]
pub async fn test_stt(
    config: PartyAudioConfig,
    mic_device: String,
    on_event: Channel<SttTestEvent>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<SttTestResult, UserError> {
    let _check = begin_check(&state)?;
    let _lease = state.idle_unload.job_lease();
    let stop = state.stt_test.begin();
    let side = match config.role {
        PartyRole::You => Party::You,
        PartyRole::Them => Party::Them,
    };
    let (notice_tx, notices) = mpsc::unbounded_channel();
    let listener: Listener = Arc::new(move |notice| drop(notice_tx.send(notice)));
    let mut provider = factory::create(&config, &state, &app, side.label(), listener)
        .await?
        .ok_or_else(|| UserError::new("stt.noModel"))?;

    let open_mic = || {
        let mut audio = state.audio.lock().map_err(|_| UserError::busy())?;
        audio.get_or_insert_with(AudioCaptureManager::new).start_test(&mic_device, true)
    };
    let close_mic = || {
        if let Some(audio) = state.audio.lock().ok().as_mut().and_then(|audio| audio.as_mut()) {
            audio.stop_test();
        }
    };
    let tell: Tell = Arc::new(move |event| drop(on_event.send(event)));
    let result = run(provider.as_mut(), notices, open_mic, close_mic, state.pause_threshold_ms.clone(), &stop, tell).await;
    match &result {
        Ok(done) => log::info!("Speech test of {} ended, limit reached: {}", config.stt_provider, done.limit_reached),
        Err(error) => log::warn!("Speech test of {} failed: {}", config.stt_provider, error.message),
    }
    result
}

/// End the speech test; its command answers once the last words are there.
#[command]
pub fn stop_stt_test(state: State<'_, AppState>) {
    state.stt_test.stop();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::AudioSource;
    use crate::stt::provider::{SttEvent, TranscriptResult};
    use crate::stt::status::StatusTeller;
    use async_trait::async_trait;
    use std::sync::Mutex;

    type Failure = Box<dyn std::error::Error + Send + Sync>;

    /// Writes a word for each chunk, and one more when it is stopped.
    #[derive(Default)]
    struct Fake {
        results: Option<mpsc::Sender<SttEvent>>,
        status: StatusTeller,
        refused: bool,
        fails_while_listening: bool,
        started: bool,
        words: usize,
    }

    impl Fake {
        async fn say(&mut self, is_final: bool) {
            self.words += 1;
            let text = (1..=self.words).map(|n| format!("word{n}")).collect::<Vec<_>>().join(" ");
            let result = TranscriptResult { is_final, text, confidence: 1.0, timestamp_ms: 1_000, segment_id: None, ..TranscriptResult::clear_interim() };
            self.results.as_ref().unwrap().send(result.into()).await.unwrap();
        }
    }

    #[async_trait]
    impl STTProvider for Fake {
        fn provider_name(&self) -> &str {
            "Fake"
        }
        fn provider_type(&self) -> STTProviderType {
            STTProviderType::Deepgram
        }
        async fn start_stream(&mut self, results: mpsc::Sender<SttEvent>) -> Result<(), Failure> {
            self.started = true;
            self.results = Some(results);
            self.status.status("connected", None);
            Ok(())
        }
        async fn feed_audio(&mut self, _: AudioChunk) -> Result<(), Failure> {
            self.say(false).await;
            if self.fails_while_listening {
                self.status.error(&UserError::new("stt.rateLimited").with("provider", "Fake"));
            }
            Ok(())
        }
        async fn stop_stream(&mut self) -> Result<(), Failure> {
            if self.results.is_some() {
                self.say(true).await;
                self.results = None;
            }
            Ok(())
        }
        async fn test_connection(&self) -> Result<bool, Failure> {
            if self.refused {
                return Err(UserError::new("stt.keyRejected").with("provider", "Fake").into());
            }
            Ok(true)
        }
        fn set_language(&mut self, _: &str) {}
    }

    fn chunk(sample: i16) -> AudioChunk {
        AudioChunk { pcm_data: vec![sample; 1_600], source: AudioSource::Mic, timestamp_ms: 0, is_speech: false }
    }

    struct Done {
        result: Result<SttTestResult, UserError>,
        events: Vec<SttTestEvent>,
        mic_closed: bool,
    }

    impl Done {
        fn last_line(&self) -> &str {
            let text = |event: &SttTestEvent| matches!(event, SttTestEvent::Line { .. });
            match self.events.iter().rfind(|event| text(event)) {
                Some(SttTestEvent::Line { text, .. }) => text,
                _ => "",
            }
        }
    }

    /// A chunk is heard, then `stop` after `stop_after`.
    async fn test(fake: &mut Fake, mic: Result<(), UserError>, stop_after: Option<Duration>) -> Done {
        let (notice_tx, notices) = mpsc::unbounded_channel();
        fake.status = StatusTeller::new("fake", "You", Arc::new(move |notice| drop(notice_tx.send(notice))));
        let events: Arc<Mutex<Vec<SttTestEvent>>> = Arc::default();
        let sink = events.clone();
        let (audio_tx, audio_rx) = mpsc::channel(8);
        audio_tx.send(chunk(2_000)).await.unwrap();
        let stop = Arc::new(CancelToken::new());
        if let Some(after) = stop_after {
            let stop = stop.clone();
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                stop.cancel();
            });
        }
        let mut mic_closed = false;
        let result = run(
            fake,
            notices,
            || mic.map(|()| audio_rx),
            || mic_closed = true,
            Arc::new(AtomicU64::new(3_000)),
            &stop,
            Arc::new(move |event| sink.lock().unwrap().push(event)),
        )
        .await;
        drop(audio_tx);
        let events = events.lock().unwrap().clone();
        Done { result, events, mic_closed }
    }

    #[tokio::test(start_paused = true)]
    async fn the_words_come_as_they_are_said_and_the_last_ones_after_stop() {
        let done = test(&mut Fake::default(), Ok(()), Some(Duration::from_secs(5))).await;
        assert_eq!(done.result, Ok(SttTestResult { limit_reached: false }));
        assert_eq!(done.events[0], SttTestEvent::Listening);
        assert!(done.events.iter().any(|e| matches!(e, SttTestEvent::Line { text, .. } if text == "word1")), "{:?}", done.events);
        assert_eq!(done.last_line(), "word1 word2");
        assert!(done.mic_closed);
    }

    #[tokio::test(start_paused = true)]
    async fn a_forgotten_test_ends_by_itself() {
        let started = Instant::now();
        let done = test(&mut Fake::default(), Ok(()), None).await;
        assert_eq!(done.result, Ok(SttTestResult { limit_reached: true }));
        assert!(started.elapsed() >= LIMIT && started.elapsed() < LIMIT * 2);
        assert_eq!(done.last_line(), "word1 word2");
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_key_ends_it_before_the_stream_and_the_microphone() {
        let mut fake = Fake { refused: true, ..Default::default() };
        let done = test(&mut fake, Ok(()), None).await;
        assert_eq!(done.result.unwrap_err().code, "stt.keyRejected");
        assert!(!fake.started && !done.mic_closed);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failure_while_listening_ends_it_and_keeps_the_words() {
        let mut fake = Fake { fails_while_listening: true, ..Default::default() };
        let done = test(&mut fake, Ok(()), None).await;
        let error = done.result.as_ref().unwrap_err();
        assert_eq!((error.code.as_str(), &error.params["provider"]), ("stt.rateLimited", &"Fake".into()));
        assert_eq!(done.last_line(), "word1 word2");
        assert!(done.mic_closed);
    }

    #[tokio::test(start_paused = true)]
    async fn a_microphone_that_does_not_open_stops_the_provider() {
        let mut fake = Fake::default();
        let done = test(&mut fake, Err(UserError::because("audio.testFailed", "busy")), None).await;
        assert_eq!(done.result.unwrap_err().code, "audio.testFailed");
        assert!(fake.started && fake.results.is_none());
    }

    #[test]
    fn words_taken_back_leave_what_was_confirmed() {
        use crate::pipeline::side::events::Line;
        let events: Arc<Mutex<Vec<SttTestEvent>>> = Arc::default();
        let sink = events.clone();
        let mut show = Show { tell: Arc::new(move |event| sink.lock().unwrap().push(event)), confirmed: Default::default() };
        let mut hear = |id: &str, text: &str, is_final| {
            let line = Line { id: id.into(), text: text.into(), speaker_tag: None, timestamp_ms: 0, is_final, confidence: 1.0 };
            show.receive(Party::You, &SideEvent::Line(line));
        };
        hear("1", "Hello.", true);
        hear("1", "Hello. How", false);
        hear("1", "", false);
        hear("2", "", false);
        let texts: Vec<_> = events.lock().unwrap().iter().map(|e| match e {
            SttTestEvent::Line { text, .. } => text.clone(),
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(texts, ["Hello.", "Hello. How", "Hello.", ""]);
    }

    /// `NEXQ_EVAL_MODEL_DIR=<folder of a Parakeet model> cargo test --lib stt_test -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs a downloaded model"]
    async fn a_real_model_writes_what_is_said() {
        use crate::stt::local::{buffered::BufferedStt, downloads::validate, parakeet};
        let dir = std::path::PathBuf::from(std::env::var_os("NEXQ_EVAL_MODEL_DIR").expect("NEXQ_EVAL_MODEL_DIR"));
        let (notice_tx, notices) = mpsc::unbounded_channel();
        let load = move |threads| parakeet::load(&dir, threads, Arc::new(|why: &str| println!("on the processor: {why}")));
        let mut provider = BufferedStt::new(STTProviderType::ParakeetTdt, "You", Arc::new(load));
        provider.set_status(StatusTeller::new("parakeet_tdt", "You", Arc::new(move |notice| drop(notice_tx.send(notice)))));
        let stop = Arc::new(CancelToken::new());
        let (audio_tx, audio_rx) = mpsc::channel(64);
        let stopper = stop.clone();
        tokio::spawn(async move {
            for pcm in validate::validation_clip().chunks(1_600) {
                audio_tx.send(AudioChunk { pcm_data: pcm.to_vec(), ..chunk(0) }).await.unwrap();
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            stopper.cancel();
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        let started = Instant::now();
        let texts: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let sink = texts.clone();
        let tell: Tell = Arc::new(move |event| match event {
            SttTestEvent::Level { .. } => {}
            SttTestEvent::Line { id, text } => {
                println!("{:>5} ms {id}: {text}", started.elapsed().as_millis());
                sink.lock().unwrap().push((id, text));
            }
            other => println!("{:>5} ms {other:?}", started.elapsed().as_millis()),
        });
        run(&mut provider, notices, || Ok(audio_rx), || (), Arc::new(AtomicU64::new(3_000)), &stop, tell).await.unwrap();
        let said = texts.lock().unwrap().last().unwrap().1.clone();
        assert!(validate::says_the_validation_clip(&said), "{said}");
    }
}
