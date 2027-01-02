//! The prompt of an answer, put together in one place for a meeting, the tests
//! in Settings and the model evals. Everything comes in ready: loading the
//! settings, searching the documents and sending the request happen outside.
//!
//! - The system message has all the instructions: what kind of meeting it is,
//!   the action's own prompt and what the kind of the question adds to it, the
//!   user's instructions, the spelling of names, how to read the documents.
//! - The user message has the data, and the question last.

use crate::context::excerpt_rules;
use crate::llm::provider::LLMMessage;
use crate::vocabulary::with_spelling_reference;

use super::asked::{Asked, HEARD_NOTE};
use super::asker;
use super::interview::{earlier_answers_section, AnswerRules, EarlierAnswer};
use super::prompt_templates::{get_system_prompt, whole_meeting_prompt};

/// What a prompt is made of. What is left out (see `Default`) is not in it.
#[derive(Debug, Clone, Copy, Default)]
pub struct AnswerParts<'a> {
    pub mode: &'a str,
    /// The action's own prompt; the mode's template without one.
    pub action_prompt: Option<&'a str>,
    /// What the kind of the question changes, in an interview.
    pub rules: Option<&'a AnswerRules>,
    /// What kind of meeting this is.
    pub scenario_prompt: &'a str,
    /// What the meeting's scenario wants in a summary; for a summary only.
    pub summary_prompt: Option<&'a str>,
    /// The user's custom instructions and the workspace's.
    pub instructions: &'a str,
    /// Names and terms as the user spells them.
    pub vocabulary: &'a [String],
    /// Talking points, documents and excerpts, each fenced with `nonce`.
    pub documents: &'a [String],
    pub nonce: &'a str,
    /// The brief, the memory and the notes of the running meeting. They say
    /// themselves how to read them.
    pub live_extras: &'a str,
    pub transcript: &'a str,
    /// Oldest first; used when `rules` ask for them.
    pub earlier_answers: &'a [EarlierAnswer],
    /// The body of the "Who asked" section (see `asker.rs`).
    pub asker: &'a str,
    pub question: Option<&'a Asked>,
}

/// The system and the user message of a request.
pub fn answer_messages(parts: &AnswerParts) -> Vec<LLMMessage> {
    let message = |role: &str, content| LLMMessage { role: role.into(), content };
    vec![message("system", system_message(parts)), message("user", user_message(parts))]
}

fn system_message(parts: &AnswerParts) -> String {
    let action_prompt = with_rules(parts.mode, parts.action_prompt, parts.rules);
    let mut prompt = prompt_in_scenario(parts.mode, action_prompt.as_deref(), parts.scenario_prompt, parts.summary_prompt);
    if !parts.instructions.is_empty() {
        prompt = format!("{prompt}\n\nAdditional Instructions: {}", parts.instructions);
    }
    // The same text all meeting long, so a cached prefix stays valid.
    prompt = with_spelling_reference(prompt, parts.vocabulary);
    if given(parts.documents).next().is_some() {
        prompt = format!("{prompt}\n\n{}", excerpt_rules(parts.nonce));
    }
    prompt
}

/// What changes least comes first, so the start stays the same from one question to the next.
fn user_message(parts: &AnswerParts) -> String {
    let mut sections = Vec::new();
    let materials: Vec<&str> = given(parts.documents).chain(some(parts.live_extras)).collect();
    if !materials.is_empty() {
        sections.push(format!("## Reference Materials\n{}\n", materials.join("\n\n")));
    }
    if let Some(transcript) = some(parts.transcript) {
        sections.push(format!("## Meeting Transcript (Recent)\n{transcript}\n"));
    }
    if parts.rules.is_some_and(|rules| rules.earlier_answers) && !parts.earlier_answers.is_empty() {
        sections.push(format!("{}\n", earlier_answers_section(parts.earlier_answers)));
    }
    if let Some(question) = parts.question {
        if let Some(asker) = some(parts.asker.trim()) {
            sections.push(format!("{}\n{asker}\n", asker::HEADER));
        }
        sections.push(match question {
            Asked::ByUser(text) => format!("## User's Question\n{text}\n"),
            Asked::ByThem(text) => format!("## Detected Question\n{HEARD_NOTE}\n\n{text}\n"),
        });
        if let Some(reminder) = parts.rules.and_then(|rules| rules.reminder) {
            sections.push(format!("{reminder}\n"));
        }
    }
    sections.join("\n")
}

fn some(text: &str) -> Option<&str> {
    (!text.is_empty()).then_some(text)
}

fn given(blocks: &[String]) -> impl Iterator<Item = &str> {
    blocks.iter().map(String::as_str).filter(|block| !block.trim().is_empty())
}

/// The action's prompt with what the interview's rules add to it.
pub fn with_rules(mode: &str, action_prompt: Option<&str>, rules: Option<&AnswerRules>) -> Option<String> {
    let Some(rules) = rules else { return action_prompt.map(str::to_string) };
    let prompt = action_prompt.unwrap_or_else(|| get_system_prompt(mode));
    Some(format!("{prompt}\n\n{}", rules.instructions))
}

/// What the model is told to do: the action's own prompt, else the summary prompt of the
/// meeting's scenario (a summary only), else the template of a whole-meeting action, else the live
/// scenario's, else the mode's template. The live scenario outlives its meeting, so without the
/// third step a summary made after one got the scenario's prompt, which says nothing about a summary
/// or its language (#306).
fn task_prompt<'a>(mode: &str, action_prompt: Option<&'a str>, scenario_prompt: &'a str, summary_prompt: Option<&'a str>) -> &'a str {
    action_prompt
        .or(summary_prompt)
        .or_else(|| whole_meeting_prompt(mode))
        .or(some(scenario_prompt))
        .unwrap_or_else(|| get_system_prompt(mode))
}

/// The task, and above it what kind of meeting this is, as a Claude session already has it in its
/// system prompt. Never for a whole-meeting action, never without a scenario prompt, and not when the
/// action has no prompt of its own (the scenario's prompt then already is the task).
fn prompt_in_scenario(mode: &str, action_prompt: Option<&str>, scenario_prompt: &str, summary_prompt: Option<&str>) -> String {
    let task = task_prompt(mode, action_prompt, scenario_prompt, summary_prompt);
    if scenario_prompt.trim().is_empty() || whole_meeting_prompt(mode).is_some() || task == scenario_prompt {
        return task.to_string();
    }
    format!(
        "{scenario_prompt}\n\n## Your task now\n{task}\n\nThe text above \"Your task now\" says what kind of meeting this is. The task decides what to write and how long it is."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intelligence::prompt_templates as p;

    const TASK: &str = "Answer the question in two sentences.";

    fn rules(earlier_answers: bool) -> AnswerRules {
        AnswerRules { documents: true, earlier_answers, instructions: "RULES".into(), reminder: Some("REMINDER") }
    }

    fn system(parts: &AnswerParts) -> String {
        answer_messages(parts)[0].content.clone()
    }

    fn user(parts: &AnswerParts) -> String {
        answer_messages(parts)[1].content.clone()
    }

    fn by_them() -> Asked {
        Asked::ByThem("Why this role?".into())
    }

    /// Every part in its place, word for word. The texts of the parts are free to change; this is not.
    #[test]
    fn every_part_has_its_place() {
        let messages = answer_messages(&AnswerParts {
            mode: "Assist",
            action_prompt: Some("TASK"),
            rules: Some(&rules(true)),
            scenario_prompt: "SCENARIO",
            summary_prompt: None,
            instructions: "CUSTOM",
            vocabulary: &["NexQ".into()],
            documents: &["POINT".into(), " ".into(), "EXCERPT".into()],
            nonce: "CODE",
            live_extras: "BRIEF",
            transcript: "[Them]: Hi",
            earlier_answers: &[EarlierAnswer { question: "How?".into(), answer: "Like this.".into() }],
            asker: "Asked by: Ann",
            question: Some(&by_them()),
        });
        assert_eq!(messages.iter().map(|message| message.role.as_str()).collect::<Vec<_>>(), ["system", "user"]);
        let spelling = crate::vocabulary::spelling_reference(&["NexQ".into()]);
        let reading = excerpt_rules("CODE");
        assert_eq!(
            messages[0].content,
            format!(
                "SCENARIO\n\n\
                 ## Your task now\nTASK\n\nRULES\n\n\
                 The text above \"Your task now\" says what kind of meeting this is. The task decides what to write and how long it is.\n\n\
                 Additional Instructions: CUSTOM\n\n\
                 {spelling}\n\n\
                 {reading}"
            )
        );
        let earlier = earlier_answers_section(&[EarlierAnswer { question: "How?".into(), answer: "Like this.".into() }]);
        assert_eq!(
            messages[1].content,
            format!(
                "## Reference Materials\nPOINT\n\nEXCERPT\n\nBRIEF\n\n\
                 ## Meeting Transcript (Recent)\n[Them]: Hi\n\n\
                 {earlier}\n\n\
                 ## Who asked\nAsked by: Ann\n\n\
                 ## Detected Question\n{HEARD_NOTE}\n\nWhy this role?\n\n\
                 REMINDER\n"
            )
        );
    }

    #[test]
    fn a_part_that_is_left_out_leaves_no_trace() {
        let parts = AnswerParts { mode: "Assist", question: Some(&Asked::ByUser("Why this role?".into())), ..Default::default() };
        assert_eq!(system(&parts), p::ASSIST_PROMPT);
        assert_eq!(user(&parts), "## User's Question\nWhy this role?\n");
    }

    /// The extras of a meeting come with rules of their own.
    #[test]
    fn only_documents_bring_the_rules_for_reading_them() {
        let extras = AnswerParts { mode: "Assist", nonce: "CODE", live_extras: "BRIEF", ..Default::default() };
        assert!(user(&extras).contains("## Reference Materials\nBRIEF\n"));
        assert!(!system(&extras).contains("CODE"));
        let documents = AnswerParts { documents: &["EXCERPT".into()], ..extras };
        assert!(system(&documents).ends_with(&excerpt_rules("CODE")));
    }

    #[test]
    fn earlier_answers_are_shown_only_to_the_kinds_of_questions_that_need_them() {
        let earlier = [EarlierAnswer { question: "How?".into(), answer: "Like this.".into() }];
        let question = by_them();
        let shown = |rules: Option<&AnswerRules>| {
            user(&AnswerParts { mode: "Assist", rules, earlier_answers: &earlier, question: Some(&question), ..Default::default() }).contains("Like this.")
        };
        assert!(shown(Some(&rules(true))));
        assert!(!shown(Some(&rules(false))));
        assert!(!shown(None));
    }

    #[test]
    fn who_asked_and_the_reminder_need_a_question() {
        let rules = rules(false);
        let parts = AnswerParts { mode: "Assist", rules: Some(&rules), transcript: "[Them]: Hi", asker: "Asked by: Ann", ..Default::default() };
        assert_eq!(user(&parts), "## Meeting Transcript (Recent)\n[Them]: Hi\n");
    }

    #[test]
    fn the_rules_go_on_after_the_actions_prompt() {
        let rules = rules(false);
        assert_eq!(with_rules("Assist", Some(TASK), None).as_deref(), Some(TASK));
        assert_eq!(with_rules("Assist", None, None), None);
        assert_eq!(with_rules("Assist", Some(TASK), Some(&rules)).unwrap(), format!("{TASK}\n\nRULES"));
        assert_eq!(with_rules("Assist", None, Some(&rules)).unwrap(), format!("{}\n\nRULES", p::ASSIST_PROMPT));
    }

    /// A summary made right after a live meeting was asked for with the scenario's prompt.
    #[test]
    fn the_live_scenario_never_replaces_the_prompt_of_a_whole_meeting_action() {
        assert_eq!(task_prompt("MeetingSummary", None, "SCENARIO", None), p::MEETING_SUMMARY_PROMPT);
        assert_eq!(task_prompt("ActionItemsExtraction", None, "SCENARIO", None), p::ACTION_ITEMS_EXTRACTION_PROMPT);
        assert_eq!(task_prompt("MeetingAsk", None, "SCENARIO", None), p::MEETING_ASK_PROMPT);
        assert_eq!(task_prompt("MeetingSummary", Some("MINE"), "SCENARIO", None), "MINE");
        assert_eq!(task_prompt("Assist", None, "SCENARIO", None), "SCENARIO");
        assert_eq!(task_prompt("Assist", None, "", None), p::ASSIST_PROMPT);
    }

    /// The stateless route: the summary prompt of the meeting's scenario is used, an action config of the
    /// user's own comes first, and no scenario text ever reaches another mode.
    #[test]
    fn the_stateless_route_writes_a_summary_with_the_meetings_scenario_prompt() {
        let composed = p::scenario_summary_prompt("MeetingSummary", Some("Write study notes.")).unwrap();
        assert_eq!(task_prompt("MeetingSummary", None, "LIVE", Some(&composed)), composed);
        assert_ne!(composed, p::MEETING_SUMMARY_PROMPT);
        assert_eq!(task_prompt("MeetingSummary", Some("MINE"), "LIVE", Some(&composed)), "MINE");
        // a blank or missing scenario text is the standard summary
        let blank = p::scenario_summary_prompt("MeetingSummary", Some("  "));
        assert_eq!(task_prompt("MeetingSummary", None, "LIVE", blank.as_deref()), p::MEETING_SUMMARY_PROMPT);
        // another mode never composes it, so nothing changes for it
        let other = p::scenario_summary_prompt("Assist", Some("Write study notes."));
        assert_eq!(task_prompt("Assist", None, "LIVE", other.as_deref()), "LIVE");
    }

    /// The scenario says what kind of meeting this is; the action's own prompt stays the task.
    #[test]
    fn a_live_answer_gets_the_scenario_prompt_above_the_task() {
        for mode in ["Assist", "custom_1"] {
            let prompt = prompt_in_scenario(mode, Some(TASK), "You help in a lecture.", None);
            assert!(prompt.starts_with(&format!("You help in a lecture.\n\n## Your task now\n{TASK}\n\n")), "{mode}");
        }
    }

    #[test]
    fn nothing_is_composed_without_a_scenario_prompt() {
        // missing or blank: the action prompt alone
        assert_eq!(prompt_in_scenario("Assist", Some(TASK), "", None), TASK);
        assert_eq!(prompt_in_scenario("Assist", Some(TASK), " \n\t ", None), TASK);
        // an action with no prompt of its own and no scenario: the mode's template
        assert_eq!(prompt_in_scenario("Assist", None, "", None), p::ASSIST_PROMPT);
    }

    #[test]
    fn a_whole_meeting_action_is_never_composed() {
        for mode in ["MeetingSummary", "ActionItemsExtraction", "BookmarkSuggestions", "MeetingAsk"] {
            assert_eq!(prompt_in_scenario(mode, Some(TASK), "SCENARIO", None), TASK, "{mode}");
        }
        assert_eq!(prompt_in_scenario("MeetingSummary", None, "SCENARIO", None), p::MEETING_SUMMARY_PROMPT);
        let summary = p::scenario_summary_prompt("MeetingSummary", Some("Write study notes.")).unwrap();
        assert_eq!(prompt_in_scenario("MeetingSummary", None, "SCENARIO", Some(&summary)), summary);
    }

    /// An action with no prompt of its own already is the scenario's prompt: it is not said twice.
    #[test]
    fn the_scenario_prompt_is_not_repeated_when_it_already_is_the_prompt() {
        assert_eq!(prompt_in_scenario("Assist", None, "SCENARIO", None), "SCENARIO");
    }
}
