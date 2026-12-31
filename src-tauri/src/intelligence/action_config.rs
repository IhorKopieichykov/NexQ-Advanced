use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use super::prompt_templates;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionConfig {
    pub id: String,
    pub name: String,
    pub mode: String,
    pub visible: bool,
    pub system_prompt: String,
    pub is_default_prompt: bool,

    pub include_transcript: bool,
    pub include_rag_chunks: bool,
    pub include_custom_instructions: bool,
    pub include_detected_question: bool,

    /// Enable provider-native web search/grounding for this action (Gemini google_search, OpenRouter :online).
    #[serde(default)]
    pub web_search: bool,

    pub transcript_window_seconds: Option<u64>,
    pub rag_top_k: Option<usize>,
    pub temperature: Option<f64>,

    pub is_built_in: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct GlobalDefaults {
    pub transcript_window_seconds: u64,
    pub rag_top_k: usize, // Legacy: retained for deserialization of old configs. Superseded by RagConfig.top_k.
    pub temperature: f64,
    pub question_detection: bool,
    pub auto_trigger: bool,
    /// As it was saved; see [`GlobalDefaults::answers_at_once`].
    pub parallel_answers: usize,
}

/// The most answers of a meeting written at once.
pub const MAX_PARALLEL_ANSWERS: usize = 5;

impl GlobalDefaults {
    /// Whether the questions of a meeting are answered on their own: without
    /// Question Detection there are none.
    pub fn auto_answer(&self) -> bool {
        self.question_detection && self.auto_trigger
    }

    /// How many answers of a meeting may be written at once.
    pub fn answers_at_once(&self) -> usize {
        self.parallel_answers.clamp(1, MAX_PARALLEL_ANSWERS)
    }
}

impl Default for GlobalDefaults {
    fn default() -> Self {
        Self {
            transcript_window_seconds: 300,
            rag_top_k: 5,
            temperature: 0.3,
            question_detection: true,
            auto_trigger: true,
            parallel_answers: 1,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct InstructionPresets {
    pub tone: Option<String>,
    pub format: Option<String>,
    pub length: Option<String>,
    pub opinion: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct AllActionConfigs {
    pub global_defaults: GlobalDefaults,
    pub custom_instructions: String,
    pub instruction_presets: InstructionPresets,
    pub actions: HashMap<String, ActionConfig>,
}

impl AllActionConfigs {
    /// Saved settings carry the built-in prompts as they were when they were saved. One nobody
    /// edited gets today's text, or a fix to a prompt never reaches people with saved settings.
    pub fn refresh_default_prompts(&mut self) {
        let defaults = Self::default();
        for (mode, action) in self.actions.iter_mut().filter(|(_, a)| a.is_built_in && a.is_default_prompt) {
            if let Some(current) = defaults.actions.get(mode) {
                action.system_prompt = current.system_prompt.clone();
            }
        }
    }
}

impl Default for AllActionConfigs {
    fn default() -> Self {
        let mut actions = HashMap::new();

        actions.insert(
            "Assist".to_string(),
            ActionConfig {
                id: "Assist".to_string(),
                name: "Assist".to_string(),
                mode: "Assist".to_string(),
                visible: true,
                system_prompt: prompt_templates::ASSIST_PROMPT.to_string(),
                is_default_prompt: true,
                include_transcript: true,
                include_rag_chunks: true,
                include_custom_instructions: true,
                include_detected_question: true,
                web_search: false,
                transcript_window_seconds: None,
                rag_top_k: None,
                temperature: None,

                is_built_in: true,
            },
        );

        actions.insert(
            "WhatToSay".to_string(),
            ActionConfig {
                id: "WhatToSay".to_string(),
                name: "Say".to_string(),
                mode: "WhatToSay".to_string(),
                visible: false,
                system_prompt: prompt_templates::WHAT_TO_SAY_PROMPT.to_string(),
                is_default_prompt: true,
                include_transcript: true,
                include_rag_chunks: false,
                include_custom_instructions: true,
                include_detected_question: true,
                web_search: false,
                transcript_window_seconds: Some(60),
                rag_top_k: None,
                temperature: None,

                is_built_in: true,
            },
        );

        actions.insert(
            "Shorten".to_string(),
            ActionConfig {
                id: "Shorten".to_string(),
                name: "Short".to_string(),
                mode: "Shorten".to_string(),
                visible: false,
                system_prompt: prompt_templates::SHORTEN_PROMPT.to_string(),
                is_default_prompt: true,
                include_transcript: true,
                include_rag_chunks: false,
                include_custom_instructions: true,
                include_detected_question: true,
                web_search: false,
                transcript_window_seconds: Some(30),
                rag_top_k: None,
                temperature: None,

                is_built_in: true,
            },
        );

        actions.insert(
            "FollowUp".to_string(),
            ActionConfig {
                id: "FollowUp".to_string(),
                name: "F/U".to_string(),
                mode: "FollowUp".to_string(),
                visible: false,
                system_prompt: prompt_templates::FOLLOW_UP_PROMPT.to_string(),
                is_default_prompt: true,
                include_transcript: true,
                include_rag_chunks: false,
                include_custom_instructions: true,
                include_detected_question: false,
                web_search: false,
                transcript_window_seconds: None,
                rag_top_k: None,
                temperature: None,

                is_built_in: true,
            },
        );

        actions.insert(
            "Recap".to_string(),
            ActionConfig {
                id: "Recap".to_string(),
                name: "Recap".to_string(),
                mode: "Recap".to_string(),
                visible: false,
                system_prompt: prompt_templates::RECAP_PROMPT.to_string(),
                is_default_prompt: true,
                include_transcript: true,
                include_rag_chunks: false,
                include_custom_instructions: false,
                include_detected_question: false,
                web_search: false,
                transcript_window_seconds: Some(0), // 0 = all transcript
                rag_top_k: None,
                temperature: None,

                is_built_in: true,
            },
        );

        actions.insert(
            "AskQuestion".to_string(),
            ActionConfig {
                id: "AskQuestion".to_string(),
                name: "Ask".to_string(),
                mode: "AskQuestion".to_string(),
                visible: false,
                system_prompt: prompt_templates::ASK_QUESTION_PROMPT.to_string(),
                is_default_prompt: true,
                include_transcript: true,
                include_rag_chunks: true,
                include_custom_instructions: true,
                include_detected_question: false,
                web_search: true,
                transcript_window_seconds: None,
                rag_top_k: None,
                temperature: None,

                is_built_in: true,
            },
        );

        actions.insert(
            "ActionItemsExtraction".to_string(),
            ActionConfig {
                id: "ActionItemsExtraction".to_string(),
                name: "Actions".to_string(),
                mode: "ActionItemsExtraction".to_string(),
                visible: false, // Internal mode — not shown in overlay action bar
                system_prompt: prompt_templates::ACTION_ITEMS_EXTRACTION_PROMPT.to_string(),
                is_default_prompt: true,
                include_transcript: true,
                include_rag_chunks: false,
                include_custom_instructions: false,
                include_detected_question: false,
                web_search: false,
                transcript_window_seconds: Some(0), // 0 = all transcript (need full meeting)
                rag_top_k: None,
                temperature: Some(0.1), // Low temperature for structured JSON output
                is_built_in: true,
            },
        );

        actions.insert(
            "BookmarkSuggestions".to_string(),
            ActionConfig {
                id: "BookmarkSuggestions".to_string(),
                name: "Bookmarks".to_string(),
                mode: "BookmarkSuggestions".to_string(),
                visible: false, // Internal mode — not shown in overlay action bar
                system_prompt: prompt_templates::BOOKMARK_SUGGESTIONS_PROMPT.to_string(),
                is_default_prompt: true,
                include_transcript: true,
                include_rag_chunks: false,
                include_custom_instructions: false,
                include_detected_question: false,
                web_search: false,
                transcript_window_seconds: Some(0), // 0 = all transcript (need full meeting)
                rag_top_k: None,
                temperature: Some(0.1), // Low temperature for structured JSON output
                is_built_in: true,
            },
        );

        Self {
            global_defaults: GlobalDefaults::default(),
            custom_instructions: String::new(),
            instruction_presets: InstructionPresets::default(),
            actions,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new install finds questions, answers them, and shows Assist alone.
    #[test]
    fn new_installs_answer_questions_and_show_assist_alone() {
        let configs = AllActionConfigs::default();
        assert!(configs.global_defaults.auto_answer());
        let shown: Vec<_> = configs.actions.values().filter(|a| a.visible).map(|a| a.mode.as_str()).collect();
        assert_eq!(shown, ["Assist"]);
    }

    #[test]
    fn a_saved_default_prompt_gets_todays_text_and_an_edited_one_stays() {
        let mut configs = AllActionConfigs::default();
        for mode in ["Recap", "Assist", "ActionItemsExtraction"] {
            configs.actions.get_mut(mode).unwrap().system_prompt = "saved long ago".into();
        }
        configs.actions.get_mut("Assist").unwrap().is_default_prompt = false;
        let mut custom = configs.actions["Recap"].clone();
        custom.is_built_in = false;
        configs.actions.insert("custom_1".into(), custom);
        configs.refresh_default_prompts();
        assert_eq!(configs.actions["Recap"].system_prompt, prompt_templates::RECAP_PROMPT);
        assert_eq!(configs.actions["ActionItemsExtraction"].system_prompt, prompt_templates::ACTION_ITEMS_EXTRACTION_PROMPT);
        assert_eq!(configs.actions["Assist"].system_prompt, "saved long ago");
        assert_eq!(configs.actions["custom_1"].system_prompt, "saved long ago");
    }

    /// Configs saved before the setting existed: Auto-Answer off used to hide
    /// the question cards too, and now keeps them.
    #[test]
    fn saved_configs_without_question_detection_turn_it_on() {
        let defaults: GlobalDefaults = serde_json::from_str(r#"{"autoTrigger":false}"#).unwrap();
        assert!(defaults.question_detection);
        assert!(!defaults.auto_trigger, "a saved choice stays");
        assert_eq!(defaults.answers_at_once(), 1);
    }

    #[test]
    fn the_number_of_answers_at_once_stays_in_its_bounds() {
        let at_once = |saved: usize| GlobalDefaults { parallel_answers: saved, ..Default::default() }.answers_at_once();
        assert_eq!([0, 1, 3, 5, 99].map(at_once), [1, 1, 3, MAX_PARALLEL_ANSWERS, MAX_PARALLEL_ANSWERS]);
        // The window offers as many.
        let window = include_str!("../../../src/stores/aiActionsStore.ts");
        assert!(window.contains(&format!("MAX_PARALLEL_ANSWERS = {MAX_PARALLEL_ANSWERS};")));
    }
}
