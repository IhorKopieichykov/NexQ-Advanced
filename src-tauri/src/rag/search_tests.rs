use rusqlite::{params, Connection};

use super::{search, Found, SearchText};
use crate::db::migrations;
use crate::rag::config::RagConfig;
use crate::rag::{load_embeddings, vector_store};

/// A unit vector whose similarity to `[1, 0]` is `similarity`.
fn at(similarity: f32) -> [f32; 2] {
    [similarity, (1.0 - similarity * similarity).sqrt()]
}

/// An index of chunks `(id, text, similarity to the question)`.
fn index(chunks: &[(&str, &str, f32)]) -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    migrations::run(&conn).unwrap();
    for (id, text, similarity) in chunks {
        conn.execute(
            "INSERT INTO rag_chunks (chunk_id, file_id, chunk_index, text, token_count, source_type, created_at)
             VALUES (?1, 'doc', 0, ?2, 5, 'file', 'now')",
            params![id, text],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO rag_embeddings (chunk_id, embedding) VALUES (?1, ?2)",
            params![id, vector_store::f32_vec_to_bytes(&at(*similarity))],
        )
        .unwrap();
    }
    conn
}

fn config(top_k: usize, threshold: f32) -> RagConfig {
    RagConfig { top_k, similarity_threshold: threshold, ..RagConfig::default() }
}

fn find(conn: &Connection, texts: &[SearchText], config: &RagConfig) -> Found {
    search(conn, texts, config, &load_embeddings(conn, None).unwrap(), None).unwrap()
}

fn question(text: &str) -> SearchText<'_> {
    SearchText { text, embedding: Some(&[1.0, 0.0]) }
}

fn ids(found: &Found) -> Vec<&str> {
    found.chunks.iter().map(|chunk| chunk.chunk_id.as_str()).collect()
}

/// One chunk about the question, one close to it, and the rest of the library.
fn library() -> Connection {
    index(&[
        ("best", "salary expectation", 0.70),
        ("close", "compensation package", 0.66),
        ("far", "frontend work", 0.52),
        ("further", "backend work", 0.50),
        ("furthest", "cloud work", 0.48),
    ])
}

#[test]
fn chunks_much_weaker_than_the_best_are_left_out() {
    let found = find(&library(), &[question("salary")], &config(5, 0.0));
    assert_eq!(ids(&found), ["best", "close"]);
    assert_eq!(found.cut, 3);
    assert!((found.chunks[0].normalized_score - 0.70).abs() < 1e-3, "the score is the similarity");
}

#[test]
fn a_shared_word_does_not_make_a_chunk_relevant() {
    let conn = library();
    assert_eq!(ids(&find(&conn, &[question("salary for cloud work")], &config(5, 0.0))), ["best", "close"]);
}

#[test]
fn top_k_is_a_limit_and_the_threshold_can_leave_nothing() {
    let conn = library();
    assert_eq!(ids(&find(&conn, &[question("salary")], &config(1, 0.0))), ["best"]);
    assert_eq!(ids(&find(&conn, &[question("salary")], &config(5, 0.68))), ["best"]);
    let none = find(&conn, &[question("salary")], &config(5, 0.8));
    assert!(none.chunks.is_empty());
    assert_eq!(none.cut, 5);
}

#[test]
fn the_talk_adds_to_the_chunks_of_the_question_within_the_limit() {
    let conn = library();
    let toward_far = at(0.52);
    let talk = SearchText { text: "frontend", embedding: Some(&toward_far) };
    let found = find(&conn, &[question("salary"), talk], &config(5, 0.0));
    assert_eq!(ids(&found)[..2], ["best", "close"]);
    assert!(ids(&found).contains(&"far"));
    assert!(found.chunks.len() <= 4);

    let talk = SearchText { text: "frontend", embedding: Some(&toward_far) };
    let found = find(&conn, &[question("salary"), talk], &config(2, 0.0));
    assert_eq!(found.chunks.len(), 2);
    assert_eq!(ids(&found)[0], "best");
}

#[test]
fn keyword_mode_and_an_index_of_another_model_go_by_the_words() {
    let conn = library();
    let found = find(&conn, &[SearchText { text: "What about cloud?", embedding: None }], &config(5, 0.3));
    assert_eq!(ids(&found), ["furthest"]);
    let found = find(&conn, &[SearchText { text: "What about cloud?", embedding: Some(&[1.0, 0.0, 0.0]) }], &config(5, 0.3));
    assert_eq!(ids(&found), ["furthest"]);
}
