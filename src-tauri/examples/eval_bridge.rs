//! Lets the model evals (`evals/`) use the app's own code: the prompts, the
//! context and the request are the ones of a meeting, never a copy. It has no
//! prompts, rules or expected answers of its own.
//!
//! One JSON request per line on stdin, one JSON reply per line on stdout:
//! - `{"id": 1, "method": "info"}`
//! - `{"id": 2, "method": "models", "params": {"model": {...}}}`: what its server has
//! - `{"id": 3, "method": "classify", "params": {"model": {...}, "case": {...}}}`
//! - `{"id": 4, "method": "answer", "params": {"model": {...}, "case": {...}}}`
//!
//! A reply is `{"id", "result"}` or `{"id", "error"}`. An error means that the
//! model was not reached or failed; a reply nobody can read is a result. The
//! bridge ends when stdin is closed.

use std::error::Error;
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};

use nexq_lib::intelligence::action_config::AllActionConfigs;
use nexq_lib::intelligence::answer_prompt::{answer_messages, AnswerParts};
use nexq_lib::intelligence::asked::Asked;
use nexq_lib::intelligence::context_scope::TranscriptWindow;
use nexq_lib::intelligence::interview::{self, answer_rules, Category, EarlierAnswer};
use nexq_lib::intelligence::{live_lines, ANSWER_MAX_TOKENS, ANSWER_TIME_LIMIT};
use nexq_lib::llm::provider::{GenerationParams, LLMMessage, TokenSink};
use nexq_lib::llm::{create_provider, ProviderConfig, ProviderType};
use nexq_lib::pipeline::questions::classifier::{message, Dialogue, LlmClassifier};
use nexq_lib::pipeline::questions::model::{ClassifierModel, ModelConfig};
use nexq_lib::pipeline::questions::queue::Verdict;
use nexq_lib::pipeline::questions::sentences::Sentence;
use nexq_lib::pipeline::questions::settings::ClassifierSettings;
use nexq_lib::pipeline::side::turns::{TurnEvent, TurnKind};
use nexq_lib::pipeline::side::Party;
use nexq_lib::rag::prompt_builder::build_fenced_rag_context;
use nexq_lib::rag::search::ScoredChunk;

/// When the judged sentence is ready; the talk is placed before it.
const NOW_MS: u64 = 1_000_000_000;
/// The action that answers the questions of a meeting.
const ASSIST: &str = "Assist";
/// Marks the excerpts in the prompt. The app makes a new code each time it
/// starts; here the same case must have the same prompt.
const DOCUMENT_CODE: &str = "0123456789ab";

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
    Answer { model: Model, case: AnswerCase },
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

#[derive(Deserialize)]
struct AnswerCase {
    /// `None`: the classifier failed.
    category: Option<Category>,
    talk: Vec<Line>,
    question: String,
    excerpts: Vec<Excerpt>,
    earlier_answers: Vec<Earlier>,
}

#[derive(Deserialize)]
struct Excerpt {
    source: String,
    text: String,
}

#[derive(Deserialize)]
struct Earlier {
    question: String,
    answer: String,
}

/// Something said before the judged sentence or the question.
#[derive(Deserialize)]
struct Line {
    who: Speaker,
    /// Seconds before it.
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
        Call::Answer { model, case } => answer_question(model, case).await,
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
        "answers": {
            "max_tokens": ANSWER_MAX_TOKENS,
            "time_limit_ms": ANSWER_TIME_LIMIT.as_millis() as u64,
            "markers": {
                "in_documents": interview::IN_DOCUMENTS,
                "not_in_documents": interview::NOT_IN_DOCUMENTS,
                "unsure": interview::GUESSED,
            },
        },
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

/// An answer as the queue of a meeting asks for it, with the settings of a new install.
async fn answer_question(model: Model, case: AnswerCase) -> Result<Value, Box<dyn Error>> {
    let settings = AllActionConfigs::default().settings_of(ASSIST);
    let messages = answer_prompt(&case);
    let [system, user] = messages.as_slice() else { return Err("the prompt is not two messages".into()) };
    let prompt = json!({ "system": system.content, "user": user.content });

    let config: ProviderConfig = serde_json::from_value(json!({
        "provider_type": model.provider.as_str(),
        "base_url": model.base_url,
        "thinking": "off",
    }))?;
    let provider = create_provider(&config)?;
    let params = GenerationParams {
        temperature: Some(settings.temperature),
        max_tokens: Some(ANSWER_MAX_TOKENS),
        silent: true,
        ..Default::default()
    };
    let written = Arc::new(Mutex::new(String::new()));
    let first_token = Arc::new(OnceLock::new());
    let started = Instant::now();
    let sink: TokenSink = {
        let (written, first_token) = (written.clone(), first_token.clone());
        Arc::new(move |token: &str| {
            first_token.get_or_init(|| started.elapsed().as_millis() as u64);
            written.lock().unwrap().push_str(token);
        })
    };
    let stats = provider.stream_completion(messages, &model.model, params, app()?, Some(sink)).await?;
    let took_ms = started.elapsed().as_millis() as u64;
    let usage = stats.usage.unwrap_or_default();
    let text = written.lock().unwrap().clone();
    Ok(json!({
        "system": prompt["system"],
        "user": prompt["user"],
        "text": text,
        "truncated": stats.truncated,
        "first_token_ms": first_token.get(),
        "took_ms": took_ms,
        "tokens": { "input": usage.input_tokens + usage.cache_read_tokens, "output": usage.output_tokens },
    }))
}

fn answer_prompt(case: &AnswerCase) -> Vec<LLMMessage> {
    let settings = AllActionConfigs::default().settings_of(ASSIST);
    let window = TranscriptWindow::Seconds(settings.transcript_window_seconds);
    let (transcript, _) = live_lines::prompt_text(&lines(case).to_string(), window, false, 0);
    let chunks: Vec<ScoredChunk> = case.excerpts.iter().enumerate().map(|(index, excerpt)| chunk(index, excerpt)).collect();
    let earlier: Vec<EarlierAnswer> = case
        .earlier_answers
        .iter()
        .map(|one| EarlierAnswer { question: one.question.clone(), answer: one.answer.clone() })
        .collect();
    answer_messages(&AnswerParts {
        mode: ASSIST,
        action_prompt: settings.system_prompt.as_deref(),
        rules: Some(&answer_rules(case.category)),
        scenario_prompt: interview::SCENARIO_PROMPT,
        documents: &[build_fenced_rag_context(&chunks, DOCUMENT_CODE)],
        nonce: DOCUMENT_CODE,
        transcript: &transcript,
        earlier_answers: &earlier,
        question: Some(&Asked::ByThem(case.question.clone())),
        ..Default::default()
    })
}

/// The talk as a meeting keeps it. The question is its last line.
fn lines(case: &AnswerCase) -> Value {
    let line = |who: Party, ago: u64, text: &str| {
        json!({ "text": text, "speaker": who.speaker(), "timestamp_ms": NOW_MS.saturating_sub(ago.saturating_mul(1000)) })
    };
    let talk = case.talk.iter().map(|one| line(one.who.into(), one.ago, &one.text));
    talk.chain([line(Party::Them, 0, &case.question)]).collect()
}

fn chunk(index: usize, excerpt: &Excerpt) -> ScoredChunk {
    ScoredChunk {
        chunk_id: index.to_string(),
        text: excerpt.text.trim_end().to_owned(),
        score: 1.0,
        normalized_score: 1.0,
        source_file: excerpt.source.clone(),
        chunk_index: index,
        source_type: "file".into(),
    }
}

/// The app without its windows: a provider wants one to tell them about the
/// stream. It is made when the first answer needs it.
fn app() -> Result<tauri::AppHandle, Box<dyn Error>> {
    static APP: OnceLock<tauri::AppHandle> = OnceLock::new();
    if let Some(app) = APP.get() {
        return Ok(app.clone());
    }
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    let app = tauri::Builder::default().build(context)?;
    let handle = app.handle().clone();
    // Dropping it would end the app.
    std::mem::forget(app);
    Ok(APP.get_or_init(|| handle).clone())
}
