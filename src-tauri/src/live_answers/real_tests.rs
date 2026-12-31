//! The whole way of several answers with a real model: the queue, the dispatcher,
//! the provider's stream and what the windows are told.
//!
//! `cargo test --lib live_answers::real_tests -- --ignored --nocapture`, with LM
//! Studio running and a model in it that takes three requests at once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Listener, Manager};

use crate::commands::intelligence_commands::stop_generation;
use crate::intelligence::IntelligenceEngine;
use crate::live_answers::AnswerSettings;
use crate::llm::{LLMRouter, ProviderConfig};
use crate::pipeline::questions::queue::{Classified, Outbox, Verdict};
use crate::pipeline::questions::sentences::Sentence;
use crate::pipeline::side::Party;
use crate::state::{AppState, LiveMeeting};

/// What the windows heard of one answer.
#[derive(Default, Clone, Debug)]
struct Heard {
    question: String,
    first_word: Option<Instant>,
    ended: Option<Instant>,
    status: String,
    text: String,
}

/// By request id.
type Log = Arc<Mutex<HashMap<String, Heard>>>;

fn listen(app: &AppHandle) -> Log {
    let log = Log::default();
    let heard = log.clone();
    app.listen_any("live_question_queue", move |event| {
        let queue: serde_json::Value = serde_json::from_str(event.payload()).unwrap();
        for active in queue["active"].as_array().unwrap() {
            let id = active["request_id"].as_str().unwrap().to_string();
            heard.lock().unwrap().entry(id).or_default().question = active["question_id"].as_str().unwrap_or("").into();
        }
    });
    let heard = log.clone();
    app.listen_any("llm_stream_token", move |event| {
        let token: serde_json::Value = serde_json::from_str(event.payload()).unwrap();
        let mut heard = heard.lock().unwrap();
        let answer = heard.entry(token["request_id"].as_str().unwrap().into()).or_default();
        answer.first_word.get_or_insert_with(Instant::now);
        answer.text += token["token"].as_str().unwrap();
    });
    let heard = log.clone();
    app.listen_any("live_answer_finished", move |event| {
        let finished: serde_json::Value = serde_json::from_str(event.payload()).unwrap();
        let mut heard = heard.lock().unwrap();
        let answer = heard.entry(finished["request_id"].as_str().unwrap().into()).or_default();
        (answer.ended, answer.status) = (Some(Instant::now()), finished["status"].as_str().unwrap().into());
    });
    log
}

fn hear(outbox: &dyn Outbox, id: u64, text: &str) {
    outbox.deliver(Classified {
        sentence: Sentence { id, party: Party::Them, turn_id: id, text: text.into(), span: 0..text.len(), turn_start_ms: 0, ready_at_ms: id, spoken_ms: None },
        pieces: Vec::new(),
        context: String::new(),
        verdict: Verdict::Answer(None),
    });
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(40), "no {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The most answers that were written at one moment.
fn most_at_once(answers: &[Heard]) -> usize {
    let spans: Vec<_> = answers.iter().filter_map(|answer| Some((answer.first_word?, answer.ended?))).collect();
    spans.iter().map(|(start, _)| spans.iter().filter(|(from, to)| from <= start && start < to).count()).max().unwrap_or(0)
}

#[test]
#[ignore = "needs LM Studio with a model"]
fn several_answers_run_beside_each_other_and_none_touches_another() {
    crate::logging::init();
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    let model = tauri::async_runtime::block_on(async {
        let models: serde_json::Value = reqwest::get("http://127.0.0.1:1234/api/v0/models").await.unwrap().json().await.unwrap();
        let models = models["data"].as_array().unwrap().clone();
        models.iter().find(|model| model["state"] == "loaded").expect("a loaded model")["id"].as_str().unwrap().to_string()
    });

    let mut router = LLMRouter::new();
    let config: ProviderConfig = serde_json::from_value(serde_json::json!({ "provider_type": "lm_studio", "thinking": "off" })).unwrap();
    router.set_provider(config).unwrap();
    router.set_active_model(model);
    let mut state = AppState::new();
    state.llm = Some(Arc::new(Mutex::new(router)));
    state.intelligence = Some(Arc::new(Mutex::new(IntelligenceEngine::new())));
    let app = tauri::Builder::default().any_thread().manage(state).build(context).unwrap();
    let app = app.handle().clone();
    let state = app.state::<AppState>();
    let log = listen(&app);
    let questions = ["What is a B-tree index?", "How do you make a message consumer idempotent?", "What does optimistic locking mean?"];

    for (round, at_once) in [1, 3].into_iter().enumerate() {
        let id = format!("round-{round}");
        *state.live_meeting.lock().unwrap() = Some(LiveMeeting { id: id.clone(), start_ms: 0 });
        crate::pipeline::trace::start(&id);
        let outbox = state.live_answers.start_meeting(&id, AnswerSettings { auto_answer: true, at_once }, &app);
        log.lock().unwrap().clear();
        let started = Instant::now();
        for (n, question) in questions.iter().enumerate() {
            hear(outbox.as_ref(), n as u64 + 1, question);
        }
        wait_for("three finished answers", || log.lock().unwrap().values().filter(|answer| answer.ended.is_some()).count() == 3);
        let mut answers: Vec<Heard> = log.lock().unwrap().values().cloned().collect();
        answers.sort_by(|a, b| a.question.cmp(&b.question));
        println!("--- {at_once} at once: all done after {:?}, most written at one moment: {}", started.elapsed(), most_at_once(&answers));
        for answer in &answers {
            println!("{} {} first word after {:?}: {}", answer.question, answer.status, answer.first_word.unwrap() - started, answer.text.replace('\n', " "));
        }
        assert!(answers.iter().all(|answer| answer.status == "Answered"));
        assert_eq!(most_at_once(&answers), at_once);
        let about = ["index", "idempoten", "lock"];
        assert!(answers.iter().zip(about).all(|(answer, word)| answer.text.to_lowercase().contains(word)), "each answers its own question");
        state.live_answers.end_meeting(&id, &state, &app);
        crate::pipeline::trace::finish(&id);
    }

    // One of two is stopped: the other goes on, and what waited takes the place.
    let id = "stopped";
    *state.live_meeting.lock().unwrap() = Some(LiveMeeting { id: id.into(), start_ms: 0 });
    let outbox = state.live_answers.start_meeting(id, AnswerSettings { auto_answer: true, at_once: 2 }, &app);
    log.lock().unwrap().clear();
    for (n, question) in questions.iter().enumerate() {
        hear(outbox.as_ref(), n as u64 + 1, question);
    }
    let first = || log.lock().unwrap().iter().find(|(_, answer)| answer.question == "s1" && answer.first_word.is_some()).map(|(id, _)| id.clone());
    wait_for("the first answer's words", || first().is_some());
    stop_generation(&state, &app, &first().unwrap(), "by the test");
    wait_for("three ended answers", || log.lock().unwrap().values().filter(|answer| answer.ended.is_some()).count() == 3);
    let mut ended: Vec<_> = log.lock().unwrap().values().map(|answer| (answer.question.clone(), answer.status.clone())).collect();
    ended.sort();
    assert_eq!(ended, [("s1", "Cancelled"), ("s2", "Answered"), ("s3", "Answered")].map(|(q, s)| (q.to_string(), s.to_string())));
    state.live_answers.end_meeting(id, &state, &app);
    crate::logging::flush(Duration::from_secs(2));
}
