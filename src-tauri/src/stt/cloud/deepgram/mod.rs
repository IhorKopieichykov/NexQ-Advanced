//! Deepgram Flux: streaming speech-to-text that finds the turns itself, over
//! wss://api.deepgram.com/v2/listen ([`flux`] has its URL and messages).
//!
//! - It reconnects in the background for the whole meeting (1, 2, 4, 8, then every
//!   15 s); audio captured while offline (up to 30 s) is replayed after reconnecting.
//! - Muting a party closes its stream, so muted time isn't streamed or billed;
//!   unmuting reconnects at once and replays the audio captured while connecting.
//! - The window is told the state of the connection.
//! - A stream ends with {"type":"CloseStream"}.

pub mod flux;

use crate::stt::time::epoch_ms;
use crate::stt::provider::{ProviderTurn, SttEvent};
use async_trait::async_trait;
use futures::stream::{SplitSink, SplitStream};
use futures::{FutureExt, SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::audio::AudioChunk;
use flux::{FluxMessage, FluxTurns};
use crate::stt::cloud::ConnectionStatusEvent;
use crate::stt::provider::{STTProviderType, STTProvider};

/// The Deepgram settings.
/// Serialized to/from JSON for the IPC boundary. A saved config can lack fields (an older or
/// partly saved one): each missing field takes its default.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DeepgramConfig {
    /// "flux-general-en" or "flux-general-multi"
    pub model: String,
    /// Remove profanity from transcript
    pub profanity_filter: bool,
    /// Convert written numbers to numerals ("nine hundred" → "900")
    pub numerals: bool,
    /// Keyterm prompts (up to 100) — words/phrases model focuses on
    pub keyterms: Vec<String>,
}

impl Default for DeepgramConfig {
    fn default() -> Self {
        Self {
            model: "flux-general-multi".to_string(),
            profanity_filter: false,
            numerals: false,
            keyterms: Vec::new(),
        }
    }
}

/// Percent-encodes a query value: everything but letters, digits and `-._~`, byte by
/// byte in UTF-8, so a term such as `C#`, `Q&A` or `Müller` cannot cut or break the URL.
pub fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Whether a failed handshake is Deepgram refusing the request itself (400 bad
/// request, 414 URI too long), which too many or too long keyterms cause.
fn is_keyterm_rejection(error: &(dyn std::error::Error + 'static)) -> bool {
    match error.downcast_ref::<tokio_tungstenite::tungstenite::Error>() {
        Some(tokio_tungstenite::tungstenite::Error::Http(response)) => matches!(response.status().as_u16(), 400 | 414),
        _ => false,
    }
}

/// `url` without its `keyterm=` parameters.
fn strip_keyterms(url: &str) -> String {
    let Some((base, query)) = url.split_once('?') else {
        return url.to_string();
    };
    let kept: Vec<&str> = query.split('&').filter(|p| !p.starts_with("keyterm=")).collect();
    if kept.is_empty() { base.to_string() } else { format!("{base}?{}", kept.join("&")) }
}

/// Event name: a stream started without the person's vocabulary because Deepgram refused it.
pub const VOCABULARY_DROPPED_EVENT: &str = "stt_vocabulary_dropped";

/// Payload of [`VOCABULARY_DROPPED_EVENT`].
#[derive(Debug, Clone, Serialize)]
pub struct VocabularyDroppedEvent {
    pub provider: String,
    pub party: String,
}

/// Sample rate of the audio sent to Deepgram (`sample_rate=16000`, mono).
const SAMPLE_RATE: u64 = 16_000;

/// Audio kept while Deepgram is offline, replayed after reconnecting (30 s).
const PENDING_AUDIO_MAX_SAMPLES: usize = 30 * SAMPLE_RATE as usize;

/// How long stop_stream waits for Deepgram's last results after CloseStream.
const FINAL_RESULTS_WAIT: Duration = Duration::from_secs(5);

/// Audio piled up while "connected" (writer stuck on a half-open socket):
/// treat the connection as lost and reconnect (5 s).
const STALLED_AUDIO_SAMPLES: usize = 5 * SAMPLE_RATE as usize;

type DeepgramSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Delay before reconnect attempt `attempt` (1-based): 1, 2, 4, 8, then every 15 s.
fn reconnect_backoff(attempt: u32) -> Duration {
    Duration::from_secs((1u64 << attempt.saturating_sub(1).min(4)).min(15))
}

/// Maps Deepgram's clock (how much audio it has received on this connection)
/// to wall-clock time: each point where the audio sent does not follow on from
/// the audio before it records the wall-clock time at that offset.
struct AudioTimeline {
    /// Samples sent on this connection.
    sent_samples: u64,
    /// (audio offset ms, epoch ms of that audio) where a stretch begins, ascending.
    resumes: Vec<(u64, u64)>,
    /// Capture time the previous sent chunk ended at.
    last_end_ms: Option<u64>,
}

impl AudioTimeline {
    /// Resume points kept: results only ever refer to recent audio.
    const MAX_RESUMES: usize = 1024;

    /// A capture-time jump between two sent chunks larger than this is a gap
    /// in what Deepgram heard (audio left out of a replay, or never captured).
    const GAP_MS: u64 = 200;

    fn new() -> Self {
        Self { sent_samples: 0, resumes: Vec::new(), last_end_ms: None }
    }

    fn sent_ms(&self) -> u64 {
        self.sent_samples * 1000 / SAMPLE_RATE
    }

    /// A chunk of `samples` was sent; its audio was captured ending at `captured_at_ms`.
    /// Contiguous audio shares one resume point, so replaying 30 s of small
    /// chunks doesn't push the older points out.
    fn sent(&mut self, samples: u64, captured_at_ms: u64) {
        let start_ms = captured_at_ms.saturating_sub(samples * 1000 / SAMPLE_RATE);
        if self.last_end_ms.is_none_or(|end| start_ms.abs_diff(end) > Self::GAP_MS) {
            self.resumes.push((self.sent_ms(), start_ms));
            if self.resumes.len() > Self::MAX_RESUMES {
                self.resumes.drain(..Self::MAX_RESUMES / 2);
            }
        }
        self.last_end_ms = Some(captured_at_ms);
        self.sent_samples += samples;
    }

    /// Wall-clock time of the audio at `offset_ms` on Deepgram's clock.
    fn epoch_at(&self, offset_ms: u64) -> Option<u64> {
        let &(audio_ms, epoch_ms) = self.resumes.iter().rev().find(|(audio_ms, _)| *audio_ms <= offset_ms)?;
        Some(epoch_ms + (offset_ms - audio_ms))
    }
}

/// Deepgram streaming STT provider.
pub struct DeepgramSTT {
    api_key: String,
    language: String,
    config: DeepgramConfig,
    is_streaming: bool,
    result_tx: Option<mpsc::Sender<SttEvent>>,
    /// Channel to send audio data to the WebSocket writer task
    audio_tx: Option<mpsc::Sender<Vec<u8>>>,
    stop_flag: Arc<AtomicBool>,
    /// Deepgram's clock vs wall-clock time, for the current connection.
    timeline: Arc<Mutex<AudioTimeline>>,
    /// Party label for status events ("You" or "Them")
    party: String,
    /// App handle for emitting status events
    app_handle: Option<tauri::AppHandle>,
    /// Connection state: 0=disconnected, 1=connecting, 2=connected, 3=error
    connection_state: Arc<AtomicU8>,
    /// Reader of the current connection; stop_stream waits for its last results.
    reader_task: Option<tokio::task::JoinHandle<()>>,
    /// Background reconnect attempt while the meeting goes on (socket, when connected).
    reconnect_task: Option<tokio::task::JoinHandle<Result<(DeepgramSocket, Instant), String>>>,
    reconnect_attempt: u32,
    next_reconnect_at: Option<Instant>,
    /// Audio captured while offline (or while the writer was busy), oldest first.
    pending_audio: VecDeque<AudioChunk>,
    pending_samples: usize,
    /// The party is muted, so no stream is open and nothing is sent.
    paused: bool,
    /// Set by an unmute until the new stream is ready (for the log).
    resuming_since: Option<Instant>,
    /// The stream closed by the latest mute, delivering its last turn
    /// (at most FINAL_RESULTS_WAIT). stop_stream waits for it.
    closing_reader: Option<tokio::task::JoinHandle<()>>,
    /// Tests point the provider at a local WebSocket server.
    url_override: Option<String>,
    /// The frontend was told this stream runs without vocabulary.
    vocabulary_notified: Arc<AtomicBool>,
}

impl Default for DeepgramSTT {
    fn default() -> Self {
        Self::new()
    }
}

impl DeepgramSTT {
    pub fn new() -> Self {
        Self {
            api_key: String::new(),
            language: "en".to_string(),
            config: DeepgramConfig::default(),
            is_streaming: false,
            result_tx: None,
            audio_tx: None,
            stop_flag: Arc::new(AtomicBool::new(false)),
            timeline: Arc::new(Mutex::new(AudioTimeline::new())),
            party: "Them".to_string(),
            app_handle: None,
            connection_state: Arc::new(AtomicU8::new(0)),
            reader_task: None,
            reconnect_task: None,
            reconnect_attempt: 0,
            next_reconnect_at: None,
            vocabulary_notified: Arc::new(AtomicBool::new(false)),
            pending_audio: VecDeque::new(),
            pending_samples: 0,
            paused: false,
            resuming_since: None,
            closing_reader: None,
            url_override: None,
        }
    }

    /// Create with an API key.
    pub fn with_api_key(api_key: &str) -> Self {
        Self {
            api_key: api_key.to_string(),
            ..Self::new()
        }
    }

    /// Set the API key.
    pub fn set_api_key(&mut self, api_key: &str) {
        self.api_key = api_key.to_string();
    }

    /// Set the Deepgram configuration (model + feature flags).
    /// Takes effect on the next connection (not mid-stream).
    pub fn set_config(&mut self, config: DeepgramConfig) {
        self.config = config;
    }

    /// Set the party label for status events.
    pub fn set_party(&mut self, party: &str) {
        self.party = party.to_string();
    }

    /// Set the Tauri app handle for emitting status events.
    pub fn set_app_handle(&mut self, handle: tauri::AppHandle) {
        self.app_handle = Some(handle);
    }

    /// The WebSocket URL from the current config.
    fn ws_url(&self) -> String {
        flux::ws_url(self.url_override.as_deref().unwrap_or(flux::URL), &self.config, &self.language)
    }

    /// Convert i16 PCM samples to raw bytes (little-endian) for Deepgram.
    fn pcm_to_bytes(samples: &[i16]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(samples.len() * 2);
        for &sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    }

    /// Emit a connection status event to the frontend.
    fn emit_status(
        app_handle: &Option<tauri::AppHandle>,
        party: &str,
        status: &str,
        message: Option<String>,
    ) {
        if let Some(ref handle) = app_handle {
            let event = ConnectionStatusEvent::new("deepgram", party, status, message);
            if let Err(e) = tauri::Emitter::emit(handle, "stt_connection_status", &event) {
                log::warn!("DeepgramSTT: Failed to emit status event: {}", e);
            }
        }
    }

    /// Emit an error status whose message is a coded `UserError`.
    fn emit_error(app_handle: &Option<tauri::AppHandle>, party: &str, error: &crate::user_error::UserError) {
        if let Some(ref handle) = app_handle {
            let event = ConnectionStatusEvent::with_error("deepgram", party, "error", error);
            if let Err(e) = tauri::Emitter::emit(handle, "stt_connection_status", &event) {
                log::warn!("DeepgramSTT: Failed to emit status event: {}", e);
            }
        }
    }

    /// Why connecting to Deepgram failed for good: the key is refused, the account is rate limited, or the connection failed.
    fn connect_failure(error: &(dyn std::error::Error + 'static)) -> crate::user_error::UserError {
        use crate::user_error::UserError;
        let text = error.to_string();
        if text.contains("401") || text.contains("Unauthorized") {
            UserError::new("stt.keyRejected").with("provider", "Deepgram")
        } else if text.contains("429") {
            UserError::new("stt.rateLimited").with("provider", "Deepgram")
        } else {
            UserError::because("stt.connectFailed", text).with("provider", "Deepgram")
        }
    }

    /// Attempt to connect to Deepgram WebSocket. Returns the split stream.
    async fn connect(
        api_key: &str,
        url: &str,
    ) -> Result<
        WebSocketStream<MaybeTlsStream<TcpStream>>,
        Box<dyn std::error::Error + Send + Sync>,
    > {
        let request = tokio_tungstenite::tungstenite::http::Request::builder()
            .uri(url)
            .header("Authorization", format!("Token {}", api_key))
            .header("Host", "api.deepgram.com")
            .header("Upgrade", "websocket")
            .header("Connection", "Upgrade")
            .header("Sec-WebSocket-Version", "13")
            .header(
                "Sec-WebSocket-Key",
                tokio_tungstenite::tungstenite::handshake::client::generate_key(),
            )
            .body(())?;

        let (ws_stream, _response) = crate::net::ws::connect(request).await?;
        Ok(ws_stream)
    }

    /// Tell the frontend this stream runs without the vocabulary (once per stream).
    fn emit_vocabulary_dropped(app_handle: &Option<tauri::AppHandle>, party: &str, told: &AtomicBool) {
        if told.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(handle) = app_handle {
            let event = VocabularyDroppedEvent { provider: "deepgram".to_string(), party: party.to_string() };
            if let Err(e) = tauri::Emitter::emit(handle, VOCABULARY_DROPPED_EVENT, &event) {
                log::warn!("DeepgramSTT: Failed to emit vocabulary event: {}", e);
            }
        }
    }

    /// [`Self::connect`], and when Deepgram refuses the handshake with 400 or
    /// 414 while the URL carries keyterms (too many or too long for it), one
    /// more try without them, so transcription still starts. `on_dropped` runs
    /// when the second try (without keyterms) is what connected.
    async fn connect_with_keyterm_fallback(
        api_key: &str,
        url: &str,
        on_dropped: impl FnOnce(),
    ) -> Result<
        WebSocketStream<MaybeTlsStream<TcpStream>>,
        Box<dyn std::error::Error + Send + Sync>,
    > {
        match Self::connect(api_key, url).await {
            Err(e) if is_keyterm_rejection(e.as_ref()) && url.contains("keyterm=") => {
                log::warn!("DeepgramSTT: handshake refused with keyterms ({e}); reconnecting once without keyterms");
                let ws = Self::connect(api_key, &strip_keyterms(url)).await?;
                on_dropped();
                Ok(ws)
            }
            other => other,
        }
    }

    /// The events of a Flux message, the turn report first. Errors and
    /// warnings are logged (codes and descriptions only, never text).
    fn on_message(
        json_str: &str,
        speaker: &str,
        turns: &mut FluxTurns,
        timeline: &AudioTimeline,
    ) -> Vec<SttEvent> {
        let Some(message) = FluxMessage::parse(json_str) else { return Vec::new() };
        match message {
            FluxMessage::TurnInfo(info) => {
                let (turn, result) = turns.on_turn_info(&info, |ms| timeline.epoch_at(ms), epoch_ms());
                return turn.map(SttEvent::from).into_iter().chain(result.map(SttEvent::from)).collect();
            }
            FluxMessage::Connected => {
                log::info!("DeepgramSTT: Flux session ready ({})", speaker);
            }
            FluxMessage::Error { code, description } => {
                log::warn!("DeepgramSTT: Flux error ({}): {} {}", speaker, code, description);
            }
            FluxMessage::Warning { code, description } => {
                log::warn!("DeepgramSTT: Flux warning ({}): {} {}", speaker, code, description);
            }
            FluxMessage::Other => {}
        }
        Vec::new()
    }

    /// The task that reads the connection's messages until it closes.
    fn spawn_reader_task(
        mut read_half: SplitStream<DeepgramSocket>,
        result_tx: mpsc::Sender<SttEvent>,
        speaker: String,
        stop_flag: Arc<AtomicBool>,
        timeline: Arc<Mutex<AudioTimeline>>,
        connection_state: Arc<AtomicU8>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            connection_state.store(2, Ordering::SeqCst); // connected
            let mut turns = FluxTurns::new(&speaker);

            'read: while let Some(msg_result) = read_half.next().await {
                if stop_flag.load(Ordering::SeqCst) {
                    break;
                }

                match msg_result {
                    Ok(Message::Text(text)) => {
                        let events = {
                            let timeline = timeline.lock().unwrap_or_else(|e| e.into_inner());
                            Self::on_message(&text, &speaker, &mut turns, &timeline)
                        };
                        for event in events {
                            if result_tx.send(event).await.is_err() {
                                log::warn!("DeepgramSTT: Result channel closed");
                                break 'read;
                            }
                        }
                    }
                    Ok(Message::Close(_)) => {
                        log::info!("DeepgramSTT: WebSocket closed by server");
                        if !stop_flag.load(Ordering::SeqCst) {
                            connection_state.store(0, Ordering::SeqCst);
                        }
                        break;
                    }
                    Err(e) => {
                        log::error!("DeepgramSTT: WebSocket read error: {}", e);
                        if !stop_flag.load(Ordering::SeqCst) {
                            connection_state.store(3, Ordering::SeqCst);
                        }
                        break;
                    }
                    _ => {}
                }
            }

            // Flux sends no EndOfTurn for a turn cut off by CloseStream or a lost
            // connection: its latest text becomes the final. Not for a
            // connection already replaced, whose stop flag is set.
            if !stop_flag.load(Ordering::SeqCst) {
                if let Some(last) = turns.finish_open_turn() {
                    let _ = result_tx.send(last.into()).await;
                }
                let _ = result_tx.send(ProviderTurn::Cut.into()).await;
            }

            // The stream ended without Close or an error: still a lost connection.
            if !stop_flag.load(Ordering::SeqCst) && connection_state.load(Ordering::SeqCst) == 2 {
                connection_state.store(0, Ordering::SeqCst);
            }
            log::info!("DeepgramSTT: Reader task exiting");
        })
    }

    /// The task that sends the audio. Flux has no KeepAlive and finds turn ends in the
    /// audio itself, so gaps are filled with silence: Deepgram's clock keeps pace with
    /// real time, and the timeline knows about it.
    fn spawn_writer_task(
        mut write_half: SplitSink<DeepgramSocket, Message>,
        mut audio_rx: mpsc::Receiver<Vec<u8>>,
        stop_flag: Arc<AtomicBool>,
        app_handle: Option<tauri::AppHandle>,
        party: String,
        connection_state: Arc<AtomicU8>,
        timeline: Arc<Mutex<AudioTimeline>>,
    ) {
        tokio::spawn(async move {
            let mut gap_check = tokio::time::interval(flux::GAP_CHECK_INTERVAL);
            gap_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut last_sent = Instant::now();
            let mut silence_samples: usize = 0;
            let mut frames = flux::FrameBatcher::default();

            while !stop_flag.load(Ordering::SeqCst) {
                let (frame, silence) = tokio::select! {
                    audio = audio_rx.recv() => {
                        let Some(audio) = audio else {
                            // Audio channel closed: what is held, then CloseStream. No close
                            // frame: Deepgram sends its last results, then closes.
                            if let Some(last) = frames.take() {
                                let _ = write_half.send(Message::Binary(last.into())).await;
                            }
                            let close = serde_json::json!({"type": "CloseStream"}).to_string();
                            let _ = write_half.send(Message::Text(close.into())).await;
                            log::info!(
                                "DeepgramSTT: writer sent CloseStream ({}); {:.1} s of silence filled in gaps",
                                party, silence_samples as f64 / SAMPLE_RATE as f64
                            );
                            return;
                        };
                        let Some(frame) = frames.push(audio, Instant::now()) else { continue };
                        (frame, 0)
                    }
                    _ = gap_check.tick() => match frames.take_if_paused(Instant::now()) {
                        // Audio paused: what's held goes out first, then silence fills the gap.
                        Some(held) => (held, 0),
                        None => match flux::silence_samples_for(last_sent.elapsed()) {
                            0 => continue,
                            samples => (vec![0u8; samples * 2], samples),
                        },
                    },
                };
                if let Err(e) = write_half.send(Message::Binary(frame.into())).await {
                    log::error!("DeepgramSTT: WebSocket write error: {}", e);
                    if !stop_flag.load(Ordering::SeqCst) {
                        connection_state.store(3, Ordering::SeqCst);
                        Self::emit_status(&app_handle, &party, "error", Some(format!("Write error: {}", e)));
                    }
                    break;
                }
                if silence > 0 {
                    timeline.lock().unwrap_or_else(|e| e.into_inner()).sent(silence as u64, epoch_ms());
                    silence_samples += silence;
                }
                last_sent = Instant::now();
            }

            let _ = write_half.send(Message::Close(None)).await;
            log::info!("DeepgramSTT: Writer task exiting");
        });
    }
}

#[async_trait]
impl STTProvider for DeepgramSTT {
    fn provider_name(&self) -> &str {
        "Deepgram"
    }

    fn provider_type(&self) -> STTProviderType {
        STTProviderType::Deepgram
    }

    async fn start_stream(
        &mut self,
        result_tx: mpsc::Sender<SttEvent>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if self.is_streaming {
            return Err("Stream already active".into());
        }
        if let Some(task) = self.reconnect_task.take() {
            task.abort();
        }
        self.pending_audio.clear();
        self.pending_samples = 0;

        if self.api_key.is_empty() {
            return Err(crate::user_error::UserError::new("stt.keyMissing").with("provider", "Deepgram").into());
        }
        if self.paused {
            // Muted from the start: connect on the first unmute, not now.
            self.result_tx = Some(result_tx);
            log::info!("DeepgramSTT: muted at start ({}); it connects on unmute", self.party);
            Self::emit_status(&self.app_handle, &self.party, "paused", Some("Muted: not streaming to Deepgram".to_string()));
            return Ok(());
        }

        log::info!(
            "DeepgramSTT: Connecting to Deepgram {} (language: {})",
            self.config.model, self.language
        );

        let url = self.ws_url();

        // Emit connecting status
        self.connection_state.store(1, Ordering::SeqCst);
        Self::emit_status(&self.app_handle, &self.party, "connecting", None);

        // Connect with retry logic
        let mut retry_count = 0u32;
        let max_retries = 5;
        let ws_stream = loop {
            let told = Arc::clone(&self.vocabulary_notified);
            let on_dropped = || Self::emit_vocabulary_dropped(&self.app_handle, &self.party, &told);
            match Self::connect_with_keyterm_fallback(&self.api_key, &url, on_dropped).await {
                Ok(stream) => break stream,
                Err(e) => {
                    retry_count += 1;
                    if retry_count > max_retries {
                        self.connection_state.store(3, Ordering::SeqCst);
                        // The key refused, the rate limit or the connection that failed, as one coded message
                        let failure = Self::connect_failure(e.as_ref());
                        Self::emit_error(&self.app_handle, &self.party, &failure);
                        return Err(failure.into());
                    }

                    let backoff = Duration::from_secs(
                        (1u64 << (retry_count - 1)).min(30)
                    );
                    log::warn!(
                        "DeepgramSTT: Connection attempt {} failed: {}. Retrying in {:?}",
                        retry_count, e, backoff
                    );
                    Self::emit_status(
                        &self.app_handle,
                        &self.party,
                        "reconnecting",
                        Some(format!("Retry {} of {}", retry_count, max_retries)),
                    );
                    tokio::time::sleep(backoff).await;
                }
            }
        };

        self.install_session(ws_stream, result_tx);
        log::info!("DeepgramSTT: Stream started");
        Ok(())
    }

    async fn feed_audio(
        &mut self,
        chunk: AudioChunk,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        // Muted: no stream is open (the audio loop doesn't feed a muted party anyway).
        if self.paused || chunk.pcm_data.is_empty() {
            return Ok(());
        }

        // The connection died under us (server close, read or write error).
        if self.is_streaming && matches!(self.connection_state.load(Ordering::SeqCst), 0 | 3) {
            self.mark_disconnected();
        }

        // Offline: keep the audio and reconnect in the background, never blocking
        // the shared audio loop (the other party and the recording run on it too).
        if !self.is_streaming {
            if self.result_tx.is_none() {
                return Ok(());
            }
            self.buffer_pending(chunk);
            self.drive_reconnect();
            if self.is_streaming {
                self.flush_pending_nonblocking();
            }
            return Ok(());
        }

        // Earlier audio still waits to be sent: keep the order.
        if !self.pending_audio.is_empty() {
            self.buffer_pending(chunk);
            self.flush_pending_nonblocking();
            // The writer stopped taking audio (half-open socket): reconnect.
            if self.pending_samples > STALLED_AUDIO_SAMPLES {
                log::warn!("DeepgramSTT: writer stalled for 5 s of audio ({}), reconnecting", self.party);
                self.mark_disconnected();
            }
            return Ok(());
        }

        if let Err(chunk) = self.try_send_chunk(chunk) {
            self.buffer_pending(chunk);
        }
        Ok(())
    }

    async fn stop_stream(&mut self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if let Some(task) = self.reconnect_task.take() {
            task.abort();
        }
        self.resuming_since = None;
        if !self.is_streaming {
            // Muted just before the stop: the closed stream still
            // delivers its last turn (its task ends within FINAL_RESULTS_WAIT).
            if let Some(closing) = self.closing_reader.take() {
                let _ = closing.await;
            }
            // Offline at the end: no reconnect after the meeting stopped.
            self.pending_audio.clear();
            self.pending_samples = 0;
            self.result_tx = None;
            self.connection_state.store(0, Ordering::SeqCst);
            Self::emit_status(&self.app_handle, &self.party, "disconnected", None);
            return Ok(());
        }

        log::info!("DeepgramSTT: Stopping stream");

        // Audio still buffered (writer was busy) goes out before CloseStream.
        self.flush_pending_before_close().await;

        // Dropping the audio sender makes the writer send CloseStream; Deepgram
        // then sends the results for the last audio and closes. Wait for them.
        self.audio_tx = None;
        if let Some(reader) = self.reader_task.take() {
            if tokio::time::timeout(FINAL_RESULTS_WAIT, reader).await.is_err() {
                log::warn!("DeepgramSTT: no close from Deepgram within {:?}; last results may be missing", FINAL_RESULTS_WAIT);
            }
        }

        self.stop_flag.store(true, Ordering::SeqCst);
        self.result_tx = None;
        self.is_streaming = false;
        self.connection_state.store(0, Ordering::SeqCst);

        Self::emit_status(&self.app_handle, &self.party, "disconnected", None);

        log::info!("DeepgramSTT: Stream stopped");
        Ok(())
    }

    async fn test_connection(&self) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        if self.api_key.is_empty() {
            return Err(crate::user_error::UserError::new("stt.keyMissing").with("provider", "Deepgram").into());
        }

        log::info!("DeepgramSTT: Testing connection...");

        // Test by making a simple HTTP request to the Deepgram API
        let client = crate::net::client();
        let response = client
            .get("https://api.deepgram.com/v2/projects")
            .header("Authorization", format!("Token {}", self.api_key))
            .timeout(Duration::from_secs(10))
            .send()
            .await?;

        let status = response.status();
        if status.is_success() {
            log::info!("DeepgramSTT: Connection test passed");
            Ok(true)
        } else if status.as_u16() == 401 {
            Err(crate::user_error::UserError::new("stt.keyRejected").with("provider", "Deepgram").into())
        } else if status.as_u16() == 429 {
            Err(crate::user_error::UserError::new("stt.rateLimited").with("provider", "Deepgram").into())
        } else {
            log::warn!(
                "DeepgramSTT: Connection test failed with status {}",
                status
            );
            Err(crate::user_error::UserError::because("stt.connectionTestFailed", format!("HTTP {}", status)).into())
        }
    }

    fn set_language(&mut self, language: &str) {
        self.language = language.to_string();
    }

    fn set_muted(&mut self, muted: bool) {
        // An open stream gets silence, which is billed.
        if muted == self.paused {
            return;
        }
        if muted {
            self.pause();
        } else {
            self.resume();
        }
    }
}

impl DeepgramSTT {
    /// Start reader/writer tasks for a connected socket.
    fn install_session(&mut self, ws_stream: DeepgramSocket, result_tx: mpsc::Sender<SttEvent>) {
        log::info!("DeepgramSTT: WebSocket connected");
        Self::emit_status(&self.app_handle, &self.party, "connected", None);

        let (write_half, read_half) = ws_stream.split();

        // Deepgram's clock starts at zero on every connection.
        self.timeline = Arc::new(Mutex::new(AudioTimeline::new()));
        // Cancel any tasks from a previous connection before starting a new one.
        // The reader/writer tasks each capture their own Arc clone of `stop_flag`,
        // so replacing it guarantees a stale connection can no longer push results
        // into this channel — otherwise an auto-reconnect can leave two readers
        // alive and every final line gets duplicated (and keeps multiplying).
        self.stop_flag.store(true, Ordering::SeqCst);
        self.stop_flag = Arc::new(AtomicBool::new(false));

        // Create audio data channel
        let (audio_tx, audio_rx) = mpsc::channel::<Vec<u8>>(512);
        self.audio_tx = Some(audio_tx);
        self.result_tx = Some(result_tx.clone());

        self.reader_task = Some(Self::spawn_reader_task(
            read_half,
            result_tx,
            self.party.clone(),
            Arc::clone(&self.stop_flag),
            Arc::clone(&self.timeline),
            Arc::clone(&self.connection_state),
        ));

        Self::spawn_writer_task(
            write_half,
            audio_rx,
            Arc::clone(&self.stop_flag),
            self.app_handle.clone(),
            self.party.clone(),
            Arc::clone(&self.connection_state),
            Arc::clone(&self.timeline),
        );

        self.is_streaming = true;
        self.reconnect_attempt = 0;
        self.next_reconnect_at = None;
    }

    /// The connection is gone: stop its tasks and reconnect from feed_audio.
    fn mark_disconnected(&mut self) {
        if !self.is_streaming {
            return;
        }
        log::warn!("DeepgramSTT: connection lost ({}), reconnecting in the background", self.party);
        self.is_streaming = false;
        self.stop_flag.store(true, Ordering::SeqCst);
        self.audio_tx = None;
        self.reader_task = None;
        self.connection_state.store(0, Ordering::SeqCst);
        self.reconnect_attempt = 0;
        self.next_reconnect_at = None;
        Self::emit_status(&self.app_handle, &self.party, "reconnecting", Some("Connection lost — reconnecting".to_string()));
    }

    /// Muted: close the stream so nothing is sent or billed. The closed
    /// stream still delivers the turn in progress, and nothing reconnects
    /// until unmute.
    fn pause(&mut self) {
        self.paused = true;
        self.resuming_since = None;
        if let Some(task) = self.reconnect_task.take() {
            task.abort();
        }
        self.reconnect_attempt = 0;
        self.next_reconnect_at = None;
        if self.is_streaming {
            // Audio captured before the mute goes out first.
            self.flush_pending_nonblocking();
            // Dropping the audio sender makes the writer send CloseStream. The
            // old tasks keep their own stop flag and connection state: they
            // finish the last turn, and can't cut short or mark as lost the
            // stream an unmute opens.
            self.audio_tx = None;
            self.stop_flag = Arc::new(AtomicBool::new(false));
            self.connection_state = Arc::new(AtomicU8::new(0));
            if let Some(mut reader) = self.reader_task.take() {
                self.closing_reader = Some(tokio::spawn(async move {
                    if tokio::time::timeout(FINAL_RESULTS_WAIT, &mut reader).await.is_err() {
                        reader.abort();
                    }
                }));
            }
            self.is_streaming = false;
            log::info!("DeepgramSTT: paused ({}): stream closed while muted", self.party);
        } else {
            log::info!("DeepgramSTT: paused ({}) while not connected", self.party);
        }
        self.pending_audio.clear();
        self.pending_samples = 0;
        Self::emit_status(&self.app_handle, &self.party, "paused", Some("Muted: not streaming to Deepgram".to_string()));
    }

    /// Unmuted: reconnect right away. Audio fed until the stream is
    /// ready is kept and replayed first, so the first words aren't lost.
    fn resume(&mut self) {
        self.paused = false;
        // Not started yet, or already stopped.
        if self.result_tx.is_none() || self.is_streaming {
            return;
        }
        self.resuming_since = Some(Instant::now());
        self.reconnect_attempt = 0;
        self.next_reconnect_at = None;
        self.drive_reconnect();
    }

    /// Advance the background reconnect without waiting: pick up a finished
    /// attempt, or start the next one when its backoff has passed.
    fn drive_reconnect(&mut self) {
        let Some(result_tx) = self.result_tx.clone() else { return };
        if let Some(task) = self.reconnect_task.as_ref() {
            if !task.is_finished() {
                return;
            }
            // Unconstrained: with the task's coop budget used up, polling a
            // finished JoinHandle can still return Pending (and drop the socket).
            let outcome = self.reconnect_task.take().and_then(|t| tokio::task::unconstrained(t).now_or_never());
            let failed = match outcome {
                Some(Ok(Ok((_, connected_at)))) if connected_at.elapsed() > flux::UNUSED_CONNECTION_MAX => {
                    // No audio came for a while (idle loopback), so Deepgram
                    // may have closed it: connect again now.
                    log::info!("DeepgramSTT: connection unused for {} s ({}), connecting again",
                        connected_at.elapsed().as_secs(), self.party);
                    false
                }
                Some(Ok(Ok((ws, _)))) => {
                    if let Some(since) = self.resuming_since.take() {
                        log::info!("DeepgramSTT: resumed ({}): connected {} ms after unmute, replaying {} ms of audio",
                            self.party, since.elapsed().as_millis(), self.pending_samples as u64 * 1000 / SAMPLE_RATE);
                    } else {
                        log::info!("DeepgramSTT: reconnected ({}) after {} attempt(s)", self.party, self.reconnect_attempt + 1);
                    }
                    self.install_session(ws, result_tx);
                    return;
                }
                Some(Ok(Err(e))) => {
                    log::warn!("DeepgramSTT: reconnect failed: {}", e);
                    true
                }
                other => {
                    log::warn!("DeepgramSTT: reconnect task ended: {:?}", other.map(|r| r.map(|_| ())));
                    true
                }
            };
            if failed {
                self.reconnect_attempt += 1;
                let wait = reconnect_backoff(self.reconnect_attempt);
                self.next_reconnect_at = Some(Instant::now() + wait);
                self.connection_state.store(3, Ordering::SeqCst);
                Self::emit_status(&self.app_handle, &self.party, "reconnecting",
                    Some(format!("Reconnect attempt {} failed, retrying in {} s", self.reconnect_attempt, wait.as_secs())));
                return;
            }
        }
        if self.next_reconnect_at.is_some_and(|at| Instant::now() < at) {
            return;
        }
        let (key, url) = (self.api_key.clone(), self.ws_url());
        let (handle, party, told) = (self.app_handle.clone(), self.party.clone(), Arc::clone(&self.vocabulary_notified));
        self.connection_state.store(1, Ordering::SeqCst);
        self.reconnect_task = Some(tokio::spawn(async move {
            let on_dropped = || Self::emit_vocabulary_dropped(&handle, &party, &told);
            match tokio::time::timeout(Duration::from_secs(10), Self::connect_with_keyterm_fallback(&key, &url, on_dropped)).await {
                Ok(Ok(ws)) => Ok((ws, Instant::now())),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err("connect timed out after 10 s".to_string()),
            }
        }));
    }

    /// Keep a chunk for later; the oldest audio goes first when 30 s are exceeded.
    fn buffer_pending(&mut self, chunk: AudioChunk) {
        self.pending_samples += chunk.pcm_data.len();
        self.pending_audio.push_back(chunk);
        while self.pending_samples > PENDING_AUDIO_MAX_SAMPLES {
            match self.pending_audio.pop_front() {
                Some(old) => self.pending_samples -= old.pcm_data.len(),
                None => break,
            }
        }
    }

    /// At stop: send the buffered audio, waiting for the writer at most 2 s in total.
    async fn flush_pending_before_close(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while let Some(chunk) = self.pending_audio.pop_front() {
            self.pending_samples -= chunk.pcm_data.len();
            let Some(tx) = self.audio_tx.clone() else { break };
            let left = deadline.saturating_duration_since(Instant::now());
            let samples = chunk.pcm_data.len() as u64;
            let sent = tokio::time::timeout(left, tx.send(Self::pcm_to_bytes(&chunk.pcm_data))).await;
            if !matches!(sent, Ok(Ok(()))) {
                log::warn!("DeepgramSTT: {} buffered chunk(s) not sent at stop", self.pending_audio.len() + 1);
                break;
            }
            self.timeline.lock().unwrap_or_else(|e| e.into_inner()).sent(samples, chunk.timestamp_ms);
        }
        self.pending_audio.clear();
        self.pending_samples = 0;
    }

    /// Send buffered audio as far as the writer channel takes it, without waiting.
    fn flush_pending_nonblocking(&mut self) {
        while let Some(chunk) = self.pending_audio.pop_front() {
            let samples = chunk.pcm_data.len();
            match self.try_send_chunk(chunk) {
                Ok(()) => self.pending_samples -= samples,
                Err(chunk) => {
                    self.pending_audio.push_front(chunk);
                    break;
                }
            }
        }
    }

    /// Queue one chunk for the writer. The timeline dates it by its own capture
    /// time (replayed audio arrives late but keeps its time).
    /// Gives the chunk back if it could not be queued.
    fn try_send_chunk(&mut self, chunk: AudioChunk) -> Result<(), AudioChunk> {
        let Some(tx) = self.audio_tx.as_ref() else { return Err(chunk) };
        match tx.try_send(Self::pcm_to_bytes(&chunk.pcm_data)) {
            Ok(()) => {
                self.timeline
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .sent(chunk.pcm_data.len() as u64, chunk.timestamp_ms);
                Ok(())
            }
            Err(mpsc::error::TrySendError::Full(_)) => Err(chunk),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                self.mark_disconnected();
                Err(chunk)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stt::provider::ReceiveTranscripts;

    /// A saved config, whole (v3.1.0, v3.3.0) or partial, parses: a missing field takes its default.
    /// The same values the frontend loads (src/contracts/vectors/deepgram_config_saved.json).
    #[test]
    fn saved_configs_parse_whole_or_partial() {
        let path = crate::contract::fixtures_dir().join("..").join("vectors").join("deepgram_config_saved.json");
        let vectors: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("vectors")).unwrap();
        let cases = vectors["cases"].as_array().unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let config: DeepgramConfig = serde_json::from_value(case["saved"].clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
            let expect = &case["expect"];
            assert_eq!(config.model, expect["model"].as_str().unwrap(), "{name}: model");
            assert_eq!(config.numerals, expect["numerals"].as_bool().unwrap(), "{name}: numerals");
            let keyterms: Vec<&str> = expect["keyterms"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
            assert_eq!(config.keyterms, keyterms, "{name}: keyterms");
        }
    }

    #[test]
    fn keyterms_are_percent_encoded_so_no_term_breaks_the_url() {
        assert_eq!(encode_query_value("turn detection"), "turn%20detection");
        assert_eq!(encode_query_value("C#"), "C%23");
        assert_eq!(encode_query_value("Q&A=1+2?"), "Q%26A%3D1%2B2%3F");
        assert_eq!(encode_query_value("Müller"), "M%C3%BCller");
        assert_eq!(encode_query_value("NexQ-1.0_x~"), "NexQ-1.0_x~");
    }

    #[test]
    fn the_listen_url_carries_every_keyterm_encoded() {
        let mut p = DeepgramSTT::new();
        p.set_config(DeepgramConfig { keyterms: vec!["C#".into(), "Acme Corp".into()], ..DeepgramConfig::default() });
        let url = p.ws_url();
        assert!(url.contains("keyterm=C%23"), "{url}");
        assert!(url.contains("keyterm=Acme%20Corp"), "{url}");
        assert!(!url.contains('#'));
    }

    #[test]
    fn a_long_keyterm_list_is_cut_to_deepgrams_budget_in_the_url() {
        let mut p = DeepgramSTT::new();
        let terms: Vec<String> = (0..100).map(|i| format!("{i:02}-{}", "x".repeat(60))).collect();
        p.set_config(DeepgramConfig { keyterms: terms, ..DeepgramConfig::default() });
        let url = p.ws_url();
        let n = url.matches("keyterm=").count();
        assert!(n > 0 && n < 100, "{n}");
        assert!(url.len() < 6000, "{}", url.len());
    }

    #[test]
    fn only_a_400_or_414_handshake_refusal_drops_the_keyterms() {
        use tokio_tungstenite::tungstenite::{http::Response, Error as WsError};
        let refused = |code: u16| WsError::Http(Box::new(Response::builder().status(code).body(None).unwrap()));
        assert!(is_keyterm_rejection(&refused(400)));
        assert!(is_keyterm_rejection(&refused(414)));
        assert!(!is_keyterm_rejection(&refused(401)));
        assert!(!is_keyterm_rejection(&refused(429)));
        assert!(!is_keyterm_rejection(&WsError::ConnectionClosed));
        let url = "wss://api.deepgram.com/v2/listen?model=m&keyterm=a%20b&language=en&keyterm=c";
        assert_eq!(strip_keyterms(url), "wss://api.deepgram.com/v2/listen?model=m&language=en");
        assert_eq!(strip_keyterms("wss://h/x?keyterm=a"), "wss://h/x");
        assert_eq!(strip_keyterms("wss://h/x"), "wss://h/x");
    }

    /// A local Deepgram that refuses (400) any handshake whose URL carries keyterms and accepts the rest.
    #[allow(clippy::result_large_err)] // the handshake callback's error type is tungstenite's
    async fn serve_refusing_keyterms() -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let callback = |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                                resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                    if req.uri().to_string().contains("keyterm=") {
                        let refusal = tokio_tungstenite::tungstenite::http::Response::builder().status(400).body(None).unwrap();
                        return Err(refusal);
                    }
                    Ok(resp)
                };
                if let Ok(ws) = tokio_tungstenite::accept_hdr_async(socket, callback).await {
                    tokio::spawn(async move {
                        let mut ws = ws;
                        while ws.next().await.is_some() {}
                    });
                }
            }
        });
        (address, server)
    }

    /// A 400 on keyterms retries without them and says so.
    #[tokio::test]
    async fn a_stream_retries_without_keyterms_on_a_400_and_reports_it() {
        let (address, server) = serve_refusing_keyterms().await;
        let url = format!("ws://{address}/v2/listen?model=m");
        for (keyterms, dropped) in [("&keyterm=a&keyterm=b", true), ("", false)] {
            let told = std::cell::Cell::new(false);
            let ws = DeepgramSTT::connect_with_keyterm_fallback("key", &format!("{url}{keyterms}"), || told.set(true)).await;
            assert!(ws.is_ok(), "{keyterms}: {:?}", ws.err());
            assert_eq!(told.get(), dropped, "{keyterms}");
        }
        server.abort();
    }

    #[test]
    fn the_vocabulary_notice_is_sent_once_per_stream() {
        let told = AtomicBool::new(false);
        // No app handle in a test: it must still mark itself told, and a second call is a no-op.
        DeepgramSTT::emit_vocabulary_dropped(&None, "You", &told);
        assert!(told.load(Ordering::SeqCst));
        DeepgramSTT::emit_vocabulary_dropped(&None, "You", &told);
    }

    /// 0.1 s of 16 kHz audio.
    const CHUNK: u64 = 1_600;

    #[test]
    fn the_timeline_maps_deepgrams_clock_across_a_gap() {
        let t0 = 1_800_000_000_000;
        let mut tl = AudioTimeline::new();
        assert_eq!(tl.epoch_at(0), None, "nothing was sent");
        // 3 s of speech captured from t0, then nothing for 97 s.
        for i in 1..=30 {
            tl.sent(CHUNK, t0 + i * 100);
        }
        tl.sent(CHUNK, t0 + 100_100);
        assert_eq!(tl.epoch_at(1_500), Some(t0 + 1_500));
        assert_eq!(tl.epoch_at(3_050), Some(t0 + 100_050));
    }

    /// 30 s replayed in 10 ms chunks after a reconnect, with one pause left out.
    #[test]
    fn replayed_audio_keeps_its_capture_times() {
        let t0 = 1_800_000_000_000;
        let mut tl = AudioTimeline::new();
        // 15 s of speech, a 2 s pause (not buffered), then 15 s more.
        for i in 1..=1_500 {
            tl.sent(160, t0 + i * 10);
        }
        for i in 1..=1_500 {
            tl.sent(160, t0 + 17_000 + i * 10);
        }
        assert_eq!(tl.resumes.len(), 2, "one resume point per contiguous run");
        assert_eq!(tl.epoch_at(0), Some(t0), "the start of the replay keeps its time");
        assert_eq!(tl.epoch_at(14_000), Some(t0 + 14_000));
        assert_eq!(tl.epoch_at(16_000), Some(t0 + 18_000), "after the pause");
    }

    fn chunk(value: i16, ts: u64) -> AudioChunk {
        AudioChunk { pcm_data: vec![value; 1600], source: crate::audio::AudioSource::System, timestamp_ms: ts, is_speech: true }
    }

    /// The server dropped the session. The provider must
    /// reconnect in the background, never block the shared audio loop, keep the
    /// result channel and replay the audio captured while offline.
    #[tokio::test]
    async fn reconnects_after_server_drop_and_replays_buffered_audio() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (got_tx, mut got_rx) = mpsc::channel::<Vec<u8>>(1024);
        let server = tokio::spawn(async move {
            // Session 1: accept, read one audio frame, then drop the transport.
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            loop {
                if let Some(Ok(Message::Binary(_))) = ws.next().await { break; }
            }
            drop(ws);
            // Session 2: forward audio frames, and send one final result.
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            let mut answered = false;
            while let Some(Ok(message)) = ws.next().await {
                if let Message::Binary(bytes) = message {
                    if !answered {
                        answered = true;
                        let _ = ws.send(Message::Text(flux_event("EndOfTurn", "hello").into())).await;
                    }
                    if got_tx.send(bytes.to_vec()).await.is_err() { return; }
                }
            }
        });
        let mut provider = DeepgramSTT::with_api_key("test");
        provider.url_override = Some(format!("ws://{address}/v2/listen"));
        let (result_tx, mut result_rx) = mpsc::channel(8);
        provider.start_stream(result_tx).await.unwrap();

        let started = Instant::now();
        let mut value: i16 = 100;
        let mut replayed = Vec::new();
        while started.elapsed() < Duration::from_secs(10) {
            let t = Instant::now();
            provider.feed_audio(chunk(value, 1_000 + value as u64 * 100)).await.unwrap();
            assert!(t.elapsed() < Duration::from_millis(200), "feed_audio blocked the audio loop");
            value += 1;
            tokio::time::sleep(Duration::from_millis(50)).await;
            while let Ok(frame) = got_rx.try_recv() {
                replayed.push(i16::from_le_bytes([frame[0], frame[1]]));
            }
            if replayed.len() > 5 { break; }
        }
        assert!(provider.is_streaming, "stream did not come back");
        assert!(!replayed.is_empty(), "no audio reached the new session");
        assert!(replayed[0] < value - 2, "offline audio was not replayed: first={} latest={}", replayed[0], value);
        let result = tokio::time::timeout(Duration::from_secs(2), result_rx.recv_transcript()).await;
        let Ok(Some(result)) = result else { panic!("results after reconnect must reach the same channel") };
        // The result covers the first replayed chunk: it keeps that chunk's capture
        // time (chunk start = its timestamp_ms minus 100 ms), not the reconnect time.
        assert_eq!(result.timestamp_ms, 900 + replayed[0] as u64 * 100, "replayed audio lost its capture time");
        provider.stop_stream().await.ok();
        server.abort();
    }

    /// The last words of a meeting: Deepgram answers CloseStream with the final
    /// results and then closes. stop_stream must wait for them.
    #[tokio::test]
    async fn stop_waits_for_results_sent_after_close_stream() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            while let Some(Ok(message)) = ws.next().await {
                if let Message::Text(text) = message {
                    if text.contains("CloseStream") {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        let _ = ws.send(Message::Text(flux_event("EndOfTurn", "last words").into())).await;
                        let _ = ws.close(None).await;
                        break;
                    }
                }
            }
        });
        let mut provider = DeepgramSTT::with_api_key("test");
        provider.url_override = Some(format!("ws://{address}/v2/listen"));
        let (result_tx, mut result_rx) = mpsc::channel(8);
        provider.start_stream(result_tx).await.unwrap();
        provider.feed_audio(chunk(500, 2_000)).await.unwrap();
        provider.stop_stream().await.unwrap();
        let last = result_rx.try_transcript();
        assert!(last.is_ok(), "the result sent after CloseStream was lost");
        server.abort();
    }

    /// A replaced session failing late must not tear down the new one.
    #[tokio::test]
    async fn a_stale_session_cannot_mark_the_new_one_lost() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (drop_first_tx, drop_first_rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            let (s1, _) = listener.accept().await.unwrap();
            let ws1 = tokio_tungstenite::accept_async(s1).await.unwrap();
            let (s2, _) = listener.accept().await.unwrap();
            let mut ws2 = tokio_tungstenite::accept_async(s2).await.unwrap();
            let _ = drop_first_rx.await;
            drop(ws1); // the old session dies after the new one is installed
            while let Some(Ok(_)) = ws2.next().await {}
        });
        let mut provider = DeepgramSTT::with_api_key("test");
        provider.url_override = Some(format!("ws://{address}/v2/listen"));
        let (result_tx, _result_rx) = mpsc::channel(8);
        provider.start_stream(result_tx.clone()).await.unwrap();
        let ws2 = DeepgramSTT::connect("test", &provider.ws_url()).await.unwrap();
        provider.install_session(ws2, result_tx);
        drop_first_tx.send(()).unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        provider.feed_audio(chunk(7, 1)).await.unwrap();
        assert!(provider.is_streaming, "the healthy new session was torn down");
        assert_eq!(provider.connection_state.load(Ordering::SeqCst), 2);
        server.abort();
    }

    /// A writer that stops taking audio while "connected" leads to a reconnect.
    #[tokio::test]
    async fn a_stalled_writer_triggers_a_reconnect() {
        let mut provider = DeepgramSTT::new();
        let (audio_tx, _audio_rx) = mpsc::channel::<Vec<u8>>(2); // never drained
        provider.audio_tx = Some(audio_tx);
        provider.is_streaming = true;
        provider.result_tx = Some(mpsc::channel(1).0);
        provider.connection_state.store(2, Ordering::SeqCst);
        provider.api_key = "test".into();
        provider.url_override = Some("ws://127.0.0.1:9/v2/listen".into());
        for i in 0..60 { provider.feed_audio(chunk(5, i)).await.unwrap(); } // 6 s
        assert!(!provider.is_streaming, "stalled writer was not detected");
        assert!(!provider.pending_audio.is_empty(), "audio kept for replay");
        provider.stop_stream().await.unwrap();
    }

    /// Audio buffered at End is sent before CloseStream.
    #[tokio::test]
    async fn stop_sends_buffered_audio_first() {
        let mut provider = DeepgramSTT::new();
        let (audio_tx, mut audio_rx) = mpsc::channel::<Vec<u8>>(16);
        provider.audio_tx = Some(audio_tx);
        provider.is_streaming = true;
        provider.result_tx = Some(mpsc::channel(1).0);
        for i in 0..3 { provider.buffer_pending(chunk(20 + i, i as u64)); }
        provider.stop_stream().await.unwrap();
        let mut got = 0;
        while audio_rx.try_recv().is_ok() { got += 1; }
        assert_eq!(got, 3);
        assert!(provider.pending_audio.is_empty());
    }

    #[test]
    fn backoff_keeps_trying_every_15_seconds() {
        assert_eq!(reconnect_backoff(1), Duration::from_secs(1));
        assert_eq!(reconnect_backoff(4), Duration::from_secs(8));
        assert_eq!(reconnect_backoff(5), Duration::from_secs(15));
        assert_eq!(reconnect_backoff(50), Duration::from_secs(15));
    }

    #[test]
    fn offline_buffer_keeps_the_newest_30_seconds() {
        let mut provider = DeepgramSTT::new();
        for i in 0..400 { provider.buffer_pending(chunk(1, i)); }
        assert!(provider.pending_samples <= PENDING_AUDIO_MAX_SAMPLES);
        assert_eq!(provider.pending_audio.back().unwrap().timestamp_ms, 399, "newest audio must be kept");
    }

    #[tokio::test]
    async fn a_full_writer_channel_never_blocks_and_keeps_order() {
        let mut provider = DeepgramSTT::new();
        let (audio_tx, mut audio_rx) = mpsc::channel::<Vec<u8>>(2);
        provider.audio_tx = Some(audio_tx);
        provider.is_streaming = true;
        provider.result_tx = Some(mpsc::channel(1).0);
        provider.connection_state.store(2, Ordering::SeqCst);
        let t = Instant::now();
        for i in 0..5 { provider.feed_audio(chunk(10 + i, i as u64)).await.unwrap(); }
        assert!(t.elapsed() < Duration::from_millis(50));
        assert_eq!(provider.pending_audio.len(), 3, "leftovers stay buffered in order");
        audio_rx.recv().await.unwrap();
        audio_rx.recv().await.unwrap();
        provider.feed_audio(chunk(99, 99)).await.unwrap(); // new audio queues behind leftovers
        assert_eq!(provider.pending_audio.back().unwrap().timestamp_ms, 99);
        assert_eq!(provider.pending_audio.front().unwrap().timestamp_ms, 4);
    }

    fn flux_provider(address: std::net::SocketAddr) -> DeepgramSTT {
        let mut provider = DeepgramSTT::with_api_key("test");
        provider.config = DeepgramConfig { model: "flux-general-en".into(), ..DeepgramConfig::default() };
        provider.url_override = Some(format!("ws://{address}/v2/listen"));
        provider
    }

    /// Flux has no KeepAlive and needs audio to find a turn's end: while no
    /// audio is fed (idle loopback), silence goes out at about real-time pace.
    #[tokio::test]
    // The handshake callback's Err type (ErrorResponse) is fixed by tokio-tungstenite.
    #[allow(clippy::result_large_err)]
    async fn flux_fills_gaps_with_silence_and_sends_no_keepalive() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (frames_tx, mut frames_rx) = mpsc::channel::<Message>(1024);
        let (uri_tx, uri_rx) = tokio::sync::oneshot::channel::<String>();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut uri_tx = Some(uri_tx);
            let callback = |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                            resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                if let Some(tx) = uri_tx.take() {
                    let _ = tx.send(req.uri().to_string());
                }
                Ok(resp)
            };
            let mut ws = tokio_tungstenite::accept_hdr_async(socket, callback).await.unwrap();
            while let Some(Ok(message)) = ws.next().await {
                if frames_tx.send(message).await.is_err() { return; }
            }
        });

        let mut provider = flux_provider(address);
        let (result_tx, _result_rx) = mpsc::channel(8);
        provider.start_stream(result_tx).await.unwrap();
        let uri = uri_rx.await.unwrap();
        assert!(uri.starts_with("/v2/listen?model=flux-general-en"), "unexpected URL {uri}");
        // Digital silence from capture isn't held back on Flux either.
        provider.feed_audio(chunk(0, 1_000)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1_200)).await;

        let (mut samples, mut texts) = (0usize, Vec::new());
        while let Ok(message) = frames_rx.try_recv() {
            match message {
                Message::Binary(bytes) => samples += bytes.len() / 2,
                Message::Text(text) => texts.push(text.to_string()),
                _ => {}
            }
        }
        assert!(texts.is_empty(), "Flux got text frames (KeepAlive?): {texts:?}");
        // 0.1 s fed, then ~1.1 s of gap filled (the first 150 ms of a gap stay empty).
        assert!((12_000..=22_000).contains(&samples), "{samples} samples in 1.2 s");
        provider.stop_stream().await.ok();
        server.abort();
    }

    /// Capture delivers 10 ms chunks, and Deepgram strongly recommends 80 ms
    /// frames for Flux. Audio left over goes out when it pauses or the stream closes.
    #[tokio::test]
    async fn flux_gets_capture_audio_in_80_ms_frames() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (frames_tx, mut frames_rx) = mpsc::channel::<Message>(1024);
        tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            while let Some(Ok(message)) = ws.next().await {
                if frames_tx.send(message).await.is_err() { return; }
            }
        });
        let ten_ms = |value: i16| AudioChunk {
            pcm_data: vec![value; 160],
            source: crate::audio::AudioSource::Mic,
            timestamp_ms: 1_000,
            is_speech: true,
        };

        let mut provider = flux_provider(address);
        let (result_tx, _result_rx) = mpsc::channel(8);
        provider.start_stream(result_tx).await.unwrap();
        // 16 chunks: two whole frames. 3 more: a partial frame, sent once audio pauses.
        for _ in 0..19 {
            provider.feed_audio(ten_ms(500)).await.unwrap();
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        let spoken = |frames: &mut mpsc::Receiver<Message>| -> Vec<usize> {
            std::iter::from_fn(|| frames.try_recv().ok())
                .filter_map(|m| match m {
                    Message::Binary(bytes) if bytes.iter().any(|b| *b != 0) => Some(bytes.len()),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(spoken(&mut frames_rx), vec![2560, 2560, 960]);

        // Audio held when the stream closes still goes out, before CloseStream.
        for _ in 0..3 {
            provider.feed_audio(ten_ms(500)).await.unwrap();
        }
        provider.set_muted(true);
        let mut sent = Vec::new();
        while !sent.iter().any(|m| matches!(m, Message::Text(t) if t.contains("CloseStream"))) {
            sent.push(tokio::time::timeout(Duration::from_secs(2), frames_rx.recv()).await.unwrap().unwrap());
        }
        let held = sent.iter().position(|m| matches!(m, Message::Binary(b) if b.len() == 960 && b.iter().any(|x| *x != 0)));
        let close = sent.iter().position(|m| matches!(m, Message::Text(_)));
        assert!(held.is_some() && held < close, "the held audio wasn't sent before CloseStream");
        provider.stop_stream().await.unwrap();
    }

    /// Turn events come through with their signals, and on stop the turn
    /// still open (Flux sends no EndOfTurn after CloseStream) becomes a final.
    #[tokio::test]
    async fn flux_turns_are_reported_and_stop_keeps_the_open_turn() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let turn_info = |event: &str, transcript: &str| {
            serde_json::json!({
                "type": "TurnInfo", "request_id": "r", "sequence_id": 1, "event": event, "turn_index": 0,
                "audio_window_start": 0.0, "audio_window_end": 1.0, "transcript": transcript,
                "words": [{"word": "w", "start": 0.0, "end": 0.6, "confidence": 0.95}],
                "end_of_turn_confidence": 0.5,
            })
            .to_string()
        };
        let messages = vec![
            serde_json::json!({"type": "Connected", "request_id": "r", "sequence_id": 0}).to_string(),
            turn_info("EagerEndOfTurn", "What now?"),
            turn_info("EndOfTurn", "What now?"),
            turn_info("Update", "And then"),
        ];
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            for m in messages {
                ws.send(Message::Text(m.into())).await.unwrap();
            }
            // Close once the client asks to: like Flux, without an EndOfTurn.
            while let Some(Ok(message)) = ws.next().await {
                if let Message::Text(text) = message {
                    if text.contains("CloseStream") {
                        let _ = ws.close(None).await;
                        return;
                    }
                }
            }
        });

        let mut provider = flux_provider(address);
        let (result_tx, mut result_rx) = mpsc::channel(8);
        provider.start_stream(result_tx).await.unwrap();
        provider.feed_audio(chunk(500, 2_000)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        provider.stop_stream().await.unwrap();

        let got: Vec<String> = std::iter::from_fn(|| result_rx.try_recv().ok())
            .map(|event| match event {
                SttEvent::Transcript(r) => format!("{} final={}", r.text, r.is_final),
                SttEvent::Turn(ProviderTurn::EagerEnd { .. }) => "eager end".into(),
                SttEvent::Turn(ProviderTurn::Ended { .. }) => "ended".into(),
                SttEvent::Turn(ProviderTurn::Updated { .. }) => "updated".into(),
                SttEvent::Turn(ProviderTurn::Cut) => "cut".into(),
                SttEvent::Turn(other) => format!("{other:?}"),
            })
            .collect();
        // Each report goes out before the result of the same message.
        assert_eq!(got, [
            "eager end", "What now? final=false",
            "ended", "What now? final=true",
            "updated", "And then final=false",
            "And then final=true", "cut",
        ]);
        server.abort();
    }

    /// A TurnInfo message as Flux sends it.
    fn flux_event(event: &str, transcript: &str) -> String {
        serde_json::json!({
            "type": "TurnInfo", "request_id": "r", "sequence_id": 1, "event": event, "turn_index": 0,
            "audio_window_start": 0.0, "audio_window_end": 1.0, "transcript": transcript,
            "words": [{"word": "w", "start": 0.0, "end": 0.6, "confidence": 0.95}],
            "end_of_turn_confidence": 0.5,
        })
        .to_string()
    }

    /// How the local stand-in for Flux behaves in each session.
    #[derive(Clone, Default)]
    struct FluxStandIn {
        /// Sent after a session's first non-silent audio: (event, transcript).
        reply: Option<(&'static str, &'static str)>,
        /// Sent 200 ms after CloseStream, before closing (Flux decoding the last audio).
        last_words: Option<&'static str>,
        /// Wait before completing each handshake.
        handshake_delay: Duration,
        /// Close a session that gets no audio for this long (Deepgram's idle timeout).
        idle_close: Option<Duration>,
    }

    struct FluxServer {
        address: std::net::SocketAddr,
        /// Sessions accepted.
        sessions: Arc<std::sync::atomic::AtomicUsize>,
        /// CloseStream messages received.
        closes: Arc<std::sync::atomic::AtomicUsize>,
        /// (session, first sample) of each non-silent audio frame.
        frames: mpsc::Receiver<(usize, i16)>,
    }

    async fn flux_server(stand_in: FluxStandIn) -> FluxServer {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let sessions = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let closes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (frames_tx, frames) = mpsc::channel(1024);
        let (counted, closed) = (Arc::clone(&sessions), Arc::clone(&closes));
        tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let session = counted.fetch_add(1, Ordering::SeqCst) + 1;
                let (stand_in, frames_tx, closed) = (stand_in.clone(), frames_tx.clone(), Arc::clone(&closed));
                tokio::spawn(async move {
                    tokio::time::sleep(stand_in.handshake_delay).await;
                    let Ok(mut ws) = tokio_tungstenite::accept_async(socket).await else { return };
                    let mut replied = false;
                    loop {
                        let next = match stand_in.idle_close {
                            Some(idle) => match tokio::time::timeout(idle, ws.next()).await {
                                Ok(next) => next,
                                Err(_) => {
                                    let _ = ws.close(None).await;
                                    return;
                                }
                            },
                            None => ws.next().await,
                        };
                        match next {
                            Some(Ok(Message::Binary(bytes))) => {
                                if bytes.iter().all(|b| *b == 0) {
                                    continue;
                                }
                                let _ = frames_tx.send((session, i16::from_le_bytes([bytes[0], bytes[1]]))).await;
                                if let (false, Some((event, text))) = (replied, stand_in.reply) {
                                    replied = true;
                                    let _ = ws.send(Message::Text(flux_event(event, text).into())).await;
                                }
                            }
                            Some(Ok(Message::Text(text))) if text.contains("CloseStream") => {
                                closed.fetch_add(1, Ordering::SeqCst);
                                if let Some(text) = stand_in.last_words {
                                    tokio::time::sleep(Duration::from_millis(200)).await;
                                    let _ = ws.send(Message::Text(flux_event("Update", text).into())).await;
                                }
                                let _ = ws.close(None).await;
                                return;
                            }
                            Some(Ok(_)) => {}
                            _ => return,
                        }
                    }
                });
            }
        });
        FluxServer { address, sessions, closes, frames }
    }

    /// Results received so far: (text, is_final).
    fn drain(rx: &mut mpsc::Receiver<SttEvent>) -> Vec<(String, bool)> {
        std::iter::from_fn(|| rx.try_transcript().ok()).map(|r| (r.text, r.is_final)).collect()
    }

    /// Feeds chunks of `value` until the provider streams again (at most 5 s).
    async fn feed_until_streaming(provider: &mut DeepgramSTT, value: i16) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !provider.is_streaming && Instant::now() < deadline {
            provider.feed_audio(chunk(value, epoch_ms())).await.unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(provider.is_streaming, "the stream didn't come back");
    }

    /// Muting Flux closes its stream, so no silence goes out while muted. The
    /// turn in progress still arrives as a final, and nothing reconnects.
    #[tokio::test]
    async fn muting_flux_closes_the_stream_and_keeps_the_turn_in_progress() {
        let mut server = flux_server(FluxStandIn { reply: Some(("Update", "said before mute")), ..Default::default() }).await;
        let mut provider = flux_provider(server.address);
        let (result_tx, mut result_rx) = mpsc::channel(8);
        provider.start_stream(result_tx).await.unwrap();
        provider.feed_audio(chunk(500, 1_000)).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), server.frames.recv()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;

        provider.set_muted(true);
        assert!(!provider.is_streaming && provider.paused);
        for _ in 0..5 {
            provider.feed_audio(chunk(500, epoch_ms())).await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(drain(&mut result_rx), vec![
            ("said before mute".to_string(), false),
            ("said before mute".to_string(), true),
        ]);
        assert_eq!(server.closes.load(Ordering::SeqCst), 1, "no CloseStream on mute");
        assert_eq!(server.sessions.load(Ordering::SeqCst), 1, "reconnected while muted");
        provider.stop_stream().await.unwrap();
    }

    /// Muted right before the meeting stops: the stop waits for the last words
    /// of the stream the mute closed.
    #[tokio::test]
    async fn stopping_just_after_a_flux_mute_keeps_the_last_words() {
        let server = flux_server(FluxStandIn { last_words: Some("last words"), ..Default::default() }).await;
        let mut provider = flux_provider(server.address);
        let (result_tx, mut result_rx) = mpsc::channel(8);
        provider.start_stream(result_tx).await.unwrap();
        provider.feed_audio(chunk(500, 1_000)).await.unwrap();
        provider.set_muted(true);
        provider.stop_stream().await.unwrap();
        assert_eq!(drain(&mut result_rx).last(), Some(&("last words".to_string(), true)));
    }

    /// Unmuting reconnects at once, and the first words, fed while Deepgram is
    /// still connecting, reach the new stream before later audio.
    #[tokio::test]
    async fn unmuting_flux_reconnects_and_sends_the_first_words_first() {
        let mut server = flux_server(FluxStandIn { handshake_delay: Duration::from_millis(150), ..Default::default() }).await;
        let mut provider = flux_provider(server.address);
        let (result_tx, _result_rx) = mpsc::channel(8);
        provider.start_stream(result_tx).await.unwrap();
        provider.set_muted(true);
        provider.set_muted(false);
        provider.feed_audio(chunk(3, 1_000)).await.unwrap();
        provider.feed_audio(chunk(4, 1_100)).await.unwrap();
        assert!(!provider.is_streaming, "connected before the handshake finished");
        feed_until_streaming(&mut provider, 5).await;

        let mut first = Vec::new();
        for _ in 0..2 {
            first.push(tokio::time::timeout(Duration::from_secs(2), server.frames.recv()).await.unwrap().unwrap());
        }
        assert_eq!(first, vec![(2, 3), (2, 4)]);
        provider.stop_stream().await.unwrap();
    }

    #[tokio::test]
    async fn flux_muted_at_start_connects_only_on_unmute() {
        let server = flux_server(FluxStandIn::default()).await;
        let mut provider = flux_provider(server.address);
        provider.set_muted(true);
        let (result_tx, _result_rx) = mpsc::channel(8);
        provider.start_stream(result_tx).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(server.sessions.load(Ordering::SeqCst), 0, "connected while muted");

        provider.set_muted(false);
        feed_until_streaming(&mut provider, 7).await;
        assert_eq!(server.sessions.load(Ordering::SeqCst), 1);
        provider.stop_stream().await.unwrap();
    }

    /// Fast mute/unmute toggling ends with one live stream: audio reaches
    /// only it, so a turn arrives once.
    #[tokio::test]
    async fn rapid_flux_mute_toggling_leaves_one_live_stream() {
        let mut server = flux_server(FluxStandIn { reply: Some(("EndOfTurn", "once")), ..Default::default() }).await;
        let mut provider = flux_provider(server.address);
        let (result_tx, mut result_rx) = mpsc::channel(64);
        provider.start_stream(result_tx).await.unwrap();
        for _ in 0..3 {
            provider.set_muted(true);
            provider.set_muted(false);
        }
        feed_until_streaming(&mut provider, 9).await;
        for _ in 0..20 {
            provider.feed_audio(chunk(9, epoch_ms())).await.unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;

        let finals: Vec<_> = drain(&mut result_rx).into_iter().filter(|r| r.1).collect();
        assert_eq!(finals, vec![("once".to_string(), true)]);
        let streams: std::collections::HashSet<usize> =
            std::iter::from_fn(|| server.frames.try_recv().ok()).map(|(session, _)| session).collect();
        assert_eq!(streams.len(), 1, "audio reached more than one stream: {streams:?}");
        provider.stop_stream().await.unwrap();
    }

    /// Unmuted while no audio comes (idle loopback): the connection made then
    /// sits unused, and Deepgram closes it. When audio comes, a new connection
    /// is made, and it gets the first words.
    #[tokio::test]
    async fn an_unused_flux_connection_is_replaced_before_audio_goes_to_it() {
        let mut server = flux_server(FluxStandIn { idle_close: Some(Duration::from_secs(1)), ..Default::default() }).await;
        let mut provider = flux_provider(server.address);
        let (result_tx, _result_rx) = mpsc::channel(8);
        provider.start_stream(result_tx).await.unwrap();
        provider.set_muted(true);
        provider.set_muted(false);
        tokio::time::sleep(flux::UNUSED_CONNECTION_MAX + Duration::from_millis(300)).await;
        assert_eq!(server.sessions.load(Ordering::SeqCst), 2);

        provider.feed_audio(chunk(9, epoch_ms())).await.unwrap();
        feed_until_streaming(&mut provider, 10).await;
        let first = tokio::time::timeout(Duration::from_secs(2), server.frames.recv()).await.unwrap().unwrap();
        assert_eq!(first, (3, 9), "the first words went to a closed connection");
        provider.stop_stream().await.unwrap();
    }

    /// Samples of a 16-bit PCM WAV file (its `data` chunk).
    fn wav_samples(wav: &[u8]) -> Vec<i16> {
        let mut pos = 12;
        while pos + 8 <= wav.len() {
            let size = u32::from_le_bytes(wav[pos + 4..pos + 8].try_into().unwrap()) as usize;
            if &wav[pos..pos + 4] == b"data" {
                let end = (pos + 8 + size).min(wav.len());
                return wav[pos + 8..end].as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            }
            pos += 8 + size + (size & 1);
        }
        panic!("no data chunk in the WAV file");
    }

    /// Feeds `samples` in 100 ms chunks at real-time pace.
    async fn feed_clip(stt: &mut DeepgramSTT, samples: &[i16]) {
        for frame in samples.chunks(1600) {
            let chunk = AudioChunk {
                pcm_data: frame.to_vec(),
                source: crate::audio::AudioSource::System,
                timestamp_ms: epoch_ms(),
                is_speech: true,
            };
            stt.feed_audio(chunk).await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Streams the test clip to the real Flux API at real-time pace, then
    /// 20 s with no audio fed (idle loopback: gap-filling silence only), then
    /// the clip again. Needs DEEPGRAM_API_KEY and DEEPGRAM_TEST_WAV (16 kHz mono
    /// 16-bit). Flux bills about 45 s of audio.
    #[tokio::test]
    #[ignore = "calls the Deepgram API; needs DEEPGRAM_API_KEY and DEEPGRAM_TEST_WAV"]
    async fn live_flux_detects_turns_and_survives_a_long_gap() {
        let key = std::env::var("DEEPGRAM_API_KEY").expect("DEEPGRAM_API_KEY");
        let wav = std::fs::read(std::env::var("DEEPGRAM_TEST_WAV").expect("DEEPGRAM_TEST_WAV")).unwrap();
        let samples = wav_samples(&wav);

        let mut stt = DeepgramSTT::with_api_key(&key);
        stt.config = DeepgramConfig { model: "flux-general-en".into(), ..DeepgramConfig::default() };
        let (tx, mut rx) = mpsc::channel(4096);
        stt.start_stream(tx).await.expect("start");
        feed_clip(&mut stt, &samples).await;
        tokio::time::sleep(Duration::from_secs(20)).await;
        assert!(stt.is_streaming, "Flux dropped the connection during the gap");
        feed_clip(&mut stt, &samples).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        stt.stop_stream().await.unwrap();

        let (mut interims, mut finals) = (0, Vec::new());
        while let Ok(result) = rx.try_transcript() {
            if result.is_final { finals.push(result) } else { interims += 1 }
        }
        println!("{} interims, {} finals", interims, finals.len());
        for f in &finals {
            println!("final: {:?} ms long, {} chars", f.duration_ms, f.text.chars().count());
        }
        assert!(finals.len() >= 2, "expected a turn end in each pass");
        let all = finals.iter().map(|f| f.text.to_lowercase()).collect::<Vec<_>>().join(" ");
        assert!(all.contains("meeting"), "unexpected transcript");
    }

    /// Mutes a real Flux stream 3 s into the test clip (mid-sentence): the
    /// stream closes and the sentence is kept as a final. After 5 s muted
    /// (nothing sent), unmute and stream the whole clip on a new connection.
    /// Needs DEEPGRAM_API_KEY and DEEPGRAM_TEST_WAV. Flux bills about 16 s of audio.
    #[tokio::test]
    #[ignore = "calls the Deepgram API; needs DEEPGRAM_API_KEY and DEEPGRAM_TEST_WAV"]
    async fn live_flux_mute_closes_the_stream_and_unmute_resumes() {
        let key = std::env::var("DEEPGRAM_API_KEY").expect("DEEPGRAM_API_KEY");
        let wav = std::fs::read(std::env::var("DEEPGRAM_TEST_WAV").expect("DEEPGRAM_TEST_WAV")).unwrap();
        let samples = wav_samples(&wav);

        let mut stt = DeepgramSTT::with_api_key(&key);
        stt.config = DeepgramConfig { model: "flux-general-en".into(), ..DeepgramConfig::default() };
        let (tx, mut rx) = mpsc::channel(4096);
        stt.start_stream(tx).await.expect("start");
        feed_clip(&mut stt, &samples[..3 * SAMPLE_RATE as usize]).await;
        stt.set_muted(true);
        assert!(!stt.is_streaming);
        let closed_at = Instant::now();
        let closing = stt.closing_reader.take().expect("no stream was closing");
        closing.await.unwrap();
        println!("closed stream ended {} ms after the mute", closed_at.elapsed().as_millis());
        tokio::time::sleep(Duration::from_secs(5)).await;
        let before_unmute = drain(&mut rx);

        stt.set_muted(false);
        let unmuted_at = Instant::now();
        feed_clip(&mut stt, &samples).await;
        assert!(stt.is_streaming, "no stream after the unmute");
        tokio::time::sleep(Duration::from_secs(2)).await;
        stt.stop_stream().await.unwrap();
        let after_unmute = drain(&mut rx);

        let finals = |results: &[(String, bool)]| {
            results.iter().filter(|r| r.1).map(|r| r.0.chars().count()).collect::<Vec<_>>()
        };
        println!("before unmute: {} results, final lengths {:?}", before_unmute.len(), finals(&before_unmute));
        println!("after unmute ({} ms of clip fed): {} results, finals {:?}",
            unmuted_at.elapsed().as_millis(), after_unmute.len(), finals(&after_unmute));
        assert!(before_unmute.iter().any(|r| r.1), "the sentence cut by the mute wasn't kept");
        assert!(after_unmute.iter().filter(|r| r.1).count() >= 2, "expected both turns after the unmute");
        let all = after_unmute.iter().filter(|r| r.1).map(|r| r.0.to_lowercase()).collect::<Vec<_>>().join(" ");
        assert!(all.contains("meeting"), "unexpected transcript");
    }
}
