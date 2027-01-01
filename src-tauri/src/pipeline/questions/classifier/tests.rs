use super::*;
use crate::intelligence::interview::Category::{self, *};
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

/// (context, previous sentence, target, the categories that fit, whether it
/// continues the previous sentence; that counts for a question alone)
type Case = (
    &'static str,
    &'static str,
    &'static str,
    &'static [Category],
    bool,
);

/// The interviewer's sentences of the first live test, where eight of the
/// fifteen descriptions were taken for questions.
#[rustfmt::skip]
const LIVE: &[Case] = &[
    ("", "", "Let's imagine we're building an e-commerce platform that specialises in buying, repairing, and rezelling used electronic devices, primarily smartphones, tablets, and laptops.", &[Statement], false),
    ("Them: Let's imagine we're building an e-commerce platform that specialises in buying, repairing, and rezelling used electronic devices, primarily smartphones, tablets, and laptops.", "Let's imagine we're building an e-commerce platform that specialises in buying, repairing, and rezelling used electronic devices, primarily smartphones, tablets, and laptops.", "The idea is that customers can visit our website and submit a request to sell their old device.", &[Statement], false),
    ("Them: Let's imagine we're building an e-commerce platform that specialises in buying, repairing, and rezelling used electronic devices, primarily smartphones, tablets, and laptops.\nThem: The idea is that customers can visit our website and submit a request to sell their old device.", "The idea is that customers can visit our website and submit a request to sell their old device.", "They need to provide information about the manufacturer, model, storage capacity, physical condition.", &[Statement], false),
    ("Them: Let's imagine we're building an e-commerce platform that specialises in buying, repairing, and rezelling used electronic devices, primarily smartphones, tablets, and laptops.\nThem: The idea is that customers can visit our website and submit a request to sell their old device. They need to provide information about the manufacturer, model, storage capacity, physical condition.", "They need to provide information about the manufacturer, model, storage capacity, physical condition.", "And any known defects.", &[Statement], false),
    ("Them: Let's imagine we're building an e-commerce platform that specialises in buying, repairing, and rezelling used electronic devices, primarily smartphones, tablets, and laptops.\nThem: The idea is that customers can visit our website and submit a request to sell their old device. They need to provide information about the manufacturer, model, storage capacity, physical condition.\nThem: And any known defects.", "And any known defects.", "They can also upload photographs of the device.", &[Statement], false),
    ("Them: Let's imagine we're building an e-commerce platform that specialises in buying, repairing, and rezelling used electronic devices, primarily smartphones, tablets, and laptops.\nThem: The idea is that customers can visit our website and submit a request to sell their old device. They need to provide information about the manufacturer, model, storage capacity, physical condition.\nThem: And any known defects.\nThem: They can also upload photographs of the device.", "They can also upload photographs of the device.", "How would you represent this information?", &[SystemDesign], false),
    ("Them: Let's imagine we're building an e-commerce platform that specialises in buying, repairing, and rezelling used electronic devices, primarily smartphones, tablets, and laptops.\nThem: The idea is that customers can visit our website and submit a request to sell their old device. They need to provide information about the manufacturer, model, storage capacity, physical condition.\nThem: And any known defects.\nThem: They can also upload photographs of the device.\nThem: How would you represent this information in a relational database?", "How would you represent this information in a relational database?", "Once the request is submitted.", &[Statement], false),
    ("Them: Let's imagine we're building an e-commerce platform that specialises in buying, repairing, and rezelling used electronic devices, primarily smartphones, tablets, and laptops.\nThem: The idea is that customers can visit our website and submit a request to sell their old device. They need to provide information about the manufacturer, model, storage capacity, physical condition.\nThem: And any known defects.\nThem: They can also upload photographs of the device.\nThem: How would you represent this information in a relational database? Once the request is submitted.", "Once the request is submitted.", "Our company reviews it and provides an estimated price.", &[Statement], false),
    ("Them: Let's imagine we're building an e-commerce platform that specialises in buying, repairing, and rezelling used electronic devices, primarily smartphones, tablets, and laptops.\nThem: The idea is that customers can visit our website and submit a request to sell their old device. They need to provide information about the manufacturer, model, storage capacity, physical condition.\nThem: And any known defects.\nThem: They can also upload photographs of the device.\nThem: How would you represent this information in a relational database? Once the request is submitted.\nThem: Our company reviews it and provides an estimated price.", "Our company reviews it and provides an estimated price.", "If the customer agrees, we generate a shipping label, and the customer sends the device to our warehouse.", &[Statement], false),
    ("Them: Let's imagine we're building an e-commerce platform that specialises in buying, repairing, and rezelling used electronic devices, primarily smartphones, tablets, and laptops.\nThem: The idea is that customers can visit our website and submit a request to sell their old device. They need to provide information about the manufacturer, model, storage capacity, physical condition.\nThem: And any known defects.\nThem: They can also upload photographs of the device.\nThem: How would you represent this information in a relational database? Once the request is submitted.\nThem: Our company reviews it and provides an estimated price. If the customer agrees, we generate a shipping label, and the customer sends the device to our warehouse.", "If the customer agrees, we generate a shipping label, and the customer sends the device to our warehouse.", "When the device arrives, one of our technicians performs a detailed inspection.", &[Statement], false),
    ("Them: Let's imagine we're building an e-commerce platform that specialises in buying, repairing, and rezelling used electronic devices, primarily smartphones, tablets, and laptops.\nThem: The idea is that customers can visit our website and submit a request to sell their old device. They need to provide information about the manufacturer, model, storage capacity, physical condition.\nThem: And any known defects.\nThem: They can also upload photographs of the device.\nThem: How would you represent this information in a relational database? Once the request is submitted.\nThem: Our company reviews it and provides an estimated price. If the customer agrees, we generate a shipping label, and the customer sends the device to our warehouse.\nThem: When the device arrives, one of our technicians performs a detailed inspection.", "When the device arrives, one of our technicians performs a detailed inspection.", "The actual condition may differ from what the customer originally described, so the final price may also be different.", &[Statement], false),
    ("Them: Let's imagine we're building an e-commerce platform that specialises in buying, repairing, and rezelling used electronic devices, primarily smartphones, tablets, and laptops.\nThem: The idea is that customers can visit our website and submit a request to sell their old device. They need to provide information about the manufacturer, model, storage capacity, physical condition.\nThem: And any known defects.\nThem: They can also upload photographs of the device.\nThem: How would you represent this information in a relational database? Once the request is submitted.\nThem: Our company reviews it and provides an estimated price. If the customer agrees, we generate a shipping label, and the customer sends the device to our warehouse.\nThem: When the device arrives, one of our technicians performs a detailed inspection. The actual condition may differ from what the customer originally described, so the final price may also be different.", "The actual condition may differ from what the customer originally described, so the final price may also be different.", "Would you store the inquiry?", &[SystemDesign], false),
    ("Them: The idea is that customers can visit our website and submit a request to sell their old device. They need to provide information about the manufacturer, model, storage capacity, physical condition.\nThem: And any known defects.\nThem: They can also upload photographs of the device.\nThem: How would you represent this information in a relational database? Once the request is submitted.\nThem: Our company reviews it and provides an estimated price. If the customer agrees, we generate a shipping label, and the customer sends the device to our warehouse.\nThem: When the device arrives, one of our technicians performs a detailed inspection. The actual condition may differ from what the customer originally described, so the final price may also be different.\nThem: Would you store the initial estimated price and the final offer in the same entity, or would you separate them?", "Would you store the initial estimated price and the final offer in the same entity, or would you separate them?", "The customer can either accept or reject the final offer.", &[Statement], false),
    ("Them: The idea is that customers can visit our website and submit a request to sell their old device. They need to provide information about the manufacturer, model, storage capacity, physical condition.\nThem: And any known defects.\nThem: They can also upload photographs of the device.\nThem: How would you represent this information in a relational database? Once the request is submitted.\nThem: Our company reviews it and provides an estimated price. If the customer agrees, we generate a shipping label, and the customer sends the device to our warehouse.\nThem: When the device arrives, one of our technicians performs a detailed inspection. The actual condition may differ from what the customer originally described, so the final price may also be different.\nThem: Would you store the initial estimated price and the final offer in the same entity, or would you separate them? The customer can either accept or reject the final offer.", "The customer can either accept or reject the final offer.", "If they accept it, we transfer the money to their bank account.", &[Statement], false),
    ("Them: The idea is that customers can visit our website and submit a request to sell their old device. They need to provide information about the manufacturer, model, storage capacity, physical condition.\nThem: And any known defects.\nThem: They can also upload photographs of the device.\nThem: How would you represent this information in a relational database? Once the request is submitted.\nThem: Our company reviews it and provides an estimated price. If the customer agrees, we generate a shipping label, and the customer sends the device to our warehouse.\nThem: When the device arrives, one of our technicians performs a detailed inspection. The actual condition may differ from what the customer originally described, so the final price may also be different.\nThem: Would you store the initial estimated price and the final offer in the same entity, or would you separate them? The customer can either accept or reject the final offer.\nThem: If they accept it, we transfer the money to their bank account.", "If they accept it, we transfer the money to their bank account.", "If they reject it, we return the device.", &[Statement], false),
    ("Them: How would you represent this information in a relational database? Once the request is submitted.\nThem: Our company reviews it and provides an estimated price. If the customer agrees, we generate a shipping label, and the customer sends the device to our warehouse.\nThem: When the device arrives, one of our technicians performs a detailed inspection. The actual condition may differ from what the customer originally described, so the final price may also be different.\nThem: Would you store the initial estimated price and the final offer in the same entity, or would you separate them? The customer can either accept or reject the final offer.\nThem: If they accept it, we transfer the money to their bank account. If they reject it, we return the device.", "If they reject it, we return the device.", "We also need to track the status of each request throughout the entire process and maintain a history of all status changes.", &[Statement], false),
    ("Them: Our company reviews it and provides an estimated price. If the customer agrees, we generate a shipping label, and the customer sends the device to our warehouse.\nThem: When the device arrives, one of our technicians performs a detailed inspection. The actual condition may differ from what the customer originally described, so the final price may also be different.\nThem: Would you store the initial estimated price and the final offer in the same entity, or would you separate them? The customer can either accept or reject the final offer.\nThem: If they accept it, we transfer the money to their bank account. If they reject it, we return the device.\nThem: We also need to track the status of each request throughout the entire process and maintain a history of all status changes.", "We also need to track the status of each request throughout the entire process and maintain a history of all status changes.", "Additionally, one customer can submit multiple devices, and each device can go through multiple inspections and receive several revised offers.", &[Statement], false),
    ("Them: Our company reviews it and provides an estimated price. If the customer agrees, we generate a shipping label, and the customer sends the device to our warehouse.\nThem: When the device arrives, one of our technicians performs a detailed inspection. The actual condition may differ from what the customer originally described, so the final price may also be different.\nThem: Would you store the initial estimated price and the final offer in the same entity, or would you separate them? The customer can either accept or reject the final offer.\nThem: If they accept it, we transfer the money to their bank account. If they reject it, we return the device.\nThem: We also need to track the status of each request throughout the entire process and maintain a history of all status changes.\nThem: Additionally, one customer can submit multiple devices, and each device can go through multiple inspections and receive several revised offers.", "Additionally, one customer can submit multiple devices, and each device can go through multiple inspections and receive several revised offers.", "Now, assuming we're using PostgreSQL, how would you design the database?", &[SystemDesign], false),
    ("Them: When the device arrives, one of our technicians performs a detailed inspection. The actual condition may differ from what the customer originally described, so the final price may also be different.\nThem: Would you store the initial estimated price and the final offer in the same entity, or would you separate them? The customer can either accept or reject the final offer.\nThem: If they accept it, we transfer the money to their bank account. If they reject it, we return the device.\nThem: We also need to track the status of each request throughout the entire process and maintain a history of all status changes.\nThem: Additionally, one customer can submit multiple devices, and each device can go through multiple inspections and receive several revised offers.\nThem: Now, assuming we're using PostgreSQL, how would you design the database schema for this system?", "Now, assuming we're using PostgreSQL, how would you design the database schema for this system?", "What entities would you create?", &[SystemDesign], false),
    ("Them: When the device arrives, one of our technicians performs a detailed inspection. The actual condition may differ from what the customer originally described, so the final price may also be different.\nThem: Would you store the initial estimated price and the final offer in the same entity, or would you separate them? The customer can either accept or reject the final offer.\nThem: If they accept it, we transfer the money to their bank account. If they reject it, we return the device.\nThem: We also need to track the status of each request throughout the entire process and maintain a history of all status changes.\nThem: Additionally, one customer can submit multiple devices, and each device can go through multiple inspections and receive several revised offers.\nThem: Now, assuming we're using PostgreSQL, how would you design the database schema for this system? What entities would you create?", "What entities would you create?", "What relationship?", &[SystemDesign], false),
    ("Them: When the device arrives, one of our technicians performs a detailed inspection. The actual condition may differ from what the customer originally described, so the final price may also be different.\nThem: Would you store the initial estimated price and the final offer in the same entity, or would you separate them? The customer can either accept or reject the final offer.\nThem: If they accept it, we transfer the money to their bank account. If they reject it, we return the device.\nThem: We also need to track the status of each request throughout the entire process and maintain a history of all status changes.\nThem: Additionally, one customer can submit multiple devices, and each device can go through multiple inspections and receive several revised offers.\nThem: Now, assuming we're using PostgreSQL, how would you design the database schema for this system? What entities would you create?\nThem: What relationships would exist between them?", "What relationships would exist between them?", "How would you ensure data integrity?", &[SystemDesign], false),
    ("Them: When the device arrives, one of our technicians performs a detailed inspection. The actual condition may differ from what the customer originally described, so the final price may also be different.\nThem: Would you store the initial estimated price and the final offer in the same entity, or would you separate them? The customer can either accept or reject the final offer.\nThem: If they accept it, we transfer the money to their bank account. If they reject it, we return the device.\nThem: We also need to track the status of each request throughout the entire process and maintain a history of all status changes.\nThem: Additionally, one customer can submit multiple devices, and each device can go through multiple inspections and receive several revised offers.\nThem: Now, assuming we're using PostgreSQL, how would you design the database schema for this system? What entities would you create?\nThem: What relationships would exist between them? How would you ensure data integrity?", "How would you ensure data integrity?", "And how would you prevent duplicate payments?", &[SystemDesign], false),
];

#[rustfmt::skip]
const CASES: &[Case] = &[
    ("Them: How would you ensure data integrity? And how would you prevent duplicate payments if the payment service retries a request?", "And how would you prevent duplicate payments if the payment service retries a request?", "And what is your salary expectations after all?", &[HrBehavioral], false),
    ("", "", "Would you consider relocating to Berlin?", &[HrBehavioral], false),
    ("", "", "Are you ready?", &[Logistics], false),
    ("", "", "By the way, our meeting is going to be recorded, if you don't mind.", &[Logistics, Statement], false),
    ("", "", "What is the difference between TCP and UDP?", &[TechnicalKnowledge], false),
    ("", "", "Write a function that reverses a linked list.", &[LiveCoding], false),
    ("", "", "I'd love to hear about the hardest bug you fixed.", &[TechnicalExperience], false),
    ("", "", "Why did you leave your last company?", &[HrBehavioral], false),
    ("", "", "Do you have any questions for us?", &[HrBehavioral], false),
    ("Them: How do you cache sessions?\nYou: In Redis.", "How do you cache sessions?", "And if it dies?", &[TechnicalKnowledge, TechnicalExperience, SystemDesign], false),
    ("", "", "What salary do you expect, and how well do you know Go?", &[TechnicalExperience], false),
    ("", "", "What are your salary expectations?", &[HrBehavioral], false),
    ("", "", "Can you hear me okay?", &[Logistics], false),
    ("", "", "How was your weekend?", &[SmallTalk], false),
    ("", "", "Our company builds software for logistics.", &[Statement], false),
    ("", "", "When would you be able to start?", &[HrBehavioral], false),
    ("Them: What happens when you type a URL.", "What happens when you type a URL.", "Into the browser and press enter?", &[TechnicalKnowledge], true),
    ("Them: What is a mutex?", "What is a mutex?", "How does garbage collection work?", &[TechnicalKnowledge], false),
    ("", "", "Чем процесс отличается от потока?", &[TechnicalKnowledge], false),
    ("", "", "Расскажите о вашем последнем проекте.", &[TechnicalExperience], false),
    ("", "", "Почему вы хотите работать именно у нас?", &[HrBehavioral], false),
    ("Them: Вы работали с Kafka?\nYou: Да, два года.", "Вы работали с Kafka?", "А с чем сравнивали?", &[TechnicalExperience], false),
    ("", "", "Какие у вас зарплатные ожидания?", &[HrBehavioral], false),
    ("", "", "Вам видно мой экран?", &[Logistics], false),
    ("You: Мы перешли на микросервисы.", "", "Отлично, понятно.", &[SmallTalk], false),
    ("", "", "Сначала я немного расскажу о нашей команде.", &[Statement], false),
    ("Them: Как бы вы спроектировали сервис.", "Как бы вы спроектировали сервис.", "Коротких ссылок?", &[SystemDesign], true),
    ("Them: Объясните разницу.\nThem: Между оптимистичной.", "Между оптимистичной.", "И пессимистичной блокировкой.", &[TechnicalKnowledge], true),
    ("Them: Что такое индекс в базе данных?", "Что такое индекс в базе данных?", "Какой у вас опыт с Docker?", &[TechnicalExperience], false),
    ("", "", "Як працює збирач сміття в Java?", &[TechnicalKnowledge], false),
    ("", "", "Розкажіть, чим ви займалися на попередній роботі.", &[TechnicalExperience], false),
    ("", "", "Які у вас очікування щодо зарплати?", &[HrBehavioral], false),
    ("", "", "Мене добре чути?", &[Logistics], false),
    ("", "", "У нас розподілена команда з трьох міст.", &[Statement], false),
    ("Them: Які патерни ви використовували.", "Які патерни ви використовували.", "У своєму останньому проєкті?", &[TechnicalExperience], true),
    ("Them: How do you handle errors.", "How do you handle errors.", "In a distributed transaction?", &[TechnicalKnowledge], true),
    ("", "", "Tell me about a time you disagreed with your manager.", &[HrBehavioral], false),
    ("", "", "Are you fine working from the office three days a week?", &[HrBehavioral], false),
    ("Them: Чем отличается REST.", "Чем отличается REST.", "От gRPC на практике?", &[TechnicalKnowledge], true),
    ("", "", "Назовите ваши слабые стороны.", &[HrBehavioral], false),
    ("", "", "Спасибо, очень интересный ответ.", &[SmallTalk], false),
    ("Them: Як ви оптимізували запити.", "Як ви оптимізували запити.", "До бази даних під навантаженням?", &[TechnicalExperience, TechnicalKnowledge], true),
    ("", "", "Що ви знаєте про нашу компанію?", &[HrBehavioral], false),
    ("", "", "Коли ви зможете вийти на роботу?", &[HrBehavioral], false),
    ("Them: Imagine a taxi application for a big city.", "Imagine a taxi application for a big city.", "Drivers send their position every three seconds.", &[Statement], false),
    ("Them: Imagine a taxi application for a big city. Drivers send their position every three seconds. How would you store the positions?", "How would you store the positions?", "If a driver goes offline, the ride goes to another driver.", &[Statement], false),
    ("Them: Imagine a taxi application for a big city. Drivers send their position every three seconds.\nThem: If a driver goes offline, the ride goes to another driver.", "If a driver goes offline, the ride goes to another driver.", "How would you find the nearest driver?", &[SystemDesign], false),
    ("Them: How would you find the nearest driver?\nYou: I would use a geo index.", "How would you find the nearest driver?", "And what if this index does not fit in memory?", &[SystemDesign], false),
    ("Them: Представьте интернет-магазин с миллионом товаров.", "Представьте интернет-магазин с миллионом товаров.", "Пользователь может добавить товар в корзину и оформить заказ.", &[Statement], false),
    ("Them: Представьте интернет-магазин с миллионом товаров. Как бы вы хранили заказы?", "Как бы вы хранили заказы?", "Кроме того, нужно хранить историю изменения цен.", &[Statement], false),
    ("Them: Представьте интернет-магазин с миллионом товаров. Нужно хранить историю изменения цен.", "Нужно хранить историю изменения цен.", "Какие таблицы вы бы создали?", &[SystemDesign], false),
    ("Them: You get an array of numbers and a target.", "You get an array of numbers and a target.", "Return the indexes of the two numbers that add up to it.", &[LiveCoding], false),
    ("Them: Write a function that finds duplicates in a list.\nYou: I will use a set.", "Write a function that finds duplicates in a list.", "What is the time complexity?", &[LiveCoding], false),
    ("", "", "How would you speed up a slow SQL query?", &[TechnicalKnowledge], false),
    ("", "", "Have you worked with Kafka?", &[TechnicalExperience], false),
    ("", "", "So, tell me a little bit about yourself.", &[HrBehavioral], false),
    ("", "", "Каким проектом вы больше всего гордитесь и почему?", &[TechnicalExperience], false),
    ("Them: What is a deadlock?\nYou: Two threads wait for each other.", "What is a deadlock?", "We use a lot of Go in our team.", &[Statement], false),
    ("", "", "After this call there will be one more technical interview.", &[Statement, Logistics], false),
    ("", "", "Please read the task on the screen and start.", &[Statement, Logistics], false),
    ("Them: Please read the task on the screen and start.\nYou: Okay, I will use two loops and check every pair.", "Please read the task on the screen and start.", "How would you improve it?", &[LiveCoding], false),
    ("Them: Please read the task on the screen and start.\nYou: Okay, I will use two loops and check every pair.", "Please read the task on the screen and start.", "Why did you start the second loop from i plus one?", &[LiveCoding], false),
    ("Them: Please read the task on the screen and start.\nYou: Okay, I will use two loops and check every pair.", "Please read the task on the screen and start.", "А какая сложность по памяти?", &[LiveCoding], false),
];

/// The eighteen numbers read out between the questions of a live test, sixteen of
/// which got an answer, and short sentences that do ask something.
#[rustfmt::skip]
const MEETING: &[Case] = &[
    ("Them: What are your salary expectations?\nThem: Why are you currently looking for a new job?", "Why are you currently looking for a new job?", "3.", &[SmallTalk], false),
    ("Them: What are your salary expectations?\nThem: Why are you currently looking for a new job?\nThem: 3. What is your biggest professional achievement?", "What is your biggest professional achievement?", "4.", &[SmallTalk], false),
    ("Them: What are your salary expectations?\nThem: Why are you currently looking for a new job?\nThem: 3. What is your biggest professional achievement? 4. How do you handle negative feedback?", "How do you handle negative feedback?", "5.", &[SmallTalk], false),
    ("Them: What are your salary expectations?\nThem: Why are you currently looking for a new job?\nThem: 3. What is your biggest professional achievement? 4. How do you handle negative feedback? 5.\nThem: How soon would you be able to start working with us?", "How soon would you be able to start working with us?", "6.", &[SmallTalk], false),
    ("Them: What are your salary expectations?\nThem: Why are you currently looking for a new job?\nThem: 3. What is your biggest professional achievement? 4. How do you handle negative feedback? 5.\nThem: How soon would you be able to start working with us?\nThem: 6. How did you improve the performance of your RA pipeline?", "How did you improve the performance of your RA pipeline?", "7.", &[SmallTalk], false),
    ("Them: What are your salary expectations?\nThem: Why are you currently looking for a new job?\nThem: 3. What is your biggest professional achievement? 4. How do you handle negative feedback? 5.\nThem: How soon would you be able to start working with us?\nThem: 6. How did you improve the performance of your RA pipeline? 7. What did you use RabbitMQ for?", "What did you use RabbitMQ for?", "Eight.", &[SmallTalk], false),
    ("Them: What are your salary expectations?\nThem: Why are you currently looking for a new job?\nThem: 3. What is your biggest professional achievement? 4. How do you handle negative feedback? 5.\nThem: How soon would you be able to start working with us?\nThem: 6. How did you improve the performance of your RA pipeline? 7. What did you use RabbitMQ for?\nThem: Eight. How did you optimize PostgreSQL queries in your agricultural ERP project?", "How did you optimize PostgreSQL queries in your agricultural ERP project?", "9.", &[SmallTalk], false),
    ("Them: Why are you currently looking for a new job?\nThem: 3. What is your biggest professional achievement? 4. How do you handle negative feedback? 5.\nThem: How soon would you be able to start working with us?\nThem: 6. How did you improve the performance of your RA pipeline? 7. What did you use RabbitMQ for?\nThem: Eight. How did you optimize PostgreSQL queries in your agricultural ERP project? 9.\nThem: What were your responsibilities at Soft Blues?", "What were your responsibilities at Soft Blues?", "10.", &[SmallTalk], false),
    ("Them: 3. What is your biggest professional achievement? 4. How do you handle negative feedback? 5.\nThem: How soon would you be able to start working with us?\nThem: 6. How did you improve the performance of your RA pipeline? 7. What did you use RabbitMQ for?\nThem: Eight. How did you optimize PostgreSQL queries in your agricultural ERP project? 9.\nThem: What were your responsibilities at Soft Blues? 10. Which projects did you use PostgresQL in?", "Which projects did you use PostgresQL in?", "11.", &[SmallTalk], false),
    ("Them: 3. What is your biggest professional achievement? 4. How do you handle negative feedback? 5.\nThem: How soon would you be able to start working with us?\nThem: 6. How did you improve the performance of your RA pipeline? 7. What did you use RabbitMQ for?\nThem: Eight. How did you optimize PostgreSQL queries in your agricultural ERP project? 9.\nThem: What were your responsibilities at Soft Blues? 10. Which projects did you use PostgresQL in?\nThem: 11. Have you ever worked with SAP?", "Have you ever worked with SAP?", "twelve.", &[SmallTalk], false),
    ("Them: How soon would you be able to start working with us?\nThem: 6. How did you improve the performance of your RA pipeline? 7. What did you use RabbitMQ for?\nThem: Eight. How did you optimize PostgreSQL queries in your agricultural ERP project? 9.\nThem: What were your responsibilities at Soft Blues? 10. Which projects did you use PostgresQL in?\nThem: 11. Have you ever worked with SAP?\nThem: twelve. What is your experience with developing applications in Rust?", "What is your experience with developing applications in Rust?", "13.", &[SmallTalk], false),
    ("Them: How soon would you be able to start working with us?\nThem: 6. How did you improve the performance of your RA pipeline? 7. What did you use RabbitMQ for?\nThem: Eight. How did you optimize PostgreSQL queries in your agricultural ERP project? 9.\nThem: What were your responsibilities at Soft Blues? 10. Which projects did you use PostgresQL in?\nThem: 11. Have you ever worked with SAP?\nThem: twelve. What is your experience with developing applications in Rust? 13. Have you ever worked in the banking industry?", "Have you ever worked in the banking industry?", "14.", &[SmallTalk], false),
    ("Them: 6. How did you improve the performance of your RA pipeline? 7. What did you use RabbitMQ for?\nThem: Eight. How did you optimize PostgreSQL queries in your agricultural ERP project? 9.\nThem: What were your responsibilities at Soft Blues? 10. Which projects did you use PostgresQL in?\nThem: 11. Have you ever worked with SAP?\nThem: twelve. What is your experience with developing applications in Rust? 13. Have you ever worked in the banking industry?\nThem: 14. How many years of commercial experience do you have with Apache Kafka?", "How many years of commercial experience do you have with Apache Kafka?", "15.", &[SmallTalk], false),
    ("Them: 11. Have you ever worked with SAP?\nThem: twelve. What is your experience with developing applications in Rust? 13. Have you ever worked in the banking industry?\nThem: 14. How many years of commercial experience do you have with Apache Kafka? 15. What is your experience with developing native iOS applications?", "What is your experience with developing native iOS applications?", "16.", &[SmallTalk], false),
    ("Them: 11. Have you ever worked with SAP?\nThem: twelve. What is your experience with developing applications in Rust? 13. Have you ever worked in the banking industry?\nThem: 14. How many years of commercial experience do you have with Apache Kafka? 15. What is your experience with developing native iOS applications?\nThem: 16.", "16.", "17.", &[SmallTalk], false),
    ("Them: 11. Have you ever worked with SAP?\nThem: twelve. What is your experience with developing applications in Rust? 13. Have you ever worked in the banking industry?\nThem: 14. How many years of commercial experience do you have with Apache Kafka? 15. What is your experience with developing native iOS applications?\nThem: 16. 17. Яким був ваш найбільший професійний успіх?", "Яким був ваш найбільший професійний успіх?", "18.", &[SmallTalk], false),
    ("Them: twelve. What is your experience with developing applications in Rust? 13. Have you ever worked in the banking industry?\nThem: 14. How many years of commercial experience do you have with Apache Kafka? 15. What is your experience with developing native iOS applications?\nThem: 16. 17. Яким був ваш найбільший професійний успіх?\nThem: 18. Як ви оптимізували швидкість роботи бази даних.", "Як ви оптимізували швидкість роботи бази даних.", "19.", &[SmallTalk], false),
    ("Them: 14. How many years of commercial experience do you have with Apache Kafka? 15. What is your experience with developing native iOS applications?\nThem: 16. 17. Яким був ваш найбільший професійний успіх?\nThem: 18. Як ви оптимізували швидкість роботи бази даних. 19. Чи працювали ви з мовою програмування ГУ?", "Чи працювали ви з мовою програмування ГУ?", "Двадцять.", &[SmallTalk], false),
    ("Them: Do you know Kafka?\nYou: Yes.", "Do you know Kafka?", "Okay.", &[SmallTalk], false),
    ("Them: How would you store the orders?\nYou: In one table.", "How would you store the orders?", "I see.", &[SmallTalk], false),
    ("Them: Have you worked with databases?\nYou: Yes, I prefer PostgreSQL to MongoDB.", "Have you worked with databases?", "Why?", &[TechnicalExperience, TechnicalKnowledge, SystemDesign], false),
    ("Them: Do you know Kafka?\nYou: Yes, I used it for two years.", "Do you know Kafka?", "How?", &[TechnicalExperience, TechnicalKnowledge, SystemDesign], false),
    ("Them: Have you worked with MySQL?\nYou: Yes, for three years.", "Have you worked with MySQL?", "And PostgreSQL?", &[TechnicalExperience, TechnicalKnowledge, SystemDesign], false),
    ("Them: How would you store the orders?\nYou: In one table.", "How would you store the orders?", "What about performance?", &[TechnicalExperience, TechnicalKnowledge, SystemDesign], false),
    ("Them: How do you run migrations?\nYou: Locally with a script.", "How do you run migrations?", "And in production?", &[TechnicalExperience, TechnicalKnowledge, SystemDesign], false),
    ("Them: Ви працювали з Kafka?\nYou: Так, але ми перейшли на RabbitMQ.", "Ви працювали з Kafka?", "А чому?", &[TechnicalExperience, TechnicalKnowledge, SystemDesign], false),
    ("Them: Чи оптимізували ви базу даних?\nYou: Так, запити стали швидшими.", "Чи оптимізували ви базу даних?", "Як саме?", &[TechnicalExperience, TechnicalKnowledge, SystemDesign], false),
    ("Them: Can you explain how you would.", "Can you explain how you would.", "implement authentication in this application?", &[TechnicalExperience, TechnicalKnowledge, SystemDesign], true),
];

/// Sounds and stray words the prompt does not name, and the shortest questions.
#[rustfmt::skip]
const NOISE: &[Case] = &[
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "Uh-huh.", &[Noise], false),
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "Ah.", &[Noise], false),
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "Wow!", &[Noise], false),
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "Ouch.", &[Noise], false),
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "Hehe.", &[Noise], false),
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "Second.", &[Noise], false),
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "B.", &[Noise], false),
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "Ага.", &[Noise], false),
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "Эм...", &[Noise], false),
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "Ммм.", &[Noise], false),
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "Ого!", &[Noise], false),
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "Так.", &[Noise], false),
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "And?", &[HrBehavioral, TechnicalExperience], false),
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "Such as?", &[HrBehavioral, TechnicalExperience], false),
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "For example?", &[HrBehavioral, TechnicalExperience], false),
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "Например?", &[HrBehavioral, TechnicalExperience], false),
    ("Them: What are your strengths?\nYou: I learn fast.", "What are your strengths?", "Тобто?", &[HrBehavioral, TechnicalExperience], false),
];

/// Not looked at while the prompt is tuned.
#[rustfmt::skip]
const HELD_OUT: &[Case] = &[
    ("Them: Let's design a food delivery service.", "Let's design a food delivery service.", "The restaurant confirms the order, and then a courier picks it up.", &[Statement], false),
    ("Them: Let's design a food delivery service. How would you model orders?", "How would you model orders?", "When the courier is late, the customer gets a discount.", &[Statement], false),
    ("Them: Let's design a food delivery service.\nThem: When the courier is late, the customer gets a discount.", "When the courier is late, the customer gets a discount.", "Which services would you split it into?", &[SystemDesign], false),
    ("Them: Which services would you split it into?\nYou: Orders, couriers and payments.", "Which services would you split it into?", "Why not one service?", &[SystemDesign], false),
    ("Them: Let's design a food delivery service.", "Let's design a food delivery service.", "We expect around ten thousand orders per minute.", &[Statement], false),
    ("Them: Could you tell me about a project.", "Could you tell me about a project.", "Where you had to work under pressure?", &[TechnicalExperience, HrBehavioral], true),
    ("Them: How does React decide.", "How does React decide.", "When to re-render a component?", &[TechnicalKnowledge], true),
    ("Them: Расскажите, как вы тестировали.", "Расскажите, как вы тестировали.", "Сервисы с внешними зависимостями?", &[TechnicalExperience, TechnicalKnowledge], true),
    ("Them: Как бы вы хранили сообщения?", "Как бы вы хранили сообщения?", "Если пользователь удаляет чат, сообщения остаются у собеседника.", &[Statement], false),
    ("", "", "У нас команда из восьми человек, работаем по скраму.", &[Statement], false),
    ("", "", "Какие уровни изоляции транзакций вы знаете?", &[TechnicalKnowledge], false),
    ("", "", "С какими базами данных вы работали?", &[TechnicalExperience], false),
    ("", "", "Где вы видите себя через пять лет?", &[HrBehavioral], false),
    ("", "", "Вы готовы работать удалённо из другого часового пояса?", &[HrBehavioral], false),
    ("", "", "Напишіть функцію, яка перевіряє, чи є рядок паліндромом.", &[LiveCoding], false),
    ("", "", "Як ви вирішуєте конфлікти в команді?", &[HrBehavioral], false),
    ("", "", "Can you explain the SOLID principles?", &[TechnicalKnowledge], false),
    ("", "", "Is it a good idea to store files in a database?", &[TechnicalKnowledge], false),
    ("You: I would use a queue.", "", "Okay, that makes sense.", &[SmallTalk], false),
    ("", "", "Alright, let's move on to the next part.", &[Logistics, Statement, SmallTalk], false),
    ("Them: Look at this function, it returns the wrong result.", "Look at this function, it returns the wrong result.", "How would you fix it?", &[LiveCoding], false),
    ("Them: What is a closure?", "What is a closure?", "And what is hoisting?", &[TechnicalKnowledge], false),
];

/// `cargo test --lib classifier -- --ignored --nocapture`, with the model loaded
/// in LM Studio. `CLASSIFIER_MODEL` picks another one.
#[tokio::test]
#[ignore]
async fn evaluate_with_a_real_model() {
    let model = std::env::var("CLASSIFIER_MODEL").unwrap_or_else(|_| "qwen3.5-4b".into());
    let classifier = LlmClassifier::new(config(None, &model), None, None).unwrap();
    classifier.warm_up().await.unwrap();

    let mut times = Vec::new();
    for (set, cases) in [("live", LIVE), ("cases", CASES), ("meeting", MEETING), ("noise", NOISE), ("held out", HELD_OUT)] {
        let (mut missed, mut extra, mut wrong, mut bad_join) = (0, 0, 0, 0);
        for &(context, previous, target, expected, continues) in cases {
            let previous = Some(previous).filter(|text| !text.is_empty());
            let started = std::time::Instant::now();
            let judgement = classifier.classify(target, context, previous).await.unwrap();
            times.push(started.elapsed().as_millis());
            let asks = expected[0].needs_answer();
            let answered = judgement.category.needs_answer();
            let problem = if asks && !answered {
                missed += 1;
                "missed"
            } else if answered && !asks {
                extra += 1;
                "extra"
            } else if asks && !expected.contains(&judgement.category) {
                wrong += 1;
                "wrong category"
            } else if asks && judgement.continues != continues {
                bad_join += 1;
                "wrong join"
            } else {
                continue;
            };
            println!("{problem}: {target} -> {judgement:?}");
        }
        println!(
            "{set}: {} cases, missed {missed}, extra {extra}, wrong category {wrong}, wrong join {bad_join}",
            cases.len()
        );
    }
    times.sort_unstable();
    println!("median {} ms, max {} ms", times[times.len() / 2], times[times.len() - 1]);
}
