//! The classifier of the sentences: what the local model is asked, what talk it
//! is shown and how its reply is read. The instructions come first and never
//! change during a meeting, so the server can reuse its work on them; what
//! changes follows, the judged sentence last.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::pipeline::side::turns::TurnEvent;
use crate::pipeline::side::Party;

use super::model::{ClassifierModel, ModelConfig, SetupError};
use super::queue::{Classifier, ClassifyError, Judgement, Question};
use super::sentences::Sentence;

/// Time one call gets.
pub const TIMEOUT: Duration = Duration::from_secs(2);
/// Talk shown before the judged sentence, unless the user sets another.
pub const WINDOW: Duration = Duration::from_secs(60);
/// The newest queued questions the model may replace.
const SHOWN_QUESTIONS: usize = 3;
/// Turns remembered; far more than any window holds.
const KEPT_TURNS: usize = 200;

/// The part of the instructions the user may rewrite.
pub const DEFAULT_PROMPT: &str = r#"You listen to a live job interview. "Them" is the interviewer, "You" is the candidate you help.
Decide whether the TARGET sentence is something the candidate would want a hint for. A hint helps where the answer needs substance.

ANSWER:
- technical questions, system design, coding and practical tasks
- experience, projects, past jobs and employers, "tell me about yourself"
- behavioral questions, strengths and weaknesses, conflicts, difficult bugs
- motivation, reasons for leaving, why this company, what the candidate knows about it
- "do you have any questions for us?"
- follow-ups and clarifications of any of these, however short
- requests phrased as statements ("I'd like to hear how you...", "Walk me through...")

DO NOT ANSWER:
- salary expectations, start date, schedule, work format, location, even when asked directly (only if nothing else is asked)
- "can you hear me?", "do you see my screen?", organizing the call
- small talk, greetings, thanks, reactions such as "great" or "I see"
- the interviewer describing the company, team, role or process without asking anything
- rhetorical questions the interviewer answers themselves

When in doubt, answer: a needless hint is better than a missed question. A sentence that mixes a skipped topic with an answered one is answered."#;

/// The part that describes the data, always between the user's two texts: the
/// code depends on it.
const FORMAT: &str = r#"

Input: CONTEXT is the talk before the sentence. QUEUE lists questions already sent for an answer. TARGET is the sentence to judge; judge only it.

Reply in JSON:
- "shouldAnswer": true or false. When false, give nothing else.
- "question": the question to answer, in the language of the TARGET. The speech recognizer often cuts one sentence into pieces: a period may appear in the middle of a question. If the TARGET starts with a preposition, a conjunction or another word that cannot open a question on its own, it is the end of the previous Them line: write both as one sentence, with every word of both. Otherwise repeat the TARGET unchanged. Never invent details.
- "replaces": the numbers of the QUEUE entries that are earlier pieces of this same sentence. A separate question is never replaced. Usually []."#;

/// Shown after the description of the data; the user may rewrite them too.
pub const DEFAULT_EXAMPLES: &str = r#"CONTEXT: Them: Can you explain how you would.
QUEUE: 1. Can you explain how you would.
TARGET: Scale a database for writes?
{"shouldAnswer": true, "question": "Can you explain how you would scale a database for writes?", "replaces": [1]}

CONTEXT: Them: How would you test a service.
QUEUE: 1. How would you test a service.
TARGET: With many external dependencies?
{"shouldAnswer": true, "question": "How would you test a service with many external dependencies?", "replaces": [1]}

CONTEXT: Them: What is a deadlock?
QUEUE: 1. What is a deadlock?
TARGET: Have you used Kubernetes?
{"shouldAnswer": true, "question": "Have you used Kubernetes?", "replaces": []}

CONTEXT: (none)
QUEUE: (empty)
TARGET: What notice period do you have, and have you led a team?
{"shouldAnswer": true, "question": "What notice period do you have, and have you led a team?", "replaces": []}

CONTEXT: (none)
QUEUE: (empty)
TARGET: We are a team of twelve people.
{"shouldAnswer": false}"#;

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "shouldAnswer": { "type": "boolean" },
            "question": { "type": "string" },
            "replaces": { "type": "array", "items": { "type": "integer" } }
        },
        "required": ["shouldAnswer"],
        "additionalProperties": false
    })
}

pub struct LocalClassifier {
    model: ClassifierModel,
    system: String,
}

impl LocalClassifier {
    /// `prompt` and `examples` are the user's own texts; the default without one.
    pub fn new(
        config: ModelConfig,
        prompt: Option<&str>,
        examples: Option<&str>,
    ) -> Result<Self, SetupError> {
        let own = |text: Option<&str>| text.filter(|t| !t.trim().is_empty()).map(str::to_owned);
        let prompt = own(prompt).unwrap_or_else(|| DEFAULT_PROMPT.into());
        let examples = own(examples).unwrap_or_else(|| DEFAULT_EXAMPLES.into());
        Ok(Self {
            model: ClassifierModel::new(config, &schema())?,
            system: format!("{prompt}{FORMAT}\n\nExamples\n{examples}"),
        })
    }

    /// Load the model and have it read the instructions before the first sentence.
    pub async fn warm_up(&self) -> Result<(), ClassifyError> {
        self.model
            .complete(&self.system, &message("Hello.", "", &[]))
            .await
            .map(drop)
    }
}

#[async_trait]
impl Classifier for LocalClassifier {
    async fn classify(
        &self,
        sentence: &str,
        context: &str,
        queued: &[Question],
    ) -> Result<Option<Judgement>, ClassifyError> {
        let shown = &queued[queued.len().saturating_sub(SHOWN_QUESTIONS)..];
        let user = message(sentence, context, shown);
        let reply = self.model.complete(&self.system, &user).await?;
        read(&reply, sentence, shown)
    }
}

fn message(sentence: &str, context: &str, queued: &[Question]) -> String {
    let context = if context.is_empty() {
        "(none)"
    } else {
        context
    };
    let mut queue: Vec<String> = queued
        .iter()
        .enumerate()
        .map(|(index, question)| format!("{}. {}", index + 1, question.text))
        .collect();
    if queue.is_empty() {
        queue.push("(empty)".into());
    }
    format!(
        "CONTEXT:\n{context}\n\nQUEUE:\n{}\n\nTARGET: {sentence}",
        queue.join("\n")
    )
}

fn read(
    reply: &str,
    sentence: &str,
    shown: &[Question],
) -> Result<Option<Judgement>, ClassifyError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reply {
        should_answer: bool,
        #[serde(default)]
        question: String,
        #[serde(default)]
        replaces: Vec<usize>,
    }
    // Some models wrap the object in a code fence.
    let object = reply
        .find('{')
        .zip(reply.rfind('}'))
        .and_then(|(from, to)| reply.get(from..=to))
        .ok_or(ClassifyError::InvalidReply)?;
    let reply: Reply = serde_json::from_str(object).map_err(|_| ClassifyError::InvalidReply)?;
    if !reply.should_answer {
        return Ok(None);
    }
    let question = match reply.question.trim() {
        "" => sentence,
        text => text,
    };
    let replaces = shown
        .iter()
        .enumerate()
        .filter(|(index, _)| reply.replaces.contains(&(index + 1)))
        .map(|(_, queued)| queued.id.clone())
        .collect();
    Ok(Some(Judgement {
        question: question.into(),
        replaces,
    }))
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
