//! Lets the model evals (`evals/`) use the app's own code: the prompts, the
//! context and the request are the ones of a meeting, never a copy. It has no
//! prompts, rules or expected answers of its own.
//!
//! One JSON request per line on stdin, one JSON reply per line on stdout:
//! - `{"id": 1, "method": "info"}`
//! - `{"id": 2, "method": "models", "params": {"model": {...}}}`: what its server has
//! - `{"id": 3, "method": "classify", "params": {"model": {...}, "case": {...}}}`
//!
//! A reply is `{"id", "result"}` or `{"id", "error"}`. An error means that the
//! model was not reached or failed; a reply nobody can read is a result. The
//! bridge ends when stdin is closed.

use std::error::Error;
use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};

use nexq_lib::intelligence::interview::{answer_rules, Category};
use nexq_lib::llm::ProviderType;
use nexq_lib::pipeline::questions::classifier::{message, Dialogue, LlmClassifier};
use nexq_lib::pipeline::questions::model::{ClassifierModel, ModelConfig};
use nexq_lib::pipeline::questions::queue::Verdict;
use nexq_lib::pipeline::questions::sentences::Sentence;
use nexq_lib::pipeline::questions::settings::ClassifierSettings;
use nexq_lib::pipeline::side::turns::{TurnEvent, TurnKind};
use nexq_lib::pipeline::side::Party;

/// When the judged sentence is ready; the talk is placed before it.
const NOW_MS: u64 = 1_000_000_000;

#[derive(Deserialize)]
struct Request {
    id: u64,
    #[serde(flatten)]
    call: Call,
}

#[derive(Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
enum Call {
    Info,
    Models { model: Model },
    Classify { model: Model, case: ClassifierCase },
}

#[derive(Deserialize)]
struct Model {
    provider: ProviderType,
    model: String,
    base_url: Option<String>,
}

impl From<Model> for ModelConfig {
    fn from(model: Model) -> Self {
        Self {
            provider: model.provider,
            base_url: model.base_url,
            model: model.model,
        }
    }
}

#[derive(Deserialize)]
struct ClassifierCase {
    talk: Vec<Line>,
    previous: Option<String>,
    target: String,
}

/// Something said before the judged sentence.
#[derive(Deserialize)]
struct Line {
    who: Speaker,
    /// Seconds before the judged sentence.
    ago: u64,
    text: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Speaker {
    You,
    Them,
}

impl From<Speaker> for Party {
    fn from(speaker: Speaker) -> Self {
        match speaker {
            Speaker::You => Party::You,
            Speaker::Them => Party::Them,
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    for line in std::io::stdin().lock().lines() {
        let request: Request = serde_json::from_str(&line?)?;
        let reply = match answer(request.call).await {
            Ok(result) => json!({ "id": request.id, "result": result }),
            Err(error) => json!({ "id": request.id, "error": error.to_string() }),
        };
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{reply}")?;
        stdout.flush()?;
    }
    Ok(())
}

async fn answer(call: Call) -> Result<Value, Box<dyn Error>> {
    match call {
        Call::Info => Ok(info()),
        Call::Models { model } => models(model).await,
        Call::Classify { model, case } => classify(model, case).await,
    }
}

/// What the evals would otherwise have to repeat from the code.
fn info() -> Value {
    let categories = Category::ALL.map(|category| {
        let needs_answer = category.needs_answer();
        let rules = answer_rules(Some(category));
        json!({
            "name": category,
            "needs_answer": needs_answer,
            "documents": needs_answer && rules.documents,
            "earlier_answers": needs_answer && rules.earlier_answers,
        })
    });
    let unknown = answer_rules(None);
    json!({
        "categories": categories,
        "no_category": { "documents": unknown.documents, "earlier_answers": unknown.earlier_answers },
        "classifier": ClassifierSettings::default(),
    })
}

/// The ids of the models on the server of `model`.
async fn models(model: Model) -> Result<Value, Box<dyn Error>> {
    let client =
        ClassifierModel::new(model.into(), &json!({})).map_err(|error| format!("{error:?}"))?;
    let found = client
        .list_models()
        .await
        .map_err(|error| format!("{error:?}"))?;
    Ok(found.into_iter().map(|model| model.id).collect())
}

async fn classify(model: Model, case: ClassifierCase) -> Result<Value, Box<dyn Error>> {
    let classifier =
        LlmClassifier::new(model.into(), None, None).map_err(|error| format!("{error:?}"))?;
    let user = message(&case.target, &context(&case), case.previous.as_deref());
    let started = Instant::now();
    let trial = classifier.try_out(&user).await?;
    let took_ms = started.elapsed().as_millis() as u64;
    let verdict = trial.judgement.map(|judged| judged.verdict(&case.target));
    Ok(json!({
        "system": classifier.system(),
        "user": user,
        "reply": trial.reply,
        "category": trial.judgement.map(|judged| judged.category),
        "continues": trial.judgement.map(|judged| judged.continues),
        "answers": matches!(verdict, Some(Verdict::Answer(_))),
        "took_ms": took_ms,
        "tokens": { "input": trial.stats.prompt_tokens, "output": trial.stats.completion_tokens },
    }))
}

/// The talk as the classifier of a meeting sees it, each line a turn of its own.
fn context(case: &ClassifierCase) -> String {
    let window = Duration::from_secs(ClassifierSettings::default().window_seconds);
    let mut dialogue = Dialogue::new(window);
    for (turn_id, line) in (1..).zip(&case.talk) {
        let said_ms = NOW_MS.saturating_sub(line.ago.saturating_mul(1000));
        let event = TurnEvent {
            party: line.who.into(),
            turn_id,
            kind: TurnKind::Ended,
            text: line.text.clone(),
            start_ms: said_ms,
            end_ms: None,
            confirmed: None,
        };
        dialogue.apply(&event, said_ms);
    }
    dialogue.before(&Sentence {
        id: 1,
        party: Party::Them,
        turn_id: case.talk.len() as u64 + 1,
        text: case.target.clone(),
        span: 0..case.target.len(),
        turn_start_ms: NOW_MS,
        ready_at_ms: NOW_MS,
        spoken_ms: None,
    })
}
