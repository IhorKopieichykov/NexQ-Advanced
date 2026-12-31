//! Settings → Test Model: one real request to a model before a meeting, to see
//! what it answers and how fast. The request is built as a meeting builds it.
//! Nothing of it reaches the answers' window or the AI call log.

use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{command, AppHandle, State};

use crate::intelligence::asked::Asked;
use crate::intelligence::context_builder::ContextBuilder;
use crate::intelligence::interview::{Category, SCENARIO_ID};
use crate::llm::provider::{CancelToken, GenerationParams, LLMError, LLMMessage, TokenSink};
use crate::llm::{create_provider, ProviderConfig, ProviderType};
use crate::pipeline::questions::classifier::{message, LocalClassifier};
use crate::pipeline::questions::settings::ClassifierSettings;
use crate::state::AppState;
use crate::user_error::UserError;
use crate::workspace::EffectiveScope;

use super::intelligence_commands::{heard_setup, HeardSetup};
use super::llm_commands::{meeting_check_error, meeting_check_limit};

/// The classifier may have to be loaded first, as at the start of a meeting.
const CLASSIFIER_LIMIT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TestEvent {
    /// Sent before the model is asked.
    Request { system: String, user: String },
    Token { text: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TestResult {
    /// `None` when the reply came in one piece, or without words.
    first_token_ms: Option<u64>,
    total_ms: u64,
    /// What the classifier decided. `None` when its reply can't be read, and
    /// for the main model.
    category: Option<Category>,
}

/// The one test that may run at a time.
#[derive(Default)]
pub struct TestSlot(Mutex<Option<Arc<CancelToken>>>);

impl TestSlot {
    /// Stops the test before it.
    fn begin(&self) -> Arc<CancelToken> {
        let token = Arc::new(CancelToken::new());
        self.replace(Some(token.clone()));
        token
    }

    fn replace(&self, next: Option<Arc<CancelToken>>) {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(before) = std::mem::replace(&mut *slot, next) {
            before.cancel();
        }
    }
}

/// Waits for the model, but no longer than `limit` and only until the test is stopped.
async fn ask<T>(
    provider: &ProviderType,
    limit: Duration,
    stop: &CancelToken,
    request: impl Future<Output = Result<T, LLMError>>,
) -> Result<T, UserError> {
    tokio::select! {
        biased;
        _ = stop.cancelled() => Err(UserError::from(LLMError::Cancelled)),
        done = tokio::time::timeout(limit, request) => match done {
            Ok(reply) => reply.map_err(|error| meeting_check_error(error, provider)),
            Err(_) => Err(UserError::new("ai.meetingCheckSlow")),
        },
    }
}

/// Logs how a test ended, without its texts.
fn log_end(what: &str, model: &str, started: Instant, result: &Result<TestResult, UserError>) {
    match result {
        Ok(done) => log::info!("Test of the {what} {model}: first words after {:?} ms, done after {} ms", done.first_token_ms, done.total_ms),
        Err(error) => log::info!("Test of the {what} {model} failed after {} ms: {}", started.elapsed().as_millis(), error.code),
    }
}

async fn run_classifier(
    classifier: &LocalClassifier,
    provider: &ProviderType,
    sentence: &str,
    stop: &CancelToken,
    tell: impl Fn(TestEvent),
) -> Result<TestResult, UserError> {
    let user = message(sentence, "", None);
    tell(TestEvent::Request { system: classifier.system().to_owned(), user: user.clone() });
    let started = Instant::now();
    let (reply, judgement) = ask(provider, CLASSIFIER_LIMIT, stop, classifier.try_out(&user)).await?;
    let total_ms = started.elapsed().as_millis() as u64;
    tell(TestEvent::Token { text: reply });
    Ok(TestResult { first_token_ms: None, total_ms, category: judgement.map(|judged| judged.category) })
}

/// Ask the classifier's model about one sentence, with nothing said before it.
#[command]
pub async fn test_classifier_model(
    config: ClassifierSettings,
    sentence: String,
    on_event: Channel<TestEvent>,
    state: State<'_, AppState>,
) -> Result<TestResult, UserError> {
    let stop = state.model_test.begin();
    let classifier = LocalClassifier::from_settings(&config).map_err(|error| UserError::internal(format!("{error:?}")))?;
    let started = Instant::now();
    let result = run_classifier(&classifier, &config.provider, sentence.trim(), &stop, |event| {
        let _ = on_event.send(event);
    })
    .await;
    log_end("classifier", &config.model, started, &result);
    result
}

/// The messages of an answer to a question heard first thing in a meeting:
/// no documents and no transcript.
fn answer_messages(setup: &HeardSetup, question: &str) -> Vec<LLMMessage> {
    ContextBuilder::new().build_prompt_with_config(
        &setup.system_prompt,
        "",
        Some(&Asked::ByThem(question.to_owned())),
        "",
        false,
        false,
        "",
        "",
        setup.reminder,
    )
}

/// Ask a model one question as Assist does in an interview. `provider` is a
/// `ProviderConfig` in JSON; the provider in use is not changed. `sample`: the
/// question is the example NexQ offers, whose kind is known. Any other is
/// answered as when the user presses Assist.
#[command]
#[allow(clippy::too_many_arguments)] // one per field of the request
pub async fn test_llm_model(
    provider: String,
    model: String,
    question: String,
    sample: bool,
    scenario_prompt: String,
    on_event: Channel<TestEvent>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<TestResult, UserError> {
    let stop = state.model_test.begin();
    let config: ProviderConfig = serde_json::from_str(&provider).map_err(UserError::internal)?;
    let provider_type = ProviderType::from_str(&config.provider_type)?;
    let client = create_provider(&config).map_err(crate::llm::coded_setup_error)?;
    let category = sample.then_some(Category::TechnicalKnowledge);
    let setup = heard_setup(&state, SCENARIO_ID, &scenario_prompt, category, &EffectiveScope::unrestricted())?;
    let messages = answer_messages(&setup, question.trim());
    if let [system, user] = messages.as_slice() {
        let _ = on_event.send(TestEvent::Request { system: system.content.clone(), user: user.content.clone() });
    }

    let started = Instant::now();
    let first_token = Arc::new(OnceLock::new());
    let sink: TokenSink = {
        let first_token = first_token.clone();
        Arc::new(move |token: &str| {
            if !token.trim().is_empty() {
                first_token.get_or_init(|| started.elapsed().as_millis() as u64);
            }
            let _ = on_event.send(TestEvent::Token { text: token.to_owned() });
        })
    };
    let params = GenerationParams {
        temperature: Some(setup.temperature),
        silent: true,
        cancel: Some(stop.clone()),
        ..Default::default()
    };
    let request = client.stream_completion(messages, &model, params, app, Some(sink));
    let result = ask(&provider_type, meeting_check_limit(&provider_type), &stop, request).await.map(|_| TestResult {
        first_token_ms: first_token.get().copied(),
        total_ms: started.elapsed().as_millis() as u64,
        category: None,
    });
    log_end("model", &model, started, &result);
    result
}

#[command]
pub fn cancel_model_test(state: State<'_, AppState>) {
    state.model_test.replace(None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::mock_http::{serve, Reply};
    use crate::intelligence::interview::answer_rules;
    use crate::pipeline::questions::model::ModelConfig;
    use crate::pipeline::questions::queue::Classifier;

    fn classifier(base: &str) -> LocalClassifier {
        let config = ModelConfig { provider: ProviderType::LmStudio, base_url: Some(base.into()), model: "small".into() };
        LocalClassifier::new(config, Some("MY RULES"), None).unwrap()
    }

    async fn run(base: &str, stop: &CancelToken) -> (Result<TestResult, UserError>, Vec<TestEvent>) {
        let events = Mutex::new(Vec::new());
        let result = run_classifier(&classifier(base), &ProviderType::LmStudio, "What is a mutex?", stop, |event| {
            events.lock().unwrap().push(event);
        })
        .await;
        (result, events.into_inner().unwrap())
    }

    const VERDICT: &str = r#"{"choices":[{"message":{"content":"{\"category\":\"technical_knowledge\",\"continues\":false}"}}]}"#;

    #[tokio::test]
    async fn the_classifier_is_asked_as_in_a_meeting() {
        let server = serve(|_, _| Reply::json(200, VERDICT)).await;
        let (result, events) = run(&server.base, &CancelToken::new()).await;
        assert_eq!(result.unwrap().category, Some(Category::TechnicalKnowledge));
        classifier(&server.base).classify("What is a mutex?", "", None).await.unwrap();
        assert_eq!(server.request(0).body_text(), server.request(1).body_text());

        let body: serde_json::Value = serde_json::from_slice(&server.request(0).body).unwrap();
        let sent = |index: usize| body["messages"][index]["content"].as_str().unwrap().to_owned();
        assert_eq!(events[0], TestEvent::Request { system: sent(0), user: sent(1) });
        assert_eq!(events[1], TestEvent::Token { text: r#"{"category":"technical_knowledge","continues":false}"#.into() });
    }

    #[tokio::test]
    async fn a_reply_without_a_verdict_is_shown_as_it_is() {
        let server = serve(|_, _| Reply::json(200, r#"{"choices":[{"message":{"content":"Sure!"}}]}"#)).await;
        let (result, events) = run(&server.base, &CancelToken::new()).await;
        assert_eq!(result.unwrap().category, None);
        assert_eq!(events[1], TestEvent::Token { text: "Sure!".into() });
    }

    #[tokio::test]
    async fn a_failure_keeps_the_request_and_the_servers_words() {
        let server = serve(|_, _| Reply::json(404, r#"{"error":"model not found"}"#)).await;
        let (result, events) = run(&server.base, &CancelToken::new()).await;
        assert!(result.unwrap_err().message.contains("model not found"));
        assert!(matches!(events.as_slice(), [TestEvent::Request { .. }]));

        let (result, _) = run("http://127.0.0.1:1", &CancelToken::new()).await;
        assert_eq!(result.unwrap_err().code, "ai.localServerDown");
    }

    #[tokio::test]
    async fn a_new_test_or_stop_ends_the_one_before() {
        let slot = TestSlot::default();
        let first = slot.begin();
        let second = slot.begin();
        assert!(first.is_cancelled() && !second.is_cancelled());
        slot.replace(None);
        assert!(second.is_cancelled());

        let never = std::future::pending::<Result<(), LLMError>>();
        let stopped = ask(&ProviderType::Openai, CLASSIFIER_LIMIT, &second, never).await;
        assert_eq!(stopped.unwrap_err().code, "ai.cancelled");
    }

    #[tokio::test(start_paused = true)]
    async fn a_model_that_never_answers_is_given_up() {
        let never = std::future::pending::<Result<(), LLMError>>();
        let error = ask(&ProviderType::Openai, CLASSIFIER_LIMIT, &CancelToken::new(), never).await.unwrap_err();
        assert_eq!(error.code, "ai.meetingCheckSlow");
    }

    #[test]
    fn the_main_model_gets_the_question_without_documents_or_transcript() {
        let rules = answer_rules(Some(Category::TechnicalKnowledge));
        let setup = HeardSetup {
            documents: true,
            top_k: 5,
            temperature: 0.3,
            include_transcript: true,
            include_instructions: true,
            system_prompt: "MY PROMPT".into(),
            reminder: rules.reminder,
        };
        let messages = answer_messages(&setup, "What is a mutex?");
        let [system, user] = messages.as_slice() else { panic!("{messages:?}") };
        assert_eq!(system.content, "MY PROMPT");
        assert!(user.content.starts_with("## Detected Question"), "{}", user.content);
        assert!(user.content.contains("What is a mutex?"));
        assert!(user.content.trim_end().ends_with(rules.reminder.unwrap()));
    }

    /// `cargo test --lib model_test -- --ignored --nocapture`, with the model
    /// loaded in LM Studio. `CLASSIFIER_MODEL` picks another one.
    #[tokio::test]
    #[ignore]
    async fn a_real_classifier_answers() {
        let model = std::env::var("CLASSIFIER_MODEL").unwrap_or_else(|_| "qwen3.5-4b".into());
        let settings = ClassifierSettings { model, ..Default::default() };
        let classifier = LocalClassifier::from_settings(&settings).unwrap();
        let sentence = "Can you explain how an index speeds up a query?";
        let result = run_classifier(&classifier, &settings.provider, sentence, &CancelToken::new(), |event| {
            if let TestEvent::Token { text } = event {
                println!("{text}");
            }
        })
        .await
        .unwrap();
        println!("{result:?}");
        assert_eq!(result.category, Some(Category::TechnicalKnowledge));
    }
}
