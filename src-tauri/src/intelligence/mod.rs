pub mod action_config;
pub mod asked;
pub mod asker;
pub mod context_builder;
pub mod context_scope;
pub mod generations;
pub mod interview;
pub mod live_lines;
pub mod prompt_templates;
pub mod question_detector;
pub mod question_packs;
pub mod selection;
pub mod transcript_buffer;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use tauri::Emitter;

use action_config::AllActionConfigs;
use context_builder::ContextBuilder;
use question_detector::{DetectedQuestion, QuestionDetector, QuestionLanguage};
use transcript_buffer::TranscriptBuffer;

use crate::pipeline::trace;
use crate::llm::provider::{CancelToken, GenerationParams, StreamUsage, TokenSink};

/// Event payload for question detection events emitted to the frontend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuestionDetectedPayload {
    pub question: DetectedQuestion,
}

/// What the model wrote for an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub text: String,
    /// It was cut at the output limit.
    pub truncated: bool,
}

/// The language one side of the meeting is transcribed in, as far as the
/// question detector needs it: the one picked for the side and, while that is
/// Auto-detect, the one the speech engine reported last.
#[derive(Debug, Clone, Default)]
struct SideLanguage {
    configured: String,
    reported: Option<String>,
}

impl SideLanguage {
    fn question_language(&self) -> QuestionLanguage {
        QuestionLanguage::resolve(&self.configured, self.reported.as_deref())
    }
}

/// Which of the two sides a speaker label is: 0 for "You" (the microphone, labelled
/// "User" by the browser's speech recognition), 1 for "Them" or the room.
fn side_index(speaker: &str) -> usize {
    usize::from(!(speaker.eq_ignore_ascii_case("you") || speaker.eq_ignore_ascii_case("user")))
}

/// Orchestrates: read transcript -> detect question -> load context -> build prompt -> LLM stream
pub struct IntelligenceEngine {
    pub transcript_buffer: TranscriptBuffer,
    question_detector: QuestionDetector,
    /// What each side is transcribed in ("You", then "Them"), to pick the question word lists.
    languages: [SideLanguage; 2],
    auto_trigger: AtomicBool,
    last_detected_question: Option<DetectedQuestion>,
    /// Start time of the paragraph from Them whose questions Assist stopped
    /// using because a newer question started. A final that re-sends that
    /// paragraph must not bring any of them back.
    dismissed_paragraph: Option<u64>,
    /// Id of the last final line from Them, to tell a line that continues from
    /// one that starts.
    them_final_line: Option<String>,
    action_configs: AllActionConfigs,
}

impl Default for IntelligenceEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl IntelligenceEngine {
    pub fn new() -> Self {
        Self {
            transcript_buffer: TranscriptBuffer::new(),
            question_detector: QuestionDetector::new(),
            languages: Default::default(),
            auto_trigger: AtomicBool::new(true),
            last_detected_question: None,
            dismissed_paragraph: None,
            them_final_line: None,
            action_configs: AllActionConfigs::default(),
        }
    }

    /// Set the transcription language of a side (a BCP-47 code or "auto"), so its
    /// lines are read with the question words of that language. Call it when a
    /// meeting starts and whenever a side's language changes; it drops the
    /// language the engine reported before.
    pub fn set_side_language(&mut self, speaker: &str, configured: &str) {
        self.languages[side_index(speaker)] = SideLanguage {
            configured: configured.to_string(),
            reported: None,
        };
    }

    /// The transcription languages picked for the two sides ("You", then "Them"): BCP-47
    /// codes or "auto", empty before any capture.
    pub fn side_languages(&self) -> [&str; 2] {
        [self.languages[0].configured.as_str(), self.languages[1].configured.as_str()]
    }

    /// Note the language the speech engine reports for a side's results. It
    /// counts only while the side is on Auto-detect.
    pub fn note_reported_language(&mut self, speaker: &str, language: &str) {
        let side = &mut self.languages[side_index(speaker)];
        if !language.is_empty() && side.reported.as_deref() != Some(language) {
            side.reported = Some(language.to_string());
        }
    }

    /// The question word lists a speaker's lines are read with.
    fn question_language(&self, speaker: &str) -> QuestionLanguage {
        self.languages[side_index(speaker)].question_language()
    }

    /// Push a transcript segment into the buffer and run question detection.
    /// Returns detected questions (if any) so the caller can emit events.
    pub fn push_transcript(
        &mut self,
        text: String,
        speaker: String,
        timestamp_ms: u64,
        is_final: bool,
    ) -> Vec<DetectedQuestion> {
        self.push_tagged_transcript(text, speaker, timestamp_ms, is_final, None)
    }

    /// [`push_transcript`](Self::push_transcript) for a line that carries a
    /// diarization tag ("S2"): the questions found in it say who asked.
    pub fn push_tagged_transcript(
        &mut self,
        text: String,
        speaker: String,
        timestamp_ms: u64,
        is_final: bool,
        speaker_tag: Option<&str>,
    ) -> Vec<DetectedQuestion> {
        self.transcript_buffer
            .push_segment(text.clone(), speaker.clone(), timestamp_ms, is_final);

        // Only detect questions on final segments
        if !is_final {
            return Vec::new();
        }

        let mut questions = self
            .question_detector
            .detect_questions_in(&text, timestamp_ms, &speaker, self.question_language(&speaker));
        if let Some(tag) = speaker_tag.filter(|t| !t.is_empty()) {
            for q in &mut questions {
                q.speaker_tag = Some(tag.to_string());
            }
        }

        // Store the most recent high-confidence question, unless it is one
        // Assist already dropped (the final re-sends its old line)
        let dismissed = self.dismissed_paragraph;
        let best = questions
            .iter()
            .filter(|q| !(q.source == "Them" && dismissed == Some(q.timestamp_ms)))
            .max_by(|a, b| {
                a.confidence
                    .partial_cmp(&b.confidence)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .cloned();
        if let Some(q) = best {
            self.last_detected_question = Some(q);
        }

        questions
    }

    /// Tell the engine about a line from Them (interim or final) with the
    /// accumulator's line id and text. When an interim starts a new line that
    /// reads as a question, the question detected from the earlier line of
    /// Them is stale: Assist stops using it until a final detects a new one.
    /// Other talk ("Mm-hmm", an answer) keeps it. Interims grow, so each one
    /// is checked; a final that starts a line is checked too. Call this before
    /// `push_transcript` so a question in that final becomes the new one. Without a question Assist works from the recent transcript.
    pub fn note_them_line(&mut self, line_id: &str, text: &str, is_final: bool) {
        // A line that continues the last final one (also the old paragraph a
        // new final re-sends) changes nothing. Providers that only send
        // placeholder interims reach a new line through its final.
        let continues = self.them_final_line.as_deref() == Some(line_id);
        if is_final {
            self.them_final_line = Some(line_id.to_string());
        }
        if continues {
            return;
        }
        if !question_detector::looks_like_new_question(text, self.question_language("Them")) {
            return;
        }
        if self.last_detected_question.as_ref().is_some_and(|q| q.source == "Them") {
            if let Some(q) = self.last_detected_question.take() {
                self.dismissed_paragraph = Some(q.timestamp_ms);
            }
        }
    }

    /// Main entry point: generate AI assistance in the given mode.
    /// Orchestrates the full pipeline: transcript -> question -> context -> prompt -> LLM stream.
    ///
    /// This is called from the Tauri command layer. The LLMRouter and ContextManager
    /// are passed in because they live in AppState under separate locks.
    // Every argument is a separate input; a parameter struct would only restate them.
    #[allow(clippy::too_many_arguments)]
    pub async fn generate_assist(
        system_prompt: &str,
        mode: &str,
        question: Option<&asked::Asked>,
        transcript_text: String,
        context_text: String,
        include_context: bool,
        include_transcript: bool,
        include_question: bool,
        include_rag: bool,
        include_instructions: bool,
        // The "Who asked" section body (empty: none), see `asker.rs`.
        earlier_answers: &str,
        asker: &str,
        reminder: Option<&str>,
        llm_provider: Arc<dyn crate::llm::provider::LLMProvider>,
        model: String,
        provider_name: String,
        params: GenerationParams,
        // New metadata fields for StreamStartEvent
        temperature: f64,
        rag_query: Option<String>,
        rag_chunks: Vec<crate::llm::provider::RagChunkInfo>,
        rag_chunks_filtered: usize,
        rag_total_candidates: usize,
        transcript_window_seconds: u64,
        transcript_segments_count: usize,
        transcript_segments_total: usize,
        scope_label: Option<String>,
        meeting_id: Option<String>,
        app_handle: tauri::AppHandle,
        cancel_token: Arc<CancelToken>,
    ) -> Result<Option<Written>, String> {
        // The token is as old as the generation: a Stop pressed while the prompt was still
        // being assembled is not lost.
        let params = GenerationParams {
            cancel: Some(cancel_token.clone()),
            ..params
        };

        // Build the prompt using configurable flags.
        // The system prompt IS the only instruction (per-action editable + composed instructions).
        // The user message contains only togglable data sections (transcript, RAG, questions).
        let builder = ContextBuilder::new();
        let messages = builder.build_prompt_with_config(
            system_prompt,
            &transcript_text,
            question,
            &context_text,
            include_context,
            include_transcript,
            earlier_answers,
            asker,
            reminder,
        );

        // Check for cancellation before starting
        if cancel_token.is_cancelled() {
            return Ok(None);
        }

        // Extract actual messages for the call log
        let system_msg = messages.iter()
            .find(|m| m.role == "system")
            .map(|m| m.content.clone())
            .unwrap_or_default();
        let user_msg = messages.iter()
            .find(|m| m.role == "user")
            .map(|m| m.content.clone())
            .unwrap_or_default();

        log::info!(
            "Prompt for {provider_name} / {model}: system {} chars, user {} chars, {} document chunks, {transcript_segments_count} of {transcript_segments_total} transcript lines, temperature {temperature}, at most {:?} tokens",
            system_msg.chars().count(), user_msg.chars().count(), rag_chunks.len(), params.max_tokens
        );
        log::debug!("Prompt, system:\n{system_msg}");
        log::debug!("Prompt, user:\n{user_msg}");

        // Emit stream start with actual prompt data
        if cancel_token.is_cancelled() {
            return Ok(None);
        }
        let _ = app_handle.emit(
            "llm_stream_start",
            crate::llm::provider::StreamStartPayload {
                mode: mode.to_string(),
                model: model.clone(),
                provider: provider_name.clone(),
                system_prompt: system_msg,
                user_prompt: user_msg,
                include_transcript,
                include_rag,
                include_instructions,
                include_question,
                temperature,
                rag_query,
                rag_chunks,
                rag_chunks_filtered,
                rag_total_candidates,
                transcript_window_seconds,
                transcript_segments_count,
                transcript_segments_total,
                request_id: params.request_id.clone(),
                meeting_id,
                session_key: None,
                scope_label,
            },
        );

        // Call the LLM provider's stream_completion
        let written = Arc::new(Mutex::new(String::new()));
        let sink: TokenSink = {
            let written = written.clone();
            Arc::new(move |token: &str| written.lock().unwrap_or_else(PoisonError::into_inner).push_str(token))
        };
        trace::stage("model: until the first word");
        let sent = std::time::Instant::now();
        let result = llm_provider
            .stream_completion(messages, &model, params, app_handle.clone(), Some(sink))
            .await;

        match &result {
            Ok(stats) => {
                let usage = stats.usage.clone().or_else(|| StreamUsage::from_stats(stats));
                let told = usage.as_ref().map_or("the server gave no token count".to_string(), |usage| {
                    format!(
                        "{} prompt tokens and {} from the cache, {} tokens written, {} of them thinking",
                        usage.input_tokens, usage.cache_read_tokens, usage.output_tokens, usage.thinking_tokens
                    )
                });
                log::info!("Model finished after {} ms: {told}, cut at the limit: {}", stats.latency_ms, stats.truncated);
                if let Some(usage) = usage {
                    trace::tokens(usage);
                }
            }
            Err(e) if cancel_token.is_cancelled() => log::info!("Model stopped after {} ms ({e})", sent.elapsed().as_millis()),
            Err(e) => log::warn!("Model failed after {} ms: {e}", sent.elapsed().as_millis()),
        }

        // The provider already emitted llm_stream_end / llm_stream_error for this request.
        // A cancelled stream is a normal stop: `cancel_generation` emitted the end event.
        // An error that merely surfaced because the stream was stopped is not a failure.
        match result {
            _ if cancel_token.is_cancelled() => Ok(None),
            Ok(stats) => Ok(Some(Written {
                text: std::mem::take(&mut *written.lock().unwrap_or_else(PoisonError::into_inner)),
                truncated: stats.truncated,
            })),
            Err(crate::llm::provider::LLMError::Cancelled) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Toggle auto-detection of questions.
    pub fn set_auto_trigger(&self, enabled: bool) {
        self.auto_trigger.store(enabled, Ordering::SeqCst);
    }

    /// Check if auto-trigger is enabled.
    pub fn auto_trigger_enabled(&self) -> bool {
        self.auto_trigger.load(Ordering::SeqCst)
    }

    /// Set the transcript buffer context window size.
    pub fn set_context_window(&mut self, seconds: u64) {
        self.transcript_buffer.set_window_seconds(seconds);
    }

    /// Get the most recently detected question.
    pub fn last_detected_question(&self) -> Option<&DetectedQuestion> {
        self.last_detected_question.as_ref()
    }

    /// Get recent transcript text within the configured window.
    pub fn get_recent_transcript(&self) -> String {
        let window = self.transcript_buffer.window_seconds();
        self.transcript_buffer.get_recent_text(window)
    }

    /// Get all transcript text (for Recap mode with window=0).
    pub fn get_all_transcript(&self) -> String {
        self.transcript_buffer.get_all_text()
    }

    /// Set action configs (called from IPC when frontend syncs).
    pub fn set_action_configs(&mut self, mut configs: AllActionConfigs) {
        configs.refresh_default_prompts();
        self.action_configs = configs;
    }

    /// Get action configs.
    pub fn get_action_configs(&self) -> &AllActionConfigs {
        &self.action_configs
    }

    /// Get a specific action config by mode key.
    pub fn get_action_config(&self, mode: &str) -> Option<&action_config::ActionConfig> {
        self.action_configs.actions.get(mode)
    }

    /// Reset per-meeting state so the next meeting starts clean.
    /// Clears the transcript buffer and last detected question.
    pub fn clear_session(&mut self) {
        self.transcript_buffer.clear();
        self.last_detected_question = None;
        self.dismissed_paragraph = None;
        self.them_final_line = None;
        log::info!("[intelligence] session cleared for new meeting");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn them_final(engine: &mut IntelligenceEngine, id: &str, text: &str, ts: u64) {
        engine.note_them_line(id, text, true);
        engine.push_transcript(text.to_string(), "Them".to_string(), ts, true);
    }

    #[test]
    fn a_new_question_from_them_drops_the_old_detected_question() {
        let mut engine = IntelligenceEngine::new();
        them_final(&mut engine, "acc_1", "Why do you want this job?", 1_000);
        assert!(engine.last_detected_question().is_some());
        // An interim that extends the same line keeps it.
        engine.note_them_line("acc_1", "Why do you want this job? and", false);
        assert!(engine.last_detected_question().is_some());
        // A new line that is a question has started after a pause.
        engine.note_them_line("acc_2", "So how did you handle that", false);
        assert!(engine.last_detected_question().is_none());
        // The final that starts that line re-sends the old line first: it must
        // not bring the question back.
        them_final(&mut engine, "acc_1", "Why do you want this job?", 1_000);
        them_final(&mut engine, "acc_2", "So how did you handle that?", 62_000);
        assert_eq!(
            engine.last_detected_question().map(|q| q.text.as_str()),
            Some("So how did you handle that?")
        );
    }

    #[test]
    fn talk_that_is_not_a_question_keeps_the_detected_question() {
        for text in ["Mm-hmm.", "Take your time with that.", "Yeah, that makes sense.", "Okay"] {
            let mut engine = IntelligenceEngine::new();
            them_final(&mut engine, "acc_1", "Why do you want this job?", 1_000);
            engine.note_them_line("acc_2", text, false);
            assert!(engine.last_detected_question().is_some(), "{text}");
            // The final of that line does not touch it either.
            them_final(&mut engine, "acc_1", "Why do you want this job?", 1_000);
            them_final(&mut engine, "acc_2", text, 62_000);
            assert_eq!(
                engine.last_detected_question().map(|q| q.text.as_str()),
                Some("Why do you want this job?"),
                "{text}"
            );
        }
    }

    #[test]
    fn a_short_question_drops_it_and_so_does_a_line_that_grows_into_one() {
        let mut engine = IntelligenceEngine::new();
        them_final(&mut engine, "acc_1", "Why do you want this job?", 1_000);
        engine.note_them_line("acc_2", "Why?", false);
        assert!(engine.last_detected_question().is_none());

        let mut engine = IntelligenceEngine::new();
        them_final(&mut engine, "acc_1", "Why do you want this job?", 1_000);
        engine.note_them_line("acc_2", "Okay", false);
        assert!(engine.last_detected_question().is_some());
        engine.note_them_line("acc_2", "Okay, and what about the budget", false);
        assert!(engine.last_detected_question().is_none());
    }

    #[test]
    fn every_question_of_the_dropped_paragraph_stays_dropped() {
        let mut engine = IntelligenceEngine::new();
        let old = "Why this company? And why now?";
        them_final(&mut engine, "acc_1", old, 1_000);
        assert!(engine.last_detected_question().is_some());
        engine.note_them_line("acc_2", "How would you start", false);
        assert!(engine.last_detected_question().is_none());
        // The final re-sends the old paragraph: neither of its questions returns.
        them_final(&mut engine, "acc_1", old, 1_000);
        assert!(engine.last_detected_question().is_none());
    }

    #[test]
    fn a_final_only_line_drops_the_question_only_when_it_is_a_question() {
        // Providers with placeholder interims reach a new line only through its final.
        let mut engine = IntelligenceEngine::new();
        them_final(&mut engine, "acc_1", "Why do you want this job?", 1_000);
        them_final(&mut engine, "acc_1", "Why do you want this job?", 1_000);
        assert!(engine.last_detected_question().is_some(), "a re-send changes nothing");
        engine.note_them_line("acc_2", "So why did you choose Rust.", true);
        assert!(engine.last_detected_question().is_none());
        engine.push_transcript("So why did you choose Rust.".to_string(), "Them".to_string(), 62_000, true);
        assert!(engine.last_detected_question().is_none(), "no detected question in a plain sentence");
        // The old paragraph re-sent by the next final stays dropped.
        them_final(&mut engine, "acc_2", "So why did you choose Rust.", 62_000);
        assert!(engine.last_detected_question().is_none());

        let mut engine = IntelligenceEngine::new();
        them_final(&mut engine, "acc_1", "Why do you want this job?", 1_000);
        them_final(&mut engine, "acc_2", "Take your time with that.", 62_000);
        assert!(engine.last_detected_question().is_some());
    }

    #[test]
    fn a_final_that_starts_a_line_with_a_question_becomes_the_new_question() {
        let mut engine = IntelligenceEngine::new();
        them_final(&mut engine, "acc_1", "Why do you want this job?", 1_000);
        them_final(&mut engine, "acc_2", "What is your salary expectation?", 62_000);
        assert_eq!(
            engine.last_detected_question().map(|q| q.text.as_str()),
            Some("What is your salary expectation?")
        );
    }

    #[test]
    fn a_question_says_who_asked_when_the_line_has_a_tag() {
        let mut engine = IntelligenceEngine::new();
        let tagged = engine.push_tagged_transcript("Why do you want this job?".to_string(), "Them".to_string(), 1_000, true, Some("S2"));
        assert_eq!(tagged.len(), 1);
        assert_eq!(tagged[0].speaker_tag.as_deref(), Some("S2"));
        assert_eq!(engine.last_detected_question().and_then(|q| q.speaker_tag.as_deref()), Some("S2"));
        // the event payload carries it, and leaves it out when there is none
        assert_eq!(serde_json::to_value(&tagged[0]).unwrap()["speaker_tag"], "S2");
        let plain = engine.push_transcript("What is your salary expectation?".to_string(), "Them".to_string(), 62_000, true);
        assert!(plain[0].speaker_tag.is_none());
        assert!(serde_json::to_value(&plain[0]).unwrap().get("speaker_tag").is_none());
    }

    #[test]
    fn a_question_from_you_is_kept_when_them_starts_a_question() {
        let mut engine = IntelligenceEngine::new();
        engine.push_transcript("Can I ask about the team?".to_string(), "You".to_string(), 1_000, true);
        engine.note_them_line("acc_1", "Why?", false);
        assert!(engine.last_detected_question().is_some());
    }

    #[test]
    fn clearing_the_session_forgets_the_dropped_question() {
        let mut engine = IntelligenceEngine::new();
        them_final(&mut engine, "acc_1", "Why do you want this job?", 1_000);
        engine.note_them_line("acc_2", "Why?", false);
        engine.clear_session();
        them_final(&mut engine, "acc_1", "Why do you want this job?", 1_000);
        assert!(engine.last_detected_question().is_some());
    }

    fn detected(engine: &mut IntelligenceEngine, speaker: &str, text: &str) -> usize {
        engine.push_transcript(text.to_string(), speaker.to_string(), 1_000, true).len()
    }

    #[test]
    fn each_side_reads_its_lines_with_the_words_of_its_language() {
        let mut engine = IntelligenceEngine::new();
        engine.set_side_language("You", "en-US");
        engine.set_side_language("Them", "de-DE");
        assert_eq!(detected(&mut engine, "Them", "Warum haben Sie sich bei uns beworben"), 1);
        assert_eq!(detected(&mut engine, "Them", "Was hast du bisher gemacht"), 1);
        assert_eq!(detected(&mut engine, "Them", "It was fine"), 0);
        // The other side keeps English; the browser's speech recognition calls it "User".
        assert_eq!(detected(&mut engine, "User", "Warum haben Sie sich bei uns beworben"), 0);
        assert_eq!(detected(&mut engine, "User", "What did you do"), 1);
        // A side can change its language during the meeting.
        engine.set_side_language("Them", "en-US");
        assert_eq!(detected(&mut engine, "Them", "Was hast du bisher gemacht"), 0);
        assert_eq!(detected(&mut engine, "Them", "What did you do"), 1);
    }

    #[test]
    fn auto_detect_uses_the_reported_language_and_otherwise_the_safe_words() {
        let mut engine = IntelligenceEngine::new();
        engine.set_side_language("Them", "auto");
        // Nothing reported: only words that are not English ("was" is held back).
        assert_eq!(detected(&mut engine, "Them", "Was hast du bisher gemacht"), 0);
        assert_eq!(detected(&mut engine, "Them", "Warum haben Sie sich bei uns beworben"), 1);
        assert_eq!(detected(&mut engine, "Them", "It was fine"), 0);
        engine.note_reported_language("Them", "de");
        assert_eq!(detected(&mut engine, "Them", "Was hast du bisher gemacht"), 1);
        assert_eq!(detected(&mut engine, "Them", "It was fine"), 0);
        // The engine reports English: German no longer counts.
        engine.note_reported_language("Them", "en");
        assert_eq!(detected(&mut engine, "Them", "Warum haben Sie sich bei uns beworben"), 0);
        // Setting the language again ends what the engine reported.
        engine.set_side_language("Them", "auto");
        assert_eq!(detected(&mut engine, "Them", "Warum haben Sie sich bei uns beworben"), 1);
        // A language picked for the side wins over a report.
        engine.set_side_language("Them", "es-ES");
        engine.note_reported_language("Them", "de");
        assert_eq!(detected(&mut engine, "Them", "Cómo resolverías este problema"), 1);
        assert_eq!(detected(&mut engine, "Them", "Was hast du bisher gemacht"), 0);
    }

    #[test]
    fn a_new_german_question_replaces_the_old_one() {
        let mut engine = IntelligenceEngine::new();
        engine.set_side_language("Them", "de-DE");
        them_final(&mut engine, "acc_1", "Warum möchten Sie bei uns arbeiten", 1_000);
        assert!(engine.last_detected_question().is_some());
        engine.note_them_line("acc_2", "So warum haben Sie gekündigt", false);
        assert!(engine.last_detected_question().is_none());
    }
}
