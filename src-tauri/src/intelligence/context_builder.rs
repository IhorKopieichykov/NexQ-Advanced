// Sub-PRD 6: Assemble prompt per template with context resources
//
// Architecture: UNIVERSAL, data-driven prompt builder.
// - System message = per-action editable system prompt + composed instructions (tone/format/length/custom).
//   This is the ONLY instruction the LLM receives. Configured entirely from the settings page.
// - User message = data sections ONLY, each controlled by a per-action toggle:
//   1. Reference Materials (RAG chunks) — controlled by `include_context`
//   2. Meeting Transcript — controlled by `include_transcript`, windowed by caller
//      then, in an interview, the model's earlier answers of the same kind (see `interview.rs`)
//   3. Who asked — the asker's name and what workspace memory says about them (live answers only; see `asker.rs`)
//   4. The question, once: the user's own words, or one heard from the other side (see `asked.rs`),
//      and under it what its answer must not forget (`reminder`, see `interview.rs`)
//
// NO hardcoded per-mode instructions. Custom actions work identically to built-in ones.

use crate::llm::provider::LLMMessage;

use super::asked::{Asked, HEARD_NOTE};

/// Builds the full prompt (list of LLMMessages) sent to the LLM.
/// Universal builder — no hardcoded per-mode logic. All behavior is driven
/// by the per-action config from the settings page.
pub struct ContextBuilder;

impl Default for ContextBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl ContextBuilder {
    pub fn new() -> Self {
        Self
    }

    /// Build prompt with per-action configuration flags.
    ///
    /// The caller (intelligence_commands.rs) resolves all settings:
    /// - system_prompt: per-action editable prompt + composed instructions
    /// - include_context: whether RAG chunks appear in user message
    /// - include_transcript: whether transcript appears in user message
    /// - asker: the "Who asked" section body (empty: none), shown only next to a question
    /// - transcript windowing and RAG top_k are applied BEFORE calling this
    /// - temperature is passed separately to the LLM provider
    // Every argument is a separate input; a parameter struct would only restate them.
    #[allow(clippy::too_many_arguments)]
    pub fn build_prompt_with_config(
        &self,
        system_prompt: &str,
        transcript_text: &str,
        question: Option<&Asked>,
        context_text: &str,
        include_context: bool,
        include_transcript: bool,
        earlier_answers: &str,
        asker: &str,
        reminder: Option<&str>,
    ) -> Vec<LLMMessage> {
        let mut messages: Vec<LLMMessage> = Vec::new();

        // 1. System prompt — the ONLY instruction.
        // Already contains: per-action editable prompt + composed instructions
        // (tone/format/length/custom text) if `include_custom_instructions` is on.
        // This is fully configurable from the settings page.
        messages.push(LLMMessage {
            role: "system".to_string(),
            content: system_prompt.to_string(),
        });

        // 2. User message — ONLY data sections, NO hardcoded instructions.
        // Each section is independently togglable per action.
        let mut user_parts: Vec<String> = Vec::new();

        // RAG chunks (controlled by `includeRagChunks` per-action toggle)
        // top_k filtering already applied by caller before reaching here
        if include_context && !context_text.is_empty() {
            user_parts.push(format!(
                "## Reference Materials\n{}\n",
                context_text
            ));
        }

        // Transcript (controlled by `includeTranscript` per-action toggle)
        // Window filtering already applied by caller (per-action or global window)
        if include_transcript && !transcript_text.is_empty() {
            user_parts.push(format!(
                "## Meeting Transcript (Recent)\n{}\n",
                transcript_text
            ));
        }

        if !earlier_answers.is_empty() {
            user_parts.push(format!("{earlier_answers}\n"));
        }

        // Who asked: right before the question it belongs to, after the transcript, so the
        // text before it stays the same from one question to the next.
        if !asker.trim().is_empty() && question.is_some() {
            user_parts.push(format!("{}\n{}\n", super::asker::HEADER, asker.trim()));
        }

        match question {
            Some(Asked::ByUser(text)) => user_parts.push(format!("## User's Question\n{text}\n")),
            Some(Asked::ByThem(text)) => user_parts.push(format!("## Detected Question\n{HEARD_NOTE}\n\n{text}\n")),
            None => {}
        }
        if let Some(reminder) = reminder.filter(|_| question.is_some()) {
            user_parts.push(format!("{reminder}\n"));
        }

        let user_content = user_parts.join("\n");
        messages.push(LLMMessage {
            role: "user".to_string(),
            content: user_content,
        });

        messages
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user_message(asker: &str, question: Option<Asked>) -> String {
        let messages = ContextBuilder::new().build_prompt_with_config(
            "system", "[00:01] Them: Why this role?", question.as_ref(), "", false, true, "", asker, None,
        );
        messages[1].content.clone()
    }

    fn by_them() -> Option<Asked> {
        Some(Asked::ByThem("Why this role?".into()))
    }

    fn by_user() -> Option<Asked> {
        Some(Asked::ByUser("Why this role?".into()))
    }

    #[test]
    fn who_asked_sits_between_the_transcript_and_the_question() {
        let msg = user_message("Asked by: Alice", by_them());
        let transcript = msg.find("## Meeting Transcript").unwrap();
        let who = msg.find("## Who asked\nAsked by: Alice").unwrap();
        let question = msg.find("## Detected Question").unwrap();
        assert!(transcript < who && who < question);
    }

    #[test]
    fn a_question_from_the_other_side_is_given_once_and_may_be_incomplete() {
        let msg = user_message("", by_them());
        assert!(msg.ends_with(&format!("## Detected Question\n{HEARD_NOTE}\n\nWhy this role?\n")));
        assert!(!msg.contains("User's Question"));
    }

    #[test]
    fn the_users_question_is_given_once_as_theirs() {
        // byte for byte what a request without an asker (a private meeting, a past one) always got
        assert_eq!(
            user_message("", by_user()),
            "## Meeting Transcript (Recent)\n[00:01] Them: Why this role?\n\n## User's Question\nWhy this role?\n"
        );
    }

    #[test]
    fn earlier_answers_come_between_the_transcript_and_the_question() {
        let messages = ContextBuilder::new().build_prompt_with_config(
            "system", "Them: Hi", by_them().as_ref(), "", false, true, "## Earlier", "", None,
        );
        let at = |text: &str| messages[1].content.find(text).unwrap();
        assert!(at("Them: Hi") < at("## Earlier") && at("## Earlier") < at("## Detected Question"));
    }

    #[test]
    fn the_reminder_is_the_last_thing_the_model_reads() {
        let build = |question: Option<Asked>| {
            let builder = ContextBuilder::new();
            let messages = builder.build_prompt_with_config("system", "Them: Hi", question.as_ref(), "", false, true, "", "", Some("Check it."));
            messages[1].content.clone()
        };
        assert!(build(by_them()).ends_with("Why this role?\n\nCheck it.\n"));
        assert!(!build(None).contains("Check it."));
    }

    #[test]
    fn the_asker_needs_a_question_in_the_prompt() {
        assert!(!user_message("Asked by: Alice", None).contains("Who asked"));
    }
}
