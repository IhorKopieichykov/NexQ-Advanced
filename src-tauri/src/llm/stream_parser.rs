// Sub-PRD 5: SSE parser + NDJSON parser utilities

use serde_json::Value;

use super::provider::StreamUsage;

/// Whether an object of a stream, in any provider's format, says that the text
/// was cut at the output limit.
pub fn cut_by_length(data: &Value) -> bool {
    let is = |path: &str, reason: &str| data.pointer(path).and_then(Value::as_str) == Some(reason);
    // OpenAI-compatible, Anthropic, Gemini, Ollama.
    is("/choices/0/finish_reason", "length")
        || is("/delta/stop_reason", "max_tokens")
        || is("/candidates/0/finishReason", "MAX_TOKENS")
        || is("/done_reason", "length")
}

/// Parses Server-Sent Events (SSE) format.
/// SSE lines look like: "data: {json...}" or "data: [DONE]"
pub struct SSEParser;

impl SSEParser {
    /// Parse a raw SSE chunk into individual data lines.
    /// Returns a list of parsed JSON values. Returns None for "[DONE]" signals.
    pub fn parse_chunk(chunk: &str) -> Vec<Option<Value>> {
        let mut results = Vec::new();

        for line in chunk.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(':') {
                // Empty line (event boundary) or comment
                continue;
            }

            if let Some(data) = line.strip_prefix("data:") {
                let data = data.trim();
                if data == "[DONE]" {
                    results.push(None);
                    continue;
                }
                if data.is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(data) {
                    Ok(val) => results.push(Some(val)),
                    Err(_) => {
                        // Not valid JSON yet, might be a partial line - skip
                    }
                }
            }
        }

        results
    }

    /// Extract token text from an OpenAI-compatible SSE data object.
    /// Path: choices[0].delta.content
    pub fn extract_openai_token(data: &Value) -> Option<String> {
        data.get("choices")
            .and_then(|c| c.get(0))
            .and_then(|choice| choice.get("delta"))
            .and_then(|delta| delta.get("content"))
            .and_then(|content| content.as_str())
            .map(|s| s.to_string())
    }

    /// The server's token count, which comes with the last chunk (that one may
    /// have no choices), when the server sends it.
    pub fn extract_openai_usage(data: &Value) -> Option<StreamUsage> {
        let usage = data.get("usage").filter(|usage| usage.is_object())?;
        let count = |path: &str| usage.pointer(path).and_then(Value::as_u64);
        let cached = count("/prompt_tokens_details/cached_tokens").unwrap_or(0);
        Some(StreamUsage {
            input_tokens: count("/prompt_tokens").unwrap_or(0).saturating_sub(cached),
            cache_read_tokens: cached,
            output_tokens: count("/completion_tokens")?,
            thinking_tokens: count("/completion_tokens_details/reasoning_tokens").unwrap_or(0),
            ..Default::default()
        })
    }

    /// Whether the model thinks in this chunk, apart from the answer's text.
    pub fn has_openai_thinking(data: &Value) -> bool {
        ["/choices/0/delta/reasoning_content", "/choices/0/delta/reasoning"]
            .iter()
            .any(|path| data.pointer(path).and_then(Value::as_str).is_some_and(|text| !text.is_empty()))
    }

    /// Extract token text from an Anthropic SSE content_block_delta event.
    /// Path: delta.text
    pub fn extract_anthropic_token(data: &Value) -> Option<String> {
        data.get("delta")
            .and_then(|delta| delta.get("text"))
            .and_then(|text| text.as_str())
            .map(|s| s.to_string())
    }

    /// Extract web search grounding sources from a Gemini SSE data object, if present.
    /// Path: candidates[0].groundingMetadata.groundingChunks[].web.{uri,title}
    pub fn extract_gemini_grounding(data: &Value) -> Vec<(String, String)> {
        data.get("candidates")
            .and_then(|c| c.get(0))
            .and_then(|candidate| candidate.get("groundingMetadata"))
            .and_then(|gm| gm.get("groundingChunks"))
            .and_then(|chunks| chunks.as_array())
            .map(|chunks| {
                chunks
                    .iter()
                    .filter_map(|chunk| {
                        let web = chunk.get("web")?;
                        let uri = web.get("uri")?.as_str()?.to_string();
                        let title = web
                            .get("title")
                            .and_then(|t| t.as_str())
                            .unwrap_or(&uri)
                            .to_string();
                        Some((title, uri))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Extract token text from a Gemini SSE data object.
    /// Path: candidates[0].content.parts[0].text
    pub fn extract_gemini_token(data: &Value) -> Option<String> {
        data.get("candidates")
            .and_then(|c| c.get(0))
            .and_then(|candidate| candidate.get("content"))
            .and_then(|content| content.get("parts"))
            .and_then(|parts| parts.get(0))
            .and_then(|part| part.get("text"))
            .and_then(|text| text.as_str())
            .map(|s| s.to_string())
    }
}

/// Parses Newline-Delimited JSON (NDJSON) format.
/// Each line is a separate JSON object.
pub struct NDJSONParser;

impl NDJSONParser {
    /// Parse a raw NDJSON chunk into JSON values.
    /// Each non-empty line should be a valid JSON object.
    pub fn parse_chunk(chunk: &str) -> Vec<Value> {
        let mut results = Vec::new();

        for line in chunk.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(line) {
                Ok(val) => results.push(val),
                Err(_) => {
                    // Partial line or invalid JSON - skip
                }
            }
        }

        results
    }

    /// Extract token text from an Ollama NDJSON object.
    /// Path: message.content
    pub fn extract_ollama_token(data: &Value) -> Option<String> {
        data.get("message")
            .and_then(|msg| msg.get("content"))
            .and_then(|content| content.as_str())
            .map(|s| s.to_string())
    }

    /// Check if an Ollama NDJSON object indicates the stream is done.
    /// Field: done == true
    pub fn is_ollama_done(data: &Value) -> bool {
        data.get("done")
            .and_then(|d| d.as_bool())
            .unwrap_or(false)
    }
}

/// A line buffer for incremental SSE/NDJSON parsing from byte streams.
/// Accumulates bytes until complete lines are available.
pub struct LineBuffer {
    buffer: String,
}

impl Default for LineBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl LineBuffer {
    pub fn new() -> Self {
        Self {
            buffer: String::new(),
        }
    }

    /// Push new bytes into the buffer and extract complete lines.
    pub fn push(&mut self, data: &str) -> Vec<String> {
        self.buffer.push_str(data);
        let mut lines = Vec::new();

        while let Some(pos) = self.buffer.find('\n') {
            let line = self.buffer[..pos].to_string();
            self.buffer = self.buffer[pos + 1..].to_string();
            lines.push(line);
        }

        lines
    }

    /// Get any remaining data in the buffer (for final flush).
    pub fn flush(&mut self) -> Option<String> {
        if self.buffer.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.buffer))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_provider_says_that_it_cut_the_text() {
        for cut in [
            json!({ "choices": [{ "delta": {}, "finish_reason": "length" }] }),
            json!({ "type": "message_delta", "delta": { "stop_reason": "max_tokens" } }),
            json!({ "candidates": [{ "finishReason": "MAX_TOKENS" }] }),
            json!({ "done": true, "done_reason": "length" }),
        ] {
            assert!(cut_by_length(&cut), "{cut}");
        }
        for whole in [
            json!({ "choices": [{ "delta": { "content": "length" }, "finish_reason": null }] }),
            json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }] }),
            json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" } }),
            json!({ "candidates": [{ "finishReason": "STOP" }] }),
            json!({ "done": true, "done_reason": "stop" }),
        ] {
            assert!(!cut_by_length(&whole), "{whole}");
        }
    }
}

#[cfg(test)]
mod usage_tests {
    use super::*;

    fn read(line: &str) -> Value {
        SSEParser::parse_chunk(line).remove(0).unwrap()
    }

    #[test]
    fn the_token_count_comes_with_a_chunk_without_choices() {
        let last = read(r#"data: {"choices":[],"usage":{"prompt_tokens":900,"completion_tokens":112,"prompt_tokens_details":{"cached_tokens":600},"completion_tokens_details":{"reasoning_tokens":12}}}"#);
        let usage = SSEParser::extract_openai_usage(&last).unwrap();
        assert_eq!((usage.input_tokens, usage.cache_read_tokens, usage.output_tokens, usage.thinking_tokens), (300, 600, 112, 12));
        assert_eq!(SSEParser::extract_openai_token(&last), None);
    }

    #[test]
    fn a_chunk_without_a_count_has_none() {
        for line in [r#"data: {"choices":[{"delta":{"content":"Yes"}}]}"#, r#"data: {"choices":[],"usage":null}"#, r#"data: {"usage":{}}"#] {
            assert_eq!(SSEParser::extract_openai_usage(&read(line)), None, "{line}");
        }
    }

    #[test]
    fn thinking_is_told_from_the_answer() {
        assert!(SSEParser::has_openai_thinking(&read(r#"data: {"choices":[{"delta":{"reasoning_content":"Hm"}}]}"#)));
        assert!(!SSEParser::has_openai_thinking(&read(r#"data: {"choices":[{"delta":{"content":"Yes","reasoning_content":""}}]}"#)));
    }
}
