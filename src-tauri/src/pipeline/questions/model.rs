//! The classifier's own model, in Ollama or LM Studio. It goes
//! through the clients the answers use, with its own settings: nothing here
//! reads or changes the main model's. What to ask and how to read the reply is
//! the caller's: this takes two texts and a JSON schema and returns the reply.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{json, Value};

use crate::llm::ollama::OllamaClient;
use crate::llm::openai_compat::create_lm_studio_client;
use crate::llm::provider::{LLMError, LLMMessage, LLMProvider, ModelInfo};
use crate::llm::thinking::{
    apply_prompt_hint, rejects_thinking_param, RequestOptions, ThinkingSetting,
};
use crate::llm::tool_calls::{ToolMsg, ToolRequest};
use crate::llm::ProviderType;

use super::queue::ClassifyError;

/// Enough for a verdict with a rewritten question.
const MAX_TOKENS: u64 = 256;

/// For the calls that only ask the server about itself.
const SERVER_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct ModelConfig {
    /// `Ollama` or `LmStudio`.
    pub provider: ProviderType,
    /// The provider's usual address when empty.
    pub base_url: Option<String>,
    pub model: String,
}

impl ModelConfig {
    /// Whether the texts stay on this computer.
    pub fn is_on_this_machine(&self) -> bool {
        let own = self.base_url.as_deref().map(str::trim).filter(|url| !url.is_empty());
        is_this_machine(own.unwrap_or(self.provider.default_base_url()))
    }
}

fn is_this_machine(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_matches(|c| c == '[' || c == ']');
    host == "localhost"
        || host.ends_with(".localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupError {
    UnsupportedProvider,
    /// A meeting's transcript never leaves this machine for classification.
    RemoteAddress,
}

pub struct ClassifierModel {
    model: String,
    /// Asks for no thinking.
    client: Box<dyn LLMProvider>,
    /// For a model or server that rejects that field.
    plain: Box<dyn LLMProvider>,
    rejects_no_thinking: AtomicBool,
}

impl ClassifierModel {
    /// Every reply is asked to match `schema`.
    pub fn new(config: ModelConfig, schema: &Value) -> Result<Self, SetupError> {
        let (format, no_thinking) = match config.provider {
            ProviderType::Ollama => (("format", schema.clone()), ("think", json!(false))),
            ProviderType::LmStudio => (
                (
                    "response_format",
                    json!({ "type": "json_schema", "json_schema": { "name": "reply", "strict": true, "schema": schema } }),
                ),
                ("reasoning_effort", json!("none")),
            ),
            _ => return Err(SetupError::UnsupportedProvider),
        };
        let base = config
            .base_url
            .as_deref()
            .map(|url| url.trim().trim_end_matches('/'))
            .filter(|url| !url.is_empty());
        let client = |fields: &[(&str, Value)]| -> Box<dyn LLMProvider> {
            let extra: serde_json::Map<String, Value> = fields
                .iter()
                .map(|(key, value)| (key.to_string(), value.clone()))
                .collect();
            let options = RequestOptions {
                extra_json: Some(Value::Object(extra).to_string()),
                ..Default::default()
            };
            if config.provider == ProviderType::Ollama {
                Box::new(OllamaClient::new(base).with_options(options))
            } else {
                Box::new(create_lm_studio_client(base).with_options(options))
            }
        };
        Ok(Self {
            client: client(&[format.clone(), no_thinking]),
            plain: client(&[format]),
            model: config.model,
            rejects_no_thinking: AtomicBool::new(false),
        })
    }

    pub async fn test_connection(&self) -> Result<(), ClassifyError> {
        let reached = tokio::time::timeout(SERVER_TIMEOUT, self.plain.test_connection())
            .await
            .map_err(|_| ClassifyError::Timeout)?
            .map_err(classify_error)?;
        if reached {
            Ok(())
        } else {
            Err(ClassifyError::Failed("The server did not answer".into()))
        }
    }

    pub async fn list_models(&self) -> Result<Vec<ModelInfo>, ClassifyError> {
        tokio::time::timeout(SERVER_TIMEOUT, self.plain.list_models())
            .await
            .map_err(|_| ClassifyError::Timeout)?
            .map_err(classify_error)
    }

    /// The model's reply. No time limit of its own: the caller's ends the
    /// request by dropping it.
    pub async fn complete(&self, system: &str, user: &str) -> Result<String, ClassifyError> {
        let reply = self.reply(system, user).await.map_err(classify_error)?;
        if reply.trim().is_empty() {
            return Err(ClassifyError::InvalidReply);
        }
        Ok(reply)
    }

    /// The model's reply as it is, empty or not, and the server's own error.
    pub async fn reply(&self, system: &str, user: &str) -> Result<String, LLMError> {
        self.send(system, user, MAX_TOKENS).await
    }

    /// Have the server load the model, so the first sentence doesn't wait for it.
    pub async fn warm_up(&self) -> Result<(), ClassifyError> {
        self.send("", "ok", 1)
            .await
            .map(drop)
            .map_err(classify_error)
    }

    async fn send(&self, system: &str, user: &str, max_tokens: u64) -> Result<String, LLMError> {
        let mut system = [LLMMessage {
            role: "system".into(),
            content: system.into(),
        }];
        apply_prompt_hint(&mut system, &self.model, ThinkingSetting::Off);
        let [system] = system;
        let request = ToolRequest {
            model: self.model.clone(),
            system: system.content,
            messages: vec![ToolMsg::Text {
                role: "user".into(),
                content: user.into(),
            }],
            tools: Vec::new(),
            allow_tools: false,
            max_tokens,
            temperature: Some(0.0),
            // The Ollama client takes the size the model is already loaded with.
            num_ctx: None,
            cache_system: false,
            cancel: None,
        };
        if !self.rejects_no_thinking.load(Ordering::Relaxed) {
            match self.client.tool_completion(&request).await {
                Err(LLMError::ProviderError(message))
                    if message.contains("(400") && rejects_thinking_param(400, &message) =>
                {
                    self.rejects_no_thinking.store(true, Ordering::Relaxed);
                }
                result => return result.map(|turn| turn.text),
            }
        }
        self.plain
            .tool_completion(&request)
            .await
            .map(|turn| turn.text)
    }
}

fn classify_error(error: LLMError) -> ClassifyError {
    match error {
        LLMError::InvalidResponse(_) | LLMError::JsonError(_) => ClassifyError::InvalidReply,
        LLMError::HttpError(e) if e.is_timeout() => ClassifyError::Timeout,
        other => ClassifyError::Failed(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::mock_http::{serve, Mock, Reply};

    fn schema() -> Value {
        json!({ "type": "object" })
    }

    fn model(provider: ProviderType, base_url: &str) -> ClassifierModel {
        let config = ModelConfig {
            provider,
            base_url: Some(base_url.into()),
            model: "small".into(),
        };
        ClassifierModel::new(config, &schema()).unwrap()
    }

    fn body(server: &Mock, index: usize) -> Value {
        serde_json::from_slice(&server.request(index).body).unwrap()
    }

    const OLLAMA_YES: &str = r#"{"message":{"content":"{\"a\":1}"}}"#;
    const LM_STUDIO_YES: &str = r#"{"choices":[{"message":{"content":"{\"a\":1}"}}]}"#;

    #[tokio::test]
    async fn ollama_is_asked_for_the_schema_without_thinking() {
        let server = serve(|_, _| Reply::json(200, OLLAMA_YES)).await;
        let reply = model(ProviderType::Ollama, &server.base)
            .complete("rules", "sentence")
            .await;
        assert_eq!(reply.unwrap(), r#"{"a":1}"#);
        assert_eq!(server.request(0).target, "/api/chat");
        let body = body(&server, 0);
        assert_eq!(body["model"], "small");
        assert_eq!(body["format"], schema());
        assert_eq!(body["think"], false);
        assert_eq!(body["stream"], false);
        assert_eq!(body["options"]["temperature"], 0.0);
        assert_eq!(body["messages"][0]["content"], "rules");
        assert_eq!(body["messages"][1]["content"], "sentence");
    }

    #[tokio::test]
    async fn lm_studio_is_asked_for_the_schema_without_reasoning() {
        let server = serve(|_, _| Reply::json(200, LM_STUDIO_YES)).await;
        let base = format!("{}/v1/", server.base);
        let reply = model(ProviderType::LmStudio, &base)
            .complete("rules", "sentence")
            .await;
        assert_eq!(reply.unwrap(), r#"{"a":1}"#);
        assert_eq!(server.request(0).target, "/v1/chat/completions");
        let body = body(&server, 0);
        assert_eq!(body["response_format"]["json_schema"]["schema"], schema());
        assert_eq!(body["reasoning_effort"], "none");
    }

    #[tokio::test]
    async fn a_rejected_thinking_field_is_dropped_for_good() {
        let server = serve(|request, _| {
            if request.body_text().contains("reasoning_effort") {
                Reply::json(400, r#"{"error":"unknown field reasoning_effort"}"#)
            } else {
                Reply::json(200, LM_STUDIO_YES)
            }
        })
        .await;
        let model = model(ProviderType::LmStudio, &server.base);
        model.complete("rules", "one").await.unwrap();
        model.complete("rules", "two").await.unwrap();
        assert_eq!(server.count(), 3);
        assert_eq!(body(&server, 2)["response_format"]["type"], "json_schema");
    }

    #[tokio::test]
    async fn errors_are_told_apart() {
        let server = serve(|_, n| match n {
            0 => Reply::json(200, r#"{"message":{"content":" "}}"#),
            1 => Reply::json(200, "not json"),
            _ => Reply::json(404, r#"{"error":"model not found"}"#),
        })
        .await;
        let model = model(ProviderType::Ollama, &server.base);
        assert_eq!(
            model.complete("", "x").await,
            Err(ClassifyError::InvalidReply)
        );
        assert_eq!(
            model.complete("", "x").await,
            Err(ClassifyError::InvalidReply)
        );
        assert!(matches!(
            model.complete("", "x").await,
            Err(ClassifyError::Failed(_))
        ));
    }

    #[tokio::test]
    async fn connection_models_and_warm_up() {
        let server = serve(|request, _| {
            if request.target == "/api/tags" {
                Reply::json(200, r#"{"models":[{"name":"small"}]}"#)
            } else {
                Reply::json(200, r#"{"message":{"content":""}}"#)
            }
        })
        .await;
        let model = model(ProviderType::Ollama, &server.base);
        model.test_connection().await.unwrap();
        assert_eq!(model.list_models().await.unwrap()[0].id, "small");
        model.warm_up().await.unwrap();
        assert_eq!(body(&server, 2)["options"]["num_predict"], 1);
    }

    #[test]
    fn an_address_on_this_machine_is_told_from_others() {
        let local = |url: &str| {
            let config = ModelConfig {
                provider: ProviderType::Ollama,
                base_url: Some(url.into()),
                model: "m".into(),
            };
            config.is_on_this_machine()
        };
        for url in [
            "",
            "http://localhost:11434",
            "http://127.0.0.1:1",
            "http://[::1]:1",
        ] {
            assert!(local(url), "{url}");
        }
        for url in [
            "http://192.168.1.5:11434",
            "https://example.com",
            "http://127.example.com",
            "nonsense",
        ] {
            assert!(!local(url), "{url}");
        }
    }

    #[test]
    fn only_ollama_and_lm_studio_are_supported() {
        let config = ModelConfig {
            provider: ProviderType::Openai,
            base_url: None,
            model: "m".into(),
        };
        let refused = ClassifierModel::new(config, &schema()).map(drop);
        assert_eq!(refused, Err(SetupError::UnsupportedProvider));
    }
}
