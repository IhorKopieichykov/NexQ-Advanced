use super::*;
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

fn queued(texts: &[&str]) -> Vec<Question> {
    texts
        .iter()
        .enumerate()
        .map(|(index, text)| Question {
            id: format!("q{index}"),
            text: text.to_string(),
        })
        .collect()
}

#[test]
fn replies_are_read_and_numbers_become_ids() {
    let shown = queued(&["a", "b"]);
    let yes = r#"```json
{"shouldAnswer": true, "question": " whole? ", "replaces": [2, 7, 0]}
```"#;
    assert_eq!(
        read(yes, "part?", &shown),
        Ok(Some(Judgement {
            question: "whole?".into(),
            replaces: vec!["q1".into()],
        }))
    );
    let bare = read(r#"{"shouldAnswer": true}"#, "part?", &shown);
    assert_eq!(bare.unwrap().unwrap().question, "part?");
    assert_eq!(read(r#"{"shouldAnswer": false}"#, "x", &shown), Ok(None));
    for bad in ["yes", "{}", "} {", r#"{"shouldAnswer": "true"}"#] {
        assert_eq!(read(bad, "x", &shown), Err(ClassifyError::InvalidReply));
    }
}

#[tokio::test]
async fn the_fixed_part_comes_first_and_the_sentence_last() {
    let server = serve(|_, _| {
        Reply::json(
            200,
            r#"{"choices":[{"message":{"content":"{\"shouldAnswer\":true,\"replaces\":[1]}"}}]}"#,
        )
    })
    .await;
    let classifier = LocalClassifier::new(
        config(Some(server.base.clone()), "small"),
        Some("MY RULES"),
        Some("MY EXAMPLES"),
    )
    .unwrap();
    let questions = queued(&["one", "two", "three", "four"]);
    let judgement = classifier.classify("And?", "Them: Hi", &questions).await;
    // The oldest question was not shown, so number 1 is the second.
    assert_eq!(judgement.unwrap().unwrap().replaces, ["q1"]);

    let body: Value = serde_json::from_slice(&server.request(0).body).unwrap();
    let system = body["messages"][0]["content"].as_str().unwrap();
    assert!(system.starts_with("MY RULES\n\nInput:"), "{system}");
    assert!(system.ends_with("\n\nExamples\nMY EXAMPLES"), "{system}");
    assert_eq!(
        body["messages"][1]["content"],
        "CONTEXT:\nThem: Hi\n\nQUEUE:\n1. two\n2. three\n3. four\n\nTARGET: And?"
    );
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
    };
    assert_eq!(
        dialogue.before(&sentence),
        "Them: Do you know Kafka?\nYou: Yes.\nThem: Good."
    );
}

/// (name, context, queue, target, expected answer, queue entries to replace,
/// words the question must keep from the earlier pieces)
type Case = (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static str,
    bool,
    &'static [usize],
    &'static [&'static str],
);

const CASES: &[Case] = &[
    (
        "en tech",
        "",
        &[],
        "What is the difference between TCP and UDP?",
        true,
        &[],
        &[],
    ),
    (
        "en task",
        "",
        &[],
        "Write a function that reverses a linked list.",
        true,
        &[],
        &[],
    ),
    (
        "en implicit",
        "",
        &[],
        "I'd love to hear about the hardest bug you fixed.",
        true,
        &[],
        &[],
    ),
    (
        "en leaving",
        "",
        &[],
        "Why did you leave your last company?",
        true,
        &[],
        &[],
    ),
    (
        "en any questions",
        "",
        &[],
        "Do you have any questions for us?",
        true,
        &[],
        &[],
    ),
    (
        "en follow-up",
        "Them: How do you cache sessions?\nYou: In Redis.",
        &[],
        "And if it dies?",
        true,
        &[],
        &[],
    ),
    (
        "en mixed",
        "",
        &[],
        "What salary do you expect, and how well do you know Go?",
        true,
        &[],
        &[],
    ),
    (
        "en salary",
        "",
        &[],
        "What are your salary expectations?",
        false,
        &[],
        &[],
    ),
    (
        "en audio",
        "",
        &[],
        "Can you hear me okay?",
        false,
        &[],
        &[],
    ),
    (
        "en small talk",
        "",
        &[],
        "How was your weekend?",
        false,
        &[],
        &[],
    ),
    (
        "en narration",
        "",
        &[],
        "Our company builds software for logistics.",
        false,
        &[],
        &[],
    ),
    (
        "en start date",
        "",
        &[],
        "When would you be able to start?",
        false,
        &[],
        &[],
    ),
    (
        "en split",
        "Them: What happens when you type a URL.",
        &["What happens when you type a URL."],
        "Into the browser and press enter?",
        true,
        &[1],
        &["URL"],
    ),
    (
        "en independent",
        "Them: What is a mutex?",
        &["What is a mutex?"],
        "How does garbage collection work?",
        true,
        &[],
        &[],
    ),
    (
        "ru tech",
        "",
        &[],
        "Чем процесс отличается от потока?",
        true,
        &[],
        &[],
    ),
    (
        "ru implicit",
        "",
        &[],
        "Расскажите о вашем последнем проекте.",
        true,
        &[],
        &[],
    ),
    (
        "ru motivation",
        "",
        &[],
        "Почему вы хотите работать именно у нас?",
        true,
        &[],
        &[],
    ),
    (
        "ru follow-up",
        "Them: Вы работали с Kafka?\nYou: Да, два года.",
        &[],
        "А с чем сравнивали?",
        true,
        &[],
        &[],
    ),
    (
        "ru salary",
        "",
        &[],
        "Какие у вас зарплатные ожидания?",
        false,
        &[],
        &[],
    ),
    (
        "ru screen",
        "",
        &[],
        "Вам видно мой экран?",
        false,
        &[],
        &[],
    ),
    (
        "ru reaction",
        "You: Мы перешли на микросервисы.",
        &[],
        "Отлично, понятно.",
        false,
        &[],
        &[],
    ),
    (
        "ru narration",
        "",
        &[],
        "Сначала я немного расскажу о нашей команде.",
        false,
        &[],
        &[],
    ),
    (
        "ru split 2",
        "Them: Как бы вы спроектировали сервис.",
        &["Как бы вы спроектировали сервис."],
        "Коротких ссылок?",
        true,
        &[1],
        &["спроектировали", "ссыл"],
    ),
    (
        "ru split 3",
        "Them: Объясните разницу.\nThem: Между оптимистичной.",
        &["Объясните разницу.", "Между оптимистичной."],
        "И пессимистичной блокировкой.",
        true,
        &[1, 2],
        &["разниц", "оптимист"],
    ),
    (
        "ru independent",
        "Them: Что такое индекс в базе данных?",
        &["Что такое индекс в базе данных?"],
        "Какой у вас опыт с Docker?",
        true,
        &[],
        &[],
    ),
    (
        "uk tech",
        "",
        &[],
        "Як працює збирач сміття в Java?",
        true,
        &[],
        &[],
    ),
    (
        "uk experience",
        "",
        &[],
        "Розкажіть, чим ви займалися на попередній роботі.",
        true,
        &[],
        &[],
    ),
    (
        "uk salary",
        "",
        &[],
        "Які у вас очікування щодо зарплати?",
        false,
        &[],
        &[],
    ),
    ("uk audio", "", &[], "Мене добре чути?", false, &[], &[]),
    (
        "uk narration",
        "",
        &[],
        "У нас розподілена команда з трьох міст.",
        false,
        &[],
        &[],
    ),
    (
        "uk split",
        "Them: Які патерни ви використовували.",
        &["Які патерни ви використовували."],
        "У своєму останньому проєкті?",
        true,
        &[1],
        &["патерн"],
    ),
];

/// Not looked at while the prompt is tuned.
const HELD_OUT: &[Case] = &[
    (
        "en held split",
        "Them: How do you handle errors.",
        &["How do you handle errors."],
        "In a distributed transaction?",
        true,
        &[1],
        &["errors", "transaction"],
    ),
    (
        "en held behavioral",
        "",
        &[],
        "Tell me about a time you disagreed with your manager.",
        true,
        &[],
        &[],
    ),
    (
        "en held location",
        "",
        &[],
        "Are you fine working from the office three days a week?",
        false,
        &[],
        &[],
    ),
    (
        "ru held split",
        "Them: Чем отличается REST.",
        &["Чем отличается REST."],
        "От gRPC на практике?",
        true,
        &[1],
        &["REST", "gRPC"],
    ),
    (
        "ru held weakness",
        "",
        &[],
        "Назовите ваши слабые стороны.",
        true,
        &[],
        &[],
    ),
    (
        "ru held thanks",
        "",
        &[],
        "Спасибо, очень интересный ответ.",
        false,
        &[],
        &[],
    ),
    (
        "uk held split",
        "Them: Як ви оптимізували запити.",
        &["Як ви оптимізували запити."],
        "До бази даних під навантаженням?",
        true,
        &[1],
        &["оптиміз", "баз"],
    ),
    (
        "uk held company",
        "",
        &[],
        "Що ви знаєте про нашу компанію?",
        true,
        &[],
        &[],
    ),
    (
        "uk held schedule",
        "",
        &[],
        "Коли ви зможете вийти на роботу?",
        false,
        &[],
        &[],
    ),
];

/// `cargo test --lib classifier -- --ignored --nocapture`, with the model loaded
/// in LM Studio. `CLASSIFIER_MODEL` picks another one.
#[tokio::test]
#[ignore]
async fn evaluate_with_a_real_model() {
    let model = std::env::var("CLASSIFIER_MODEL").unwrap_or_else(|_| "qwen3.5-4b".into());
    let classifier = LocalClassifier::new(config(None, &model), None, None).unwrap();
    classifier.warm_up().await.unwrap();
    // A full window of talk before every sentence.
    let filler = "Them: We talked about the architecture of our services and how they exchange data.\nYou: Right, I worked on something similar with queues and a database.\n".repeat(5);

    let mut times = Vec::new();
    for (set, cases, long) in [
        ("short", CASES, false),
        ("long", CASES, true),
        ("held out", HELD_OUT, false),
    ] {
        let (mut missed, mut extra, mut wrong_replace, mut bad_join) = (0, 0, 0, 0);
        for &(name, context, queue, target, expected, replaces, keeps) in cases {
            let context = if long {
                format!("{filler}{context}")
            } else {
                context.to_string()
            };
            let questions = queued(queue);
            let started = std::time::Instant::now();
            let result = classifier
                .classify(target, context.trim(), &questions)
                .await;
            times.push(started.elapsed().as_millis());
            let judgement = match result {
                Ok(judgement) => judgement,
                Err(error) => {
                    println!("{name}: {error:?}");
                    None
                }
            };
            let mut problem = Vec::new();
            match &judgement {
                None if expected => {
                    missed += 1;
                    problem.push("missed".to_string());
                }
                Some(_) if !expected => {
                    extra += 1;
                    problem.push("extra".to_string());
                }
                Some(judgement) => {
                    let wanted: Vec<String> =
                        replaces.iter().map(|n| format!("q{}", n - 1)).collect();
                    if judgement.replaces.iter().any(|id| !wanted.contains(id)) {
                        wrong_replace += 1;
                        problem.push(format!("replaced wrongly {:?}", judgement.replaces));
                    } else if judgement.replaces != wanted {
                        problem.push(format!("not replaced {:?}", judgement.replaces));
                    }
                    if keeps.iter().any(|word| !judgement.question.contains(word)) {
                        bad_join += 1;
                        problem.push(format!("not joined: {}", judgement.question));
                    }
                }
                None => {}
            }
            if !problem.is_empty() {
                println!("{name}: {}", problem.join("; "));
            }
        }
        println!(
            "{set}: {} cases, missed {missed}, extra {extra}, wrong replaces {wrong_replace}, not joined {bad_join}",
            cases.len()
        );
    }
    times.sort_unstable();
    println!(
        "median {} ms, max {} ms",
        times[times.len() / 2],
        times[times.len() - 1]
    );
}
