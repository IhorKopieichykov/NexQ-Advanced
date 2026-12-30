//! Speech-to-text for a whole file with Deepgram: its pre-recorded API takes the file in
//! one request and tells the speakers apart (`diarize`), with the vocabulary as `keyterm`s.
//!
//! Every request goes through `crate::net`, so the proxy setting applies. The
//! audio leaves this PC: the UI says so before the user picks it.

use std::time::Duration;

use serde::Deserialize;

use super::{Check, FileSegment};
use super::speaker_runs::{smoothed_speakers, speaker_runs, words_make_transcript, WordSpeaker};
use crate::jobs::engine::JobError;
use crate::user_error::UserError;

/// Longest a line of a diarized transcript runs, in words, before it is cut where the sentence ends.
const MAX_WORDS_PER_LINE: usize = 60;

fn trim_body(body: &str) -> String {
    let body = body.trim();
    let mut out: String = body.chars().take(200).collect();
    if body.chars().count() > 200 {
        out.push_str("...");
    }
    out
}

/// Waits for a request while watching for cancel.
async fn cancellable<T>(future: impl std::future::Future<Output = T>, check: Check<'_>) -> Result<T, JobError> {
    tokio::pin!(future);
    loop {
        tokio::select! {
            out = &mut future => return Ok(out),
            _ = tokio::time::sleep(Duration::from_millis(250)) => check()?,
        }
    }
}

fn http_error(service: &str, status: reqwest::StatusCode, body: &str) -> UserError {
    match status.as_u16() {
        401 | 403 => UserError::new("import.serviceKeyRejected").with("service", service),
        402 => UserError::new("import.serviceNoCredit").with("service", service),
        413 => UserError::new("import.serviceTooLarge").with("service", service),
        429 => UserError::new("import.serviceLimiting").with("service", service),
        code if code >= 500 => UserError::new("import.serviceDown").with("service", service).with("status", code),
        code => {
            let body = trim_body(body);
            if body.is_empty() {
                UserError::new("import.serviceAnswered").with("service", service).with("status", code)
            } else {
                UserError::new("import.serviceAnsweredWith").with("service", service).with("status", code).with("body", body)
            }
        }
    }
}

fn unreachable(service: &str, error: &reqwest::Error) -> UserError {
    if error.is_timeout() {
        UserError::new("import.unreachableTimeout").with("service", service)
    } else if error.is_connect() {
        UserError::new("import.unreachableConnect").with("service", service)
    } else {
        UserError::new("import.unreachableOther").with("service", service)
    }
}

/// The model a recording goes to. Not the one of the meetings: Flux only listens live.
pub const DEEPGRAM_MODEL: &str = "nova-3";

#[derive(Debug, Clone)]
pub struct DeepgramRequest {
    /// `https://api.deepgram.com` (a test server in tests).
    pub base_url: String,
    pub api_key: String,
    /// "en-US", "fr", or "auto".
    pub language: String,
    /// Names and terms to get right (already limited to what the model takes).
    pub keyterms: Vec<String>,
}

/// What Deepgram calls a language of the pickers: Nova-3 hears several at once as "multi", keeps the
/// two kinds of English apart, and takes the others without a region.
fn language_parameter(language: &str) -> String {
    match language.trim() {
        auto if auto.eq_ignore_ascii_case("auto") => "multi".to_string(),
        "" => "en".to_string(),
        english @ ("en-US" | "en-GB") => english.to_string(),
        other => other.split('-').next().unwrap_or(other).to_string(),
    }
}

impl DeepgramRequest {
    pub fn url(&self) -> String {
        use crate::stt::cloud::deepgram::encode_query_value;
        let mut params = vec![
            format!("model={DEEPGRAM_MODEL}"),
            "punctuate=true".to_string(),
            "smart_format=true".to_string(),
            "diarize=true".to_string(),
            "utterances=true".to_string(),
            format!("language={}", encode_query_value(&language_parameter(&self.language))),
        ];
        for term in &self.keyterms {
            params.push(format!("keyterm={}", encode_query_value(term)));
        }
        format!("{}/v1/listen?{}", self.base_url.trim_end_matches('/'), params.join("&"))
    }
}

#[derive(Debug, Deserialize)]
struct DgResponse {
    results: Option<DgResults>,
}

#[derive(Debug, Deserialize)]
struct DgResults {
    #[serde(default)]
    utterances: Vec<DgUtterance>,
    #[serde(default)]
    channels: Vec<DgChannel>,
}

#[derive(Debug, Deserialize)]
struct DgUtterance {
    start: f64,
    end: f64,
    #[serde(default)]
    transcript: String,
    speaker: Option<u32>,
    /// The utterance's words, each with its own speaker.
    #[serde(default)]
    words: Vec<DgWord>,
}

#[derive(Debug, Deserialize)]
struct DgChannel {
    #[serde(default)]
    alternatives: Vec<DgAlternative>,
}

#[derive(Debug, Deserialize)]
struct DgAlternative {
    #[serde(default)]
    words: Vec<DgWord>,
}

#[derive(Debug, Deserialize)]
struct DgWord {
    word: String,
    punctuated_word: Option<String>,
    start: f64,
    end: f64,
    speaker: Option<u32>,
}

fn secs_to_ms(seconds: f64) -> u64 {
    (seconds.max(0.0) * 1000.0).round() as u64
}

/// Lines from a Deepgram pre-recorded response: its utterances, else the words grouped by
/// speaker. Speakers are 1-based here (Deepgram counts from 0).
///
/// An utterance is cut into lines where the word speaker changes: Deepgram's own per-utterance
/// speaker is the dominant one, which mixes in whoever else spoke inside it. A run of one word
/// or under half a second between two runs of the same speaker is a flicker of the labels and is
/// given to that speaker (see `speaker_runs`). An utterance without word speakers, or
/// whose words do not read as its transcript, stays one line with the utterance's speaker.
pub fn parse_deepgram(body: &str) -> Result<Vec<FileSegment>, UserError> {
    let response: DgResponse = serde_json::from_str(body).map_err(|_| UserError::new("import.deepgramNotTranscript"))?;
    let results = response.results.ok_or_else(|| UserError::new("import.deepgramNoResults"))?;
    if !results.utterances.is_empty() {
        return Ok(results.utterances.into_iter().flat_map(utterance_lines).collect());
    }
    let words = results.channels.into_iter().next().and_then(|c| c.alternatives.into_iter().next()).map(|a| a.words).unwrap_or_default();
    Ok(group_words(words))
}

fn word_text(w: &DgWord) -> &str {
    w.punctuated_word.as_deref().unwrap_or(&w.word)
}

fn word_speakers(words: &[DgWord]) -> Vec<WordSpeaker> {
    words.iter().map(|w| WordSpeaker { start: Some(w.start), end: Some(w.end), speaker: w.speaker }).collect()
}

/// One utterance as lines: one per run of a speaker in its words, or the utterance whole.
fn utterance_lines(u: DgUtterance) -> Vec<FileSegment> {
    let transcript = u.transcript.trim();
    if transcript.is_empty() {
        return Vec::new();
    }
    let whole = || vec![FileSegment { start_ms: secs_to_ms(u.start), end_ms: secs_to_ms(u.end), text: transcript.to_string(), speaker: u.speaker.map(|s| s + 1) }];
    let texts: Vec<&str> = u.words.iter().map(word_text).collect();
    if u.words.len() < 2 || !words_make_transcript(&texts, transcript) {
        return whole();
    }
    let runs = speaker_runs(&word_speakers(&u.words));
    if runs.len() < 2 {
        return whole();
    }
    runs.iter()
        .map(|run| FileSegment {
            start_ms: secs_to_ms(u.words[run.lo].start),
            end_ms: secs_to_ms(u.words[run.hi - 1].end),
            text: texts[run.lo..run.hi].join(" "),
            speaker: run.speaker.map(|s| s + 1),
        })
        .collect()
}

/// Words to lines: a line ends when the speaker changes, after a pause of a second or more,
/// or at the end of a sentence once it is long.
fn group_words(words: Vec<DgWord>) -> Vec<FileSegment> {
    let speakers = smoothed_speakers(&word_speakers(&words));
    let mut lines: Vec<FileSegment> = Vec::new();
    let mut count = 0usize;
    for (w, speaker) in words.into_iter().zip(speakers) {
        let text = w.punctuated_word.clone().unwrap_or_else(|| w.word.clone());
        let speaker = speaker.map(|s| s + 1);
        let start_new = match lines.last() {
            None => true,
            Some(last) => {
                last.speaker != speaker
                    || w.start * 1000.0 - last.end_ms as f64 >= 1000.0
                    || (count >= MAX_WORDS_PER_LINE && last.text.ends_with(['.', '?', '!']))
            }
        };
        if start_new {
            lines.push(FileSegment { start_ms: secs_to_ms(w.start), end_ms: secs_to_ms(w.end), text, speaker });
            count = 1;
        } else if let Some(last) = lines.last_mut() {
            last.text.push(' ');
            last.text.push_str(&text);
            last.end_ms = secs_to_ms(w.end);
            count += 1;
        }
    }
    lines
}

/// Sends the whole file to Deepgram and returns its lines with speakers. `opus` is the audio as
/// Ogg Opus (a tenth of the WAV's size: one copy of a long file, not 115 MB an hour).
pub async fn deepgram(client: &reqwest::Client, req: &DeepgramRequest, opus: Vec<u8>, check: Check<'_>, progress: &(dyn Fn(f64) + Sync)) -> Result<Vec<FileSegment>, JobError> {
    check()?;
    progress(0.05);
    // The upload of a long file takes a while: time out on the transfer, not on a fixed clock.
    let timeout = Duration::from_secs(600 + (opus.len() / 4_000) as u64);
    let request = client
        .post(req.url())
        .header("Authorization", format!("Token {}", req.api_key))
        .header("Content-Type", "audio/ogg")
        .timeout(timeout)
        .body(opus)
        .send();
    let response = match cancellable(request, check).await? {
        Ok(r) => r,
        Err(e) => return Err(unreachable("Deepgram", &e).into()),
    };
    let status = response.status();
    let body = cancellable(response.text(), check).await?.map_err(|e| JobError::from(unreachable("Deepgram", &e)))?;
    if !status.is_success() {
        return Err(http_error("Deepgram", status, &body).into());
    }
    progress(1.0);
    parse_deepgram(&body).map_err(JobError::from)
}

#[cfg(test)]
#[path = "cloud_tests.rs"]
mod tests;
