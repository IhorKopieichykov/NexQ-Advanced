//! The classifier of the sentences: what the local model is asked, what talk it
//! is shown and how its reply is read. The instructions come first and never
//! change during a meeting, so the server can reuse its work on them; what
//! changes follows, the judged sentence last.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::intelligence::interview::Category;
use crate::llm::provider::{CompletionStats, LLMError};
use crate::pipeline::side::turns::TurnEvent;
use crate::pipeline::side::Party;

use super::model::{ClassifierModel, ModelConfig, SetupError};
use super::queue::{Classifier, ClassifyError, Judgement};
use super::sentences::Sentence;
use super::settings::ClassifierSettings;

/// Time one call gets.
pub const TIMEOUT: Duration = Duration::from_secs(2);
/// Talk shown before the judged sentence, unless the user sets another.
pub const WINDOW: Duration = Duration::from_secs(60);
/// Turns remembered; far more than any window holds.
const KEPT_TURNS: usize = 200;

/// The part of the instructions the user may rewrite.
pub const DEFAULT_PROMPT: &str = r#"You listen to a live job interview. "Them" is the interviewer, "You" is the candidate.
Name the category of the TARGET sentence. The candidate gets a hint only for the first five categories.

The TARGET asks the candidate for something, as a question or as a request ("Walk me through...", "I'd like to hear..."):
- hr_behavioral: about the candidate as a person: "tell me about yourself", motivation, reasons for leaving, strengths and weaknesses, conflicts, teamwork, what they know about the company, "do you have any questions for us?"; also their terms: salary, notice period, start date, working hours, office or remote, relocation
- technical_experience: about the work the candidate has done: any project (the last one, the best one), what they did in their last job, tasks, decisions, difficult bugs, "have you worked with X?", "how well do you know X?"
- technical_knowledge: general technical knowledge, not tied to a described system or to the candidate's past: "what is X?", differences, how something works, how to solve a typical problem
- system_design: how the candidate would build or model a described system: its database, entities, components, scaling, failures; also short questions about the parts of that system
- live_coding: write or fix code, solve a small programming task ("return the longest word"), or any question about the code or solution being discussed: complexity, memory, edge cases, "why this way?", "what would you improve?"

The TARGET asks for nothing that needs a hint:
- statement: the interviewer describes or explains: a task, a system, its rules, steps and requirements ("The customer can...", "If they agree, we...", "We also need to..."), their company, team and tools ("We use..."), the process, what comes next in the call
- logistics: organizing the call itself: "can you hear me?", "do you see my screen?", "are you ready?", recording, a break
- small_talk: greetings, thanks, reactions such as "great" or "I see", weekend, weather
- noise: a sound or a stray word that says nothing by itself, whatever was asked before it: "3.", "Three.", "First.", "Next.", "Mhmm.", "Aha.", "Hmm.", "Uh...", "Oh!", "Hahaha.", "Угу.", "Ой."

Rules:
- A sentence that only tells how a system works is a statement, even right after a question about that system. The question is not asked again.
- A sentence with a question mark is not a statement.
- A short follow-up has the category of the question it follows.
- A sentence with two topics, one of them salary or schedule, has the category of the other one.
- A question with two parts, one of them about the candidate's own work ("and have you done it?"), is technical_experience.
- If the TARGET may be asking for something, choose one of the first five categories."#;

/// The part that describes the data, always between the user's two texts: the
/// code depends on it.
const FORMAT: &str = r#"

Input: CONTEXT is the talk before the sentence. PREVIOUS is the last sentence of Them before it. TARGET is the sentence to judge; judge only it.

Reply in JSON:
- "category": one of the names above. For the rest of a cut sentence, the category of both pieces read as one sentence.
- "continues": true when the TARGET is the rest of the PREVIOUS sentence. The speech recognizer often cuts one sentence in two, with a period or a question mark in the middle: the TARGET then makes no sense alone and usually starts with a preposition, a conjunction or the object of the PREVIOUS verb. Read the two together: one sentence means true. A TARGET that is complete alone is false, even about the same topic."#;

/// Shown after the description of the data; the user may rewrite them too.
pub const DEFAULT_EXAMPLES: &str = r#"CONTEXT: Them: Can you explain how you would.
PREVIOUS: Can you explain how you would.
TARGET: Scale a database for writes?
{"category": "technical_knowledge", "continues": true}

CONTEXT: Them: Imagine a hotel booking service. How would you store the bookings?
PREVIOUS: How would you store the bookings?
TARGET: If a guest cancels, we return the money.
{"category": "statement", "continues": false}

CONTEXT: Them: Imagine a hotel booking service. If a guest cancels, we return the money.
PREVIOUS: If a guest cancels, we return the money.
TARGET: How would you avoid double bookings?
{"category": "system_design", "continues": false}

CONTEXT: Them: What is a deadlock?
PREVIOUS: What is a deadlock?
TARGET: Have you used Kubernetes?
{"category": "technical_experience", "continues": false}

CONTEXT: You: I like to test my code.
Them: Which libraries did you use.
PREVIOUS: Which libraries did you use.
TARGET: In that service?
{"category": "technical_experience", "continues": true}

CONTEXT: Them: What is the difference.
PREVIOUS: What is the difference.
TARGET: Between a stack and a queue.
{"category": "technical_knowledge", "continues": true}

CONTEXT: (none)
PREVIOUS: (none)
TARGET: What notice period do you have, and have you used Terraform?
{"category": "technical_experience", "continues": false}

CONTEXT: Them: We need a search for our shop.
PREVIOUS: We need a search for our shop.
TARGET: How would you build it, and did you do that before?
{"category": "technical_experience", "continues": false}

CONTEXT: (none)
PREVIOUS: (none)
TARGET: Describe the project you worked on before this one.
{"category": "technical_experience", "continues": false}

CONTEXT: (none)
PREVIOUS: (none)
TARGET: We are a team of twelve people.
{"category": "statement", "continues": false}"#;

fn schema() -> Value {
    // The category first: whether the sentence goes on is judged better after it.
    json!({
        "type": "object",
        "properties": {
            "category": { "type": "string", "enum": Category::ALL },
            "continues": { "type": "boolean" }
        },
        "required": ["category", "continues"],
        "additionalProperties": false
    })
}

/// What the model said to one [`message`].
pub struct Trial {
    /// As it is.
    pub reply: String,
    /// When there is one in the reply.
    pub judgement: Option<Judgement>,
    pub stats: CompletionStats,
}

pub struct LlmClassifier {
    model: ClassifierModel,
    system: String,
}

impl LlmClassifier {
    /// `prompt` and `examples` are the user's own texts; the default without one.
    pub fn new(
        config: ModelConfig,
        prompt: Option<&str>,
        examples: Option<&str>,
    ) -> Result<Self, SetupError> {
        let own = |text: Option<&str>| text.filter(|t| !t.trim().is_empty()).map(str::to_owned);
        let prompt = own(prompt).unwrap_or_else(|| DEFAULT_PROMPT.into());
        let examples = own(examples).unwrap_or_else(|| DEFAULT_EXAMPLES.into());
        let system = format!("{prompt}{FORMAT}\n\nExamples\n{examples}");
        log::debug!("Classifier instructions:\n{system}");
        Ok(Self { model: ClassifierModel::new(config, &schema())?, system })
    }

    /// As the user set it up, for a meeting: its transcript stays on this machine.
    pub fn from_settings(settings: &ClassifierSettings) -> Result<Self, SetupError> {
        let config = ModelConfig {
            provider: settings.provider.clone(),
            base_url: None,
            model: settings.model.clone(),
        };
        Self::for_a_meeting(config, settings.prompt.as_deref(), settings.examples.as_deref())
    }

    fn for_a_meeting(
        config: ModelConfig,
        prompt: Option<&str>,
        examples: Option<&str>,
    ) -> Result<Self, SetupError> {
        let on_this_machine = config.is_on_this_machine();
        let classifier = Self::new(config, prompt, examples)?;
        if on_this_machine { Ok(classifier) } else { Err(SetupError::RemoteAddress) }
    }

    /// The instructions, the same for every sentence.
    pub fn system(&self) -> &str {
        &self.system
    }

    /// Asks about one [`message`] once, for the test in Settings and the evals.
    pub async fn try_out(&self, message: &str) -> Result<Trial, LLMError> {
        let turn = self.model.reply(&self.system, message).await?;
        Ok(Trial { judgement: read(&turn.text).ok(), reply: turn.text, stats: turn.stats })
    }
}

#[async_trait]
impl Classifier for LlmClassifier {
    /// Load the model and have it read the instructions before the first sentence.
    async fn warm_up(&self) -> Result<(), ClassifyError> {
        self.model
            .complete(&self.system, &message("Hello.", "", None))
            .await
            .map(drop)
    }

    async fn classify(
        &self,
        sentence: &str,
        context: &str,
        previous: Option<&str>,
    ) -> Result<Judgement, ClassifyError> {
        let user = message(sentence, context, previous);
        log::debug!("Classifier request:\n{user}");
        let reply = self.model.complete(&self.system, &user).await?;
        log::debug!("Classifier reply: {reply}");
        read(&reply)
    }
}

/// What the model is shown for a sentence.
pub fn message(sentence: &str, context: &str, previous: Option<&str>) -> String {
    let context = if context.is_empty() {
        "(none)"
    } else {
        context
    };
    let previous = previous.unwrap_or("(none)");
    format!("CONTEXT:\n{context}\n\nPREVIOUS: {previous}\n\nTARGET: {sentence}")
}

fn read(reply: &str) -> Result<Judgement, ClassifyError> {
    // Some models wrap the object in a code fence.
    let object = reply
        .find('{')
        .zip(reply.rfind('}'))
        .and_then(|(from, to)| reply.get(from..=to))
        .ok_or(ClassifyError::InvalidReply)?;
    serde_json::from_str(object).map_err(|_| ClassifyError::InvalidReply)
}

struct Turn {
    party: Party,
    start_ms: u64,
    /// When it last changed.
    seen_ms: u64,
    text: String,
}

/// Both sides' talk, for the context of a sentence.
pub struct Dialogue {
    window: Duration,
    turns: BTreeMap<u64, Turn>,
}

impl Dialogue {
    pub fn new(window: Duration) -> Self {
        Self {
            window,
            turns: BTreeMap::new(),
        }
    }

    pub fn set_window(&mut self, window: Duration) {
        self.window = window;
    }

    pub fn apply(&mut self, event: &TurnEvent, now_ms: u64) {
        // An update without words says nothing about what was heard before.
        if event.text.is_empty() {
            return;
        }
        // The end of a turn repeats its text, possibly much later.
        let seen_ms = match self.turns.get(&event.turn_id) {
            Some(turn) if turn.text == event.text => turn.seen_ms,
            _ => now_ms,
        };
        self.turns.insert(
            event.turn_id,
            Turn {
                party: event.party,
                start_ms: event.start_ms,
                seen_ms,
                text: event.text.clone(),
            },
        );
        while self.turns.len() > KEPT_TURNS {
            self.turns.pop_first();
        }
    }

    /// The talk of the window before `sentence`, a line for each turn, its own
    /// turn's earlier words included.
    pub fn before(&self, sentence: &Sentence) -> String {
        let cutoff = sentence
            .ready_at_ms
            .saturating_sub(self.window.as_millis() as u64);
        let mut lines: Vec<(u64, u64, Party, &str)> = self
            .turns
            .iter()
            .filter_map(|(&id, turn)| {
                let text = if id == sentence.turn_id {
                    turn.text.get(..sentence.span.start).unwrap_or_default()
                } else if turn.seen_ms >= cutoff {
                    &turn.text
                } else {
                    ""
                };
                let text = text.trim();
                (!text.is_empty()).then_some((turn.start_ms, id, turn.party, text))
            })
            .collect();
        lines.sort_by_key(|&(start_ms, id, ..)| (start_ms, id));
        lines
            .iter()
            .map(|&(.., party, text)| {
                let who = if party == Party::You { "You" } else { "Them" };
                format!("{who}: {text}")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests;
