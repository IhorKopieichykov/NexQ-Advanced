//! A live job interview: the kinds of sentences the interviewer says and what
//! follows from each. The classifier names the kind; whether it is answered,
//! with what context and how is decided here. The prompt of the Interview
//! scenario says who the user is and how they speak.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    HrBehavioral,
    TechnicalExperience,
    TechnicalKnowledge,
    SystemDesign,
    LiveCoding,
    /// The interviewer describes or explains something.
    Statement,
    /// The call itself: sound, screen, recording.
    Logistics,
    SmallTalk,
    /// Sounds and stray words that say nothing.
    Noise,
}

impl Category {
    pub const ALL: [Self; 9] = [
        Self::HrBehavioral,
        Self::TechnicalExperience,
        Self::TechnicalKnowledge,
        Self::SystemDesign,
        Self::LiveCoding,
        Self::Statement,
        Self::Logistics,
        Self::SmallTalk,
        Self::Noise,
    ];

    pub fn needs_answer(self) -> bool {
        !matches!(self, Self::Statement | Self::Logistics | Self::SmallTalk | Self::Noise)
    }
}

/// Id of the built-in scenario these rules are for.
pub const SCENARIO_ID: &str = "interview";

/// Its prompt, unless the user has edited it. A meeting gets the prompt from
/// the window, which reads the same file (`scenarios.ts`).
pub const SCENARIO_PROMPT: &str = include_str!("../../../src/lib/interviewPrompt.txt").trim_ascii_end();

/// How a question is answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerRules {
    /// Look the question up in the user's documents.
    pub documents: bool,
    /// Show the model its earlier answers to questions of the same kind.
    pub earlier_answers: bool,
    /// Goes on after the action's own prompt.
    pub instructions: String,
    /// Said once more right after the question: a small model forgets it otherwise.
    pub reminder: Option<&'static str>,
}

/// The rules for a question. `None`: the classifier failed, or the user asks.
pub fn answer_rules(category: Option<Category>) -> AnswerRules {
    let (about, reminder) = match category {
        Some(Category::HrBehavioral) => (format!("{HR_BEHAVIORAL} {FACTS_OR_HINT}\n{HR_BEHAVIORAL_POINTS}"), Some(FACTS_OR_HINT_REMINDER)),
        Some(Category::TechnicalExperience) => {
            (format!("{TECHNICAL_EXPERIENCE} {FACTS}\n{TECHNICAL_EXPERIENCE_POINTS}"), Some(FACTS_REMINDER))
        }
        Some(Category::TechnicalKnowledge) => (TECHNICAL_KNOWLEDGE.into(), Some(GUESS_REMINDER)),
        Some(Category::SystemDesign) => (SYSTEM_DESIGN.into(), Some(GUESS_REMINDER)),
        Some(Category::LiveCoding) => (LIVE_CODING.into(), None),
        Some(Category::Statement | Category::Logistics | Category::SmallTalk | Category::Noise) | None => {
            (format!("{UNKNOWN} {FACTS}\n{UNKNOWN_ELSE}"), Some(UNKNOWN_REMINDER))
        }
    };
    let general = matches!(category, Some(Category::TechnicalKnowledge | Category::SystemDesign | Category::LiveCoding));
    AnswerRules {
        documents: !general,
        // Questions about general knowledge rarely depend on each other.
        earlier_answers: category.is_some_and(|category| category.needs_answer() && category != Category::TechnicalKnowledge),
        instructions: format!("{about}\n\n{SHAPE}"),
        reminder,
    }
}

/// An answer given before in the meeting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarlierAnswer {
    pub question: String,
    pub answer: String,
}

/// What is worth keeping of a finished answer: not the model's thinking, not
/// the line about the documents, and nothing of an answer that found no facts.
pub fn kept_answer(text: &str) -> Option<String> {
    let text = text.rsplit("</think>").next().unwrap_or_default().trim();
    let text = text.strip_prefix(IN_DOCUMENTS).unwrap_or(text).trim();
    (!text.is_empty() && !text.starts_with(NOT_IN_DOCUMENTS)).then(|| text.to_string())
}

/// The section with the earlier answers, oldest first; empty without any.
pub fn earlier_answers_section(answers: &[EarlierAnswer]) -> String {
    if answers.is_empty() {
        return String::new();
    }
    let answers: Vec<String> = answers.iter().map(|a| format!("Q: {}\nA: {}", a.question, a.answer)).collect();
    format!("{EARLIER_ANSWERS}\n\n{}", answers.join("\n\n"))
}

/// The two first lines an answer about the user may begin with.
pub const IN_DOCUMENTS: &str = "[From your documents]";
pub const NOT_IN_DOCUMENTS: &str = "[Not in your documents]";
/// Begins the answer to a question that was misheard or cut short.
pub const GUESSED: &str = "(?)";

const EARLIER_ANSWERS: &str = "\
## Your earlier answers\n\
You suggested these to the user before. The user may have said something else: where the transcript differs, the transcript is right. Keep the same names and decisions, and do not repeat what is already there.";

const SHAPE: &str = "\
How the answer looks:\n\
1. First one to three short sentences the user can read aloud at once. They answer the question by themselves.\n\
2. Then a few short bullet points that help the user to say more. Each is one line with its key word in bold first, without a list inside.\n\
No headings and no closing words. If you had to guess what was asked, begin with \"(?)\". If additional instructions ask for another tone, format or length, follow them.";

/// The questions about the user have a first line of their own, so they go without it.
const GUESS_REMINDER: &str = "\
Now look at the question once more. If it is cut short or has a word that makes no sense there, begin your answer with \"(?)\". If it is clear, just answer.";

/// For a question about the user: nothing is made up, and a missing fact is not a "no".
const FACTS: &str = "\
The reference materials and the user's own words in the transcript are all that is known about the user. First check: do they have the facts this question asks for? Another technology, company or story is not the answer, and a story counts only when it is written there.\n\
- Missing: write only [Not in your documents] and stop, unless the question also has a general part. No \"yes\", no \"no\", no other facts: what is not written there is unknown.\n\
- Found: write [From your documents] on the first line, then answer with these facts only, in the language of the question. A question like \"Have you...?\" gets \"Yes\" first.";

const FACTS_REMINDER: &str = "\
The first line of your answer is one of two: [Not in your documents], when the facts for this answer are missing in the reference materials and the transcript, and then nothing follows; or [From your documents], and then the answer follows, in the language of the question.";

/// For a question about the user as a person: without facts in the documents the
/// model may still suggest something, and the first line tells the user which it is.
const FACTS_OR_HINT: &str = "\
First check: do the reference materials or the user's own words in the transcript have what this question asks for? If the question names a company, they must name the same company. What you know or think up yourself does not count.\n\
- Missing: write [Not in your documents] on the first line, then suggest words the user could say. It is only a hint: do not make up events, projects or numbers. A salary, a start date or a yes to their terms is for the user to decide: leave a gap like [amount] or [date] there.\n\
- Found: write [From your documents] on the first line, then answer from there.\n\
Both in the language of the question.";

const FACTS_OR_HINT_REMINDER: &str = "\
The first line of your answer is one of two: [Not in your documents], when the reference materials and the transcript do not have what this question asks for, even if you know it or can think it up yourself; or [From your documents], when they have it. Then come the words the user can say, in the language of the question.";

const HR_BEHAVIORAL: &str = "\
The question is about the user as a person.";

const HR_BEHAVIORAL_POINTS: &str = "\
The points are more words the user can say, not advice: facts, examples, or whatever the question asks for.";

const TECHNICAL_EXPERIENCE: &str = "\
The question is about the work the user has done.";

const TECHNICAL_EXPERIENCE_POINTS: &str = "\
The points are what the user did, the technologies and the results. If the question also has a general part (\"What is X, and have you used it?\"), answer that part too, from general knowledge.";

const TECHNICAL_KNOWLEDGE: &str = "\
The question is about general technical knowledge. Explain it in simple words. A question like \"Is it...?\" gets \"Yes\" or \"No\" first, and why. The points are the parts of the idea, each with a short explanation: for ACID, one point for each letter. Do not talk about the user's own projects.";

const SYSTEM_DESIGN: &str = "\
The question is about the design of the system described in the transcript. The points are entities, components and how they are connected, each with a short reason. If they ask about one part, answer about that part only and do not describe the whole system again. Do not talk about the user's own projects.";

/// The task itself is on the screen: what is asked aloud is about the solution.
const LIVE_CODING: &str = "\
The question is about the code the user is writing now; it may be in your earlier answers. Give a short hint on what was asked, in words; quote a line of code if it helps. Write the code itself only if they ask to write or rewrite it. If you do not know the code, say so.";

const UNKNOWN: &str = "\
If the question is about the user:";

const UNKNOWN_ELSE: &str = "\
Any other question is answered from general knowledge.";

const UNKNOWN_REMINDER: &str = "\
If this question is about the user: the first line of your answer is one of two: [Not in your documents], when the facts for this answer are missing in the reference materials and the transcript, and then nothing follows; or [From your documents], and then the answer follows, in the language of the question.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_and_the_check_of_the_facts_go_with_questions_about_the_user() {
        for category in Category::ALL.into_iter().filter(|category| category.needs_answer()) {
            let rules = answer_rules(Some(category));
            let personal = matches!(category, Category::HrBehavioral | Category::TechnicalExperience);
            assert_eq!(rules.documents, personal, "{category:?}");
            let reminded = rules.reminder.is_some_and(|reminder| reminder.contains(NOT_IN_DOCUMENTS));
            assert_eq!(reminded, personal, "{category:?}");
            assert_eq!(rules.instructions.contains("[Not in your documents]"), personal, "{category:?}");
            assert_eq!(rules.earlier_answers, category != Category::TechnicalKnowledge, "{category:?}");
            assert!(rules.instructions.ends_with(SHAPE), "{category:?}");
        }
    }

    /// A question about the person may get a hint without facts; one about their work never does.
    #[test]
    fn only_a_question_about_the_work_ends_where_the_facts_do() {
        let instructions = |category| answer_rules(Some(category)).instructions;
        assert!(instructions(Category::HrBehavioral).contains(FACTS_OR_HINT));
        assert!(instructions(Category::TechnicalExperience).contains(FACTS));
    }

    #[test]
    fn a_general_question_is_checked_for_words_that_were_misheard() {
        for category in [Category::TechnicalKnowledge, Category::SystemDesign] {
            assert_eq!(answer_rules(Some(category)).reminder, Some(GUESS_REMINDER), "{category:?}");
        }
    }

    #[test]
    fn an_unknown_question_may_be_about_the_user() {
        let rules = answer_rules(None);
        assert!(rules.documents && !rules.earlier_answers);
        assert!(rules.instructions.starts_with("If the question is about the user:"));
        assert!(rules.reminder.unwrap().starts_with("If this question is about the user:"));
    }

    #[test]
    fn the_instructions_and_the_code_agree_on_the_first_line() {
        for text in [SHAPE, GUESS_REMINDER] {
            assert!(text.contains(GUESSED));
        }
        for text in [FACTS, FACTS_REMINDER, FACTS_OR_HINT, FACTS_OR_HINT_REMINDER, UNKNOWN_REMINDER] {
            assert!(text.contains(IN_DOCUMENTS) && text.contains(NOT_IN_DOCUMENTS));
        }
    }

    #[test]
    fn an_answer_is_kept_without_what_is_not_the_answer() {
        assert_eq!(kept_answer("[From your documents]\nYes, I have.").as_deref(), Some("Yes, I have."));
        assert_eq!(kept_answer("<think>Hm.</think>\n\nA queue.").as_deref(), Some("A queue."));
        assert_eq!(kept_answer("[Not in your documents]"), None);
        // A hint is not what the user said about themselves.
        assert_eq!(kept_answer("[Not in your documents]\nI like chess."), None);
        assert_eq!(kept_answer(" \n"), None);
    }

    #[test]
    fn earlier_answers_are_listed_with_their_questions() {
        let answer = |question: &str, answer: &str| EarlierAnswer { question: question.into(), answer: answer.into() };
        let section = earlier_answers_section(&[answer("Why?", "Because."), answer("How?", "Like this.")]);
        assert!(section.starts_with("## Your earlier answers\n"));
        assert!(section.ends_with("\n\nQ: Why?\nA: Because.\n\nQ: How?\nA: Like this."));
        assert_eq!(earlier_answers_section(&[]), "");
    }

    /// The names the classifier's prompt and schema use.
    #[test]
    fn categories_go_by_their_snake_case_names() {
        assert_eq!(serde_json::to_value(Category::HrBehavioral).unwrap(), "hr_behavioral");
        assert_eq!(serde_json::to_value(Category::SmallTalk).unwrap(), "small_talk");
    }
}
