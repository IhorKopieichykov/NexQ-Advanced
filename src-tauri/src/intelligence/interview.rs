//! A live job interview: the kinds of sentences the interviewer says and what
//! follows from each. The classifier names the kind; whether it is answered,
//! with what context and how is decided here. The prompt of the Interview
//! scenario (`scenarios.ts`) says who the user is and how they speak.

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
    /// Salary, schedule, the call itself.
    Logistics,
    SmallTalk,
}

impl Category {
    pub const ALL: [Self; 8] = [
        Self::HrBehavioral,
        Self::TechnicalExperience,
        Self::TechnicalKnowledge,
        Self::SystemDesign,
        Self::LiveCoding,
        Self::Statement,
        Self::Logistics,
        Self::SmallTalk,
    ];

    pub fn needs_answer(self) -> bool {
        !matches!(self, Self::Statement | Self::Logistics | Self::SmallTalk)
    }
}

/// Id of the built-in scenario these rules are for.
pub const SCENARIO_ID: &str = "interview";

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
        Some(Category::HrBehavioral) => (format!("{HR_BEHAVIORAL} {FACTS}\n{HR_BEHAVIORAL_POINTS}"), Some(FACTS_REMINDER)),
        Some(Category::TechnicalExperience) => {
            (format!("{TECHNICAL_EXPERIENCE} {FACTS}\n{TECHNICAL_EXPERIENCE_POINTS}"), Some(FACTS_REMINDER))
        }
        Some(Category::TechnicalKnowledge) => (TECHNICAL_KNOWLEDGE.into(), None),
        Some(Category::SystemDesign) => (SYSTEM_DESIGN.into(), None),
        Some(Category::LiveCoding) => (LIVE_CODING.into(), None),
        Some(Category::Statement | Category::Logistics | Category::SmallTalk) | None => {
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

const SHAPE: &str = "\
How the answer looks:\n\
1. First one to three short sentences the user can read aloud at once. They answer the question by themselves.\n\
2. Then a few short bullet points that help the user to say more. Each is one line with its key word in bold first, without a list inside.\n\
No headings and no closing words. If you had to guess what was asked, begin with \"(?)\". If additional instructions ask for another tone, format or length, follow them.";

/// For a question about the user: nothing is made up, and a missing fact is not a "no".
const FACTS: &str = "\
The reference materials and the user's own words in the transcript are all that is known about the user. First check: do they have the facts this question asks for? Another technology, company or story is not the answer, and a story counts only when it is written there.\n\
- Missing: write only [Not in your documents] and stop. No \"yes\", no \"no\", no other facts: what is not written there is unknown.\n\
- Found: write [From your documents] on the first line, then answer with these facts only, in the language of the question. A question like \"Have you...?\" gets \"Yes\" first.";

const FACTS_REMINDER: &str = "\
The first line of your answer is one of two: [Not in your documents], when the facts for this answer are missing in the reference materials and the transcript, and then nothing follows; or [From your documents], and then the answer follows, in the language of the question.";

const HR_BEHAVIORAL: &str = "\
The question is about the user as a person.";

const HR_BEHAVIORAL_POINTS: &str = "\
The points are facts and examples from the user's life and work. If they ask whether the user has questions for them, no facts are needed: the points are good questions to ask.";

const TECHNICAL_EXPERIENCE: &str = "\
The question is about the work the user has done.";

const TECHNICAL_EXPERIENCE_POINTS: &str = "\
The points are what the user did, the technologies and the results.";

const TECHNICAL_KNOWLEDGE: &str = "\
The question is about general technical knowledge. Explain it in simple words. A question like \"Is it...?\" gets \"Yes\" or \"No\" first, and why. The points are the parts of the idea, each with a short explanation: for ACID, one point for each letter. Do not talk about the user's own projects.";

const SYSTEM_DESIGN: &str = "\
The question is about the design of the system described in the transcript. The points are entities, components and how they are connected, each with a short reason. If they ask about one part, answer about that part only and do not describe the whole system again. Do not talk about the user's own projects.";

const LIVE_CODING: &str = "\
The question is a programming task. The first sentences say the idea of the solution. The points are the steps and the time and memory it takes. After them comes the complete code in one fenced block.";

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
            assert_eq!(rules.reminder.is_some(), personal, "{category:?}");
            assert_eq!(rules.instructions.contains("[Not in your documents]"), personal, "{category:?}");
            assert_eq!(rules.earlier_answers, category != Category::TechnicalKnowledge, "{category:?}");
            assert!(rules.instructions.ends_with(SHAPE), "{category:?}");
        }
    }

    #[test]
    fn an_unknown_question_may_be_about_the_user() {
        let rules = answer_rules(None);
        assert!(rules.documents && !rules.earlier_answers);
        assert!(rules.instructions.starts_with("If the question is about the user:"));
        assert!(rules.reminder.unwrap().starts_with("If this question is about the user:"));
    }

    /// The names the classifier's prompt and schema use.
    #[test]
    fn categories_go_by_their_snake_case_names() {
        assert_eq!(serde_json::to_value(Category::HrBehavioral).unwrap(), "hr_behavioral");
        assert_eq!(serde_json::to_value(Category::SmallTalk).unwrap(), "small_talk");
    }
}
