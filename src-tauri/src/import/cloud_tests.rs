use super::super::mock_http::{serve, Reply};
use super::*;

fn no_stop() -> Result<(), JobError> {
    Ok(())
}

fn dg(base: &str) -> DeepgramRequest {
    DeepgramRequest { base_url: base.to_string(), api_key: "test-key".into(), language: "en-US".into(), keyterms: vec!["NexQ".into(), "Kubernetes".into()] }
}

const DG_UTTERANCES: &str = r#"{"results":{"utterances":[
  {"start":0.5,"end":3.25,"confidence":0.98,"channel":0,"transcript":"Hello everyone, welcome.","speaker":0,"id":"a"},
  {"start":3.6,"end":6.0,"confidence":0.97,"channel":0,"transcript":"Thanks for having me.","speaker":1,"id":"b"},
  {"start":6.1,"end":6.3,"confidence":0.5,"channel":0,"transcript":"  ","speaker":1,"id":"c"}
]}}"#;

#[test]
fn the_deepgram_address_asks_for_diarization_utterances_and_the_keyterms() {
    let url = dg("https://api.deepgram.com").url();
    assert!(url.starts_with("https://api.deepgram.com/v1/listen?"), "{url}");
    for want in ["model=nova-3", "punctuate=true", "smart_format=true", "diarize=true", "utterances=true", "language=en-US", "keyterm=NexQ", "keyterm=Kubernetes"] {
        assert!(url.contains(want), "{want} missing from {url}");
    }
    // A trailing slash on the base does not double up; a term with spaces is encoded.
    let mut req = dg("http://127.0.0.1:9/");
    req.keyterms = vec!["Acme Corp".into()];
    assert!(req.url().starts_with("http://127.0.0.1:9/v1/listen?"));
    assert!(req.url().contains("keyterm=Acme%20Corp"), "{}", req.url());
}

#[test]
fn automatic_language_is_deepgrams_multilingual_mode() {
    let mut req = dg("https://x");
    req.language = "auto".into();
    assert!(req.url().contains("language=multi"), "{}", req.url());
    req.language = "fr-FR".into();
    assert!(req.url().contains("language=fr"), "{}", req.url());
}

#[test]
fn deepgram_utterances_become_lines_with_one_based_speakers() {
    let lines = parse_deepgram(DG_UTTERANCES).unwrap();
    assert_eq!(lines.len(), 2, "the blank utterance is dropped");
    assert_eq!(lines[0], FileSegment { start_ms: 500, end_ms: 3250, text: "Hello everyone, welcome.".into(), speaker: Some(1) });
    assert_eq!((lines[1].start_ms, lines[1].speaker), (3600, Some(2)));
}

/// One utterance with the words of `(word, start, end, speaker)`; its own speaker is the first word's.
fn utterance_body(words: &[(&str, f64, f64, Option<u32>)]) -> String {
    let transcript = words.iter().map(|w| w.0).collect::<Vec<_>>().join(" ");
    let words: Vec<serde_json::Value> = words
        .iter()
        .map(|(w, start, end, sid)| {
            let mut word = serde_json::json!({"word": w.to_lowercase(), "punctuated_word": w, "start": start, "end": end});
            if let Some(sid) = sid {
                word["speaker"] = serde_json::json!(sid);
            }
            word
        })
        .collect();
    let speaker = words[0].get("speaker").cloned();
    let mut utterance = serde_json::json!({"start": words[0]["start"], "end": words.last().unwrap()["end"], "transcript": transcript, "words": words});
    if let Some(speaker) = speaker {
        utterance["speaker"] = speaker;
    }
    serde_json::json!({"results": {"utterances": [utterance]}}).to_string()
}

#[test]
fn an_utterance_is_cut_where_the_word_speaker_changes() {
    let body = utterance_body(&[
        ("Where", 1.0, 1.3, Some(0)),
        ("are", 1.3, 1.5, Some(0)),
        ("we", 1.5, 1.8, Some(0)),
        ("Right,", 2.0, 2.4, Some(1)),
        ("let's", 2.4, 2.7, Some(1)),
        ("check.", 2.7, 3.2, Some(1)),
    ]);
    let lines = parse_deepgram(&body).unwrap();
    assert_eq!(
        lines,
        [
            FileSegment { start_ms: 1000, end_ms: 1800, text: "Where are we".into(), speaker: Some(1) },
            FileSegment { start_ms: 2000, end_ms: 3200, text: "Right, let's check.".into(), speaker: Some(2) },
        ]
    );
}

#[test]
fn a_one_word_interjection_is_absorbed_into_the_surrounding_speaker() {
    let body = utterance_body(&[
        ("We", 0.0, 0.3, Some(0)),
        ("should", 0.3, 0.6, Some(0)),
        ("yeah", 0.6, 0.9, Some(1)),
        ("ship", 0.9, 1.2, Some(0)),
        ("it.", 1.2, 1.5, Some(0)),
    ]);
    let lines = parse_deepgram(&body).unwrap();
    assert_eq!(lines, [FileSegment { start_ms: 0, end_ms: 1500, text: "We should yeah ship it.".into(), speaker: Some(1) }]);
}

#[test]
fn a_short_run_in_time_is_absorbed_but_a_real_turn_between_the_same_speaker_is_kept() {
    // Two words in 0.4 s between the same speaker: a flicker.
    let flicker = utterance_body(&[
        ("So", 0.0, 0.3, Some(0)),
        ("we", 0.3, 0.6, Some(0)),
        ("oh", 0.6, 0.8, Some(1)),
        ("yes", 0.8, 1.0, Some(1)),
        ("agree", 1.0, 1.4, Some(0)),
        ("then.", 1.4, 1.8, Some(0)),
    ]);
    assert_eq!(parse_deepgram(&flicker).unwrap().len(), 1);
    // Three words in 1.2 s: someone else answering.
    let turn = utterance_body(&[
        ("So", 0.0, 0.3, Some(0)),
        ("we", 0.3, 0.6, Some(0)),
        ("I", 0.6, 0.9, Some(1)),
        ("do", 0.9, 1.2, Some(1)),
        ("agree", 1.2, 1.8, Some(1)),
        ("then.", 1.8, 2.1, Some(0)),
        ("Good.", 2.1, 2.5, Some(0)),
    ]);
    let lines = parse_deepgram(&turn).unwrap();
    assert_eq!(lines.iter().map(|l| (l.text.as_str(), l.speaker)).collect::<Vec<_>>(), [("So we", Some(1)), ("I do agree", Some(2)), ("then. Good.", Some(1))]);
}

#[test]
fn the_same_speaker_across_utterances_stays_in_separate_lines() {
    let body = r#"{"results":{"utterances":[
      {"start":0.0,"end":1.0,"transcript":"First part.","speaker":0,"words":[
        {"word":"first","punctuated_word":"First","start":0.0,"end":0.5,"speaker":0},
        {"word":"part","punctuated_word":"part.","start":0.5,"end":1.0,"speaker":0}]},
      {"start":1.5,"end":2.5,"transcript":"Second part.","speaker":0,"words":[
        {"word":"second","punctuated_word":"Second","start":1.5,"end":2.0,"speaker":0},
        {"word":"part","punctuated_word":"part.","start":2.0,"end":2.5,"speaker":0}]}
    ]}}"#;
    let lines = parse_deepgram(body).unwrap();
    assert_eq!(lines.iter().map(|l| (l.start_ms, l.end_ms, l.text.as_str(), l.speaker)).collect::<Vec<_>>(), [(0, 1000, "First part.", Some(1)), (1500, 2500, "Second part.", Some(1))]);
}

#[test]
fn an_utterance_without_word_speakers_or_words_is_unchanged() {
    let no_speakers = utterance_body(&[("Hello", 0.0, 0.4, None), ("there.", 0.4, 0.9, None)]);
    let lines = parse_deepgram(&no_speakers).unwrap();
    assert_eq!(lines, [FileSegment { start_ms: 0, end_ms: 900, text: "Hello there.".into(), speaker: None }]);
    // Words that do not read as the transcript (no spaces between words in some languages) cannot be cut.
    let mut body: serde_json::Value = serde_json::from_str(&utterance_body(&[("a", 0.0, 0.5, Some(0)), ("b", 0.5, 1.0, Some(0)), ("c", 1.0, 1.5, Some(1)), ("d", 1.5, 2.0, Some(1))])).unwrap();
    body["results"]["utterances"][0]["transcript"] = serde_json::json!("abcd");
    let lines = parse_deepgram(&body.to_string()).unwrap();
    assert_eq!(lines, [FileSegment { start_ms: 0, end_ms: 2000, text: "abcd".into(), speaker: Some(1) }]);
}

#[test]
fn without_utterances_the_words_are_grouped_by_speaker_and_by_pause() {
    let body = r#"{"results":{"channels":[{"alternatives":[{"words":[
      {"word":"hi","punctuated_word":"Hi","start":0.0,"end":0.3,"speaker":0},
      {"word":"there","punctuated_word":"there.","start":0.35,"end":0.7,"speaker":0},
      {"word":"hello","punctuated_word":"Hello","start":0.8,"end":1.1,"speaker":1},
      {"word":"again","punctuated_word":"again","start":1.15,"end":1.5,"speaker":1},
      {"word":"later","punctuated_word":"Later","start":4.0,"end":4.4,"speaker":1}
    ]}]}]}}"#;
    let lines = parse_deepgram(body).unwrap();
    assert_eq!(lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["Hi there.", "Hello again", "Later"]);
    assert_eq!(lines.iter().map(|l| l.speaker).collect::<Vec<_>>(), [Some(1), Some(2), Some(2)]);
    assert_eq!((lines[2].start_ms, lines[2].end_ms), (4000, 4400));
}

#[test]
fn a_deepgram_answer_that_is_not_a_transcript_is_an_error() {
    assert!(parse_deepgram("<html>").is_err());
    assert!(parse_deepgram(r#"{"error":"x"}"#).is_err());
    assert!(parse_deepgram(r#"{"results":{"utterances":[],"channels":[]}}"#).unwrap().is_empty());
}

#[tokio::test]
async fn deepgram_gets_the_file_with_the_key_and_gives_back_the_speakers() {
    let mock = serve(|_, _| Reply::json(200, DG_UTTERANCES)).await;
    let samples = (0..32_000).map(|n| ((n as f64 * 0.3).sin() * 4000.0) as i16).collect::<Vec<_>>();
    let opus = crate::audio::encoder::encode_mono_samples_to_opus(&samples).unwrap();
    let lines = deepgram(&crate::net::client(), &dg(&mock.base), opus.clone(), &no_stop, &|_| {}).await.unwrap();
    assert_eq!(lines.len(), 2);
    assert_eq!(mock.count(), 1);
    let sent = mock.request(0);
    assert_eq!(sent.method, "POST");
    assert!(sent.target.starts_with("/v1/listen?") && sent.target.contains("diarize=true") && sent.target.contains("keyterm=NexQ"), "{}", sent.target);
    assert_eq!(sent.headers.get("authorization").map(String::as_str), Some("Token test-key"));
    assert_eq!(sent.headers.get("content-type").map(String::as_str), Some("audio/ogg"));
    assert_eq!(&sent.body[..4], b"OggS", "the audio is sent as Ogg Opus");
    assert_eq!(sent.body, opus);
}

#[tokio::test]
async fn deepgram_refusals_say_what_to_do() {
    let bad_key = serve(|_, _| Reply::json(401, r#"{"err_code":"INVALID_AUTH"}"#)).await;
    let err = deepgram(&crate::net::client(), &dg(&bad_key.base), vec![0; 100], &no_stop, &|_| {}).await.unwrap_err();
    assert_eq!(err, JobError::Failed(UserError::new("import.serviceKeyRejected").with("service", "Deepgram")));
    let broke = serve(|_, _| Reply::json(402, "{}")).await;
    let JobError::Failed(m) = deepgram(&crate::net::client(), &dg(&broke.base), vec![0; 100], &no_stop, &|_| {}).await.unwrap_err() else { panic!() };
    assert!(m.message.contains("no credit"), "{m}");
    let odd = serve(|_, _| Reply::json(400, r#"{"err_msg":"Corrupt audio"}"#)).await;
    let JobError::Failed(m) = deepgram(&crate::net::client(), &dg(&odd.base), vec![0; 100], &no_stop, &|_| {}).await.unwrap_err() else { panic!() };
    assert!(m.message.contains("400") && m.message.contains("Corrupt audio"), "{m}");
}

#[tokio::test]
async fn an_unreachable_provider_is_named() {
    let err = deepgram(&crate::net::client(), &dg("http://127.0.0.1:1"), vec![0; 10], &no_stop, &|_| {}).await.unwrap_err();
    let JobError::Failed(m) = err else { panic!() };
    assert!(m.message.starts_with("Could not reach Deepgram"), "{m}");
}
