use super::*;
use crate::intelligence::interview::Category;
use crate::import::mock_http::{serve, Reply};
use crate::llm::ProviderType;
use crate::pipeline::side::turns::TurnKind;

fn config(base_url: Option<String>, model: &str) -> ModelConfig {
    ModelConfig {
        provider: ProviderType::LmStudio,
        base_url,
        model: model.into(),
    }
}

#[test]
fn a_reply_names_a_category_and_may_continue_the_sentence_before() {
    let reply = "```json\n{\"category\": \"live_coding\", \"continues\": true}\n```";
    let judgement = Judgement { category: Category::LiveCoding, continues: true };
    assert_eq!(read(reply), Ok(judgement));
    let alone = Judgement { continues: false, ..judgement };
    assert_eq!(read(r#"{"category": "live_coding"}"#), Ok(alone));
    for bad in ["yes", "{}", "} {", r#"{"category": "weather"}"#] {
        assert_eq!(read(bad), Err(ClassifyError::InvalidReply));
    }
}

/// The model may only name a category the prompt explains.
#[test]
fn the_prompt_explains_every_category() {
    let names = schema()["properties"]["category"]["enum"].clone();
    for name in names.as_array().unwrap() {
        let name = name.as_str().unwrap();
        assert!(DEFAULT_PROMPT.contains(&format!("- {name}: ")), "{name}");
    }
}

#[tokio::test]
async fn the_fixed_part_comes_first_and_the_sentence_last() {
    let server = serve(|_, _| {
        Reply::json(
            200,
            r#"{"choices":[{"message":{"content":"{\"category\":\"small_talk\",\"continues\":false}"}}]}"#,
        )
    })
    .await;
    let classifier = LlmClassifier::new(
        config(Some(server.base.clone()), "small"),
        Some("MY RULES"),
        Some("MY EXAMPLES"),
    )
    .unwrap();
    let judgement = classifier.classify("And?", "Them: Hi", Some("Hi")).await;
    assert_eq!(judgement.unwrap().category, Category::SmallTalk);
    classifier.classify("Hello.", "", None).await.unwrap();

    let sent = |request| -> Value { serde_json::from_slice(&server.request(request).body).unwrap() };
    let body = sent(0);
    let system = body["messages"][0]["content"].as_str().unwrap();
    assert!(system.starts_with("MY RULES\n\nInput:"), "{system}");
    assert!(system.ends_with("\n\nExamples\nMY EXAMPLES"), "{system}");
    assert_eq!(
        body["messages"][1]["content"],
        "CONTEXT:\nThem: Hi\n\nPREVIOUS: Hi\n\nTARGET: And?"
    );
    assert_eq!(
        sent(1)["messages"][1]["content"],
        "CONTEXT:\n(none)\n\nPREVIOUS: (none)\n\nTARGET: Hello."
    );
}

#[test]
fn a_meeting_is_refused_a_server_on_another_machine() {
    let meeting = |base: &str| LlmClassifier::for_a_meeting(config(Some(base.into()), "m"), None, None).map(drop);
    assert_eq!(meeting("http://localhost:1234/v1"), Ok(()));
    assert_eq!(meeting("http://192.168.1.5:1234/v1"), Err(SetupError::RemoteAddress));
    assert!(LlmClassifier::new(config(Some("http://192.168.1.5:1234/v1".into()), "m"), None, None).is_ok());
}

#[test]
fn the_context_holds_both_sides_within_the_window() {
    let mut dialogue = Dialogue::new(Duration::from_secs(60));
    let mut hear = |turn_id, party, text: &str, at| {
        let event = TurnEvent {
            party,
            turn_id,
            kind: TurnKind::Updated,
            text: text.into(),
            start_ms: at,
            end_ms: None,
            confirmed: None,
        };
        dialogue.apply(&event, at);
    };
    hear(1, Party::Them, "Too old.", 1_000);
    hear(2, Party::Them, "Do you know Kafka?", 50_000);
    hear(3, Party::You, "Yes.", 55_000);
    hear(4, Party::Them, "Good. And Redis?", 70_000);
    // A repeated text does not make an old turn recent.
    hear(1, Party::Them, "Too old.", 69_000);
    let sentence = Sentence {
        id: 1,
        party: Party::Them,
        turn_id: 4,
        text: "And Redis?".into(),
        span: 6..16,
        turn_start_ms: 70_000,
        ready_at_ms: 100_000,
        spoken_ms: None,
    };
    assert_eq!(
        dialogue.before(&sentence),
        "Them: Do you know Kafka?\nYou: Yes.\nThem: Good."
    );
}
