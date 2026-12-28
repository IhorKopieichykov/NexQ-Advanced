//! A document outside the allowed set never reaches a result, however well it
//! ranks: the filter is applied before the top candidates are taken.

use rusqlite::{params, Connection};

use super::config::RagConfig;
use super::search::{search, Found, SearchText};
use super::{fts_store, load_embeddings, vector_store};
use crate::db::{migrations, workspace_migrations};

fn index() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    migrations::run(&conn).unwrap();
    workspace_migrations::run_steps(&conn, None, workspace_migrations::STEPS).unwrap();
    conn
}

fn chunk(conn: &Connection, id: &str, file: &str, text: &str, vector: &[f32]) {
    conn.execute(
        "INSERT INTO rag_chunks (chunk_id, file_id, chunk_index, text, token_count, source_type, created_at)
         VALUES (?1, ?2, 0, ?3, 5, 'file', 'now')",
        params![id, file, text],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO rag_embeddings (chunk_id, embedding) VALUES (?1, ?2)",
        params![id, vector_store::f32_vec_to_bytes(vector)],
    )
    .unwrap();
}

/// Two documents: the other one ranks first for the query on every measure.
fn two_documents() -> Connection {
    let conn = index();
    chunk(&conn, "allowed", "doc-a", "budget notes CANARY_ALLOWED", &[0.98, 0.199, 0.0]);
    chunk(&conn, "other", "doc-b", "budget budget budget budget CANARY_OTHER", &[1.0, 0.0, 0.0]);
    conn
}

fn config(top_k: usize) -> RagConfig {
    RagConfig { top_k, similarity_threshold: 0.0, ..RagConfig::default() }
}

fn find(conn: &Connection, text: &str, config: &RagConfig, allowed: Option<&[String]>) -> Found {
    let stored = load_embeddings(conn, allowed).unwrap();
    let texts = [SearchText { text, embedding: Some(&[1.0, 0.0, 0.0]), is_question: true }];
    search(conn, &texts, config, &stored, allowed).unwrap()
}

fn files(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

#[test]
fn keyword_search_is_filtered_before_the_top_candidates() {
    let conn = two_documents();
    let all = fts_store::search_words(&conn, &["budget"], 1, None).unwrap();
    assert_eq!(all[0].0, "other", "the other document ranks first unfiltered");
    let allowed = files(&["doc-a"]);
    let found = fts_store::search_words(&conn, &["budget"], 1, Some(&allowed)).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, "allowed");
    assert!(fts_store::search_words(&conn, &["budget"], 5, Some(&[])).unwrap().is_empty());
}

#[test]
fn semantic_search_with_fake_vectors_never_returns_a_document_outside_the_set() {
    let conn = two_documents();
    let semantic = RagConfig { search_mode: "semantic".into(), ..config(1) };
    assert!(find(&conn, "", &semantic, None).chunks[0].text.contains("CANARY_OTHER"));

    let found = find(&conn, "", &semantic, Some(&files(&["doc-a"]))).chunks;
    assert_eq!(found.len(), 1);
    assert!(found[0].text.contains("CANARY_ALLOWED") && !found[0].text.contains("CANARY_OTHER"));
}

#[test]
fn hybrid_search_uses_the_filter_in_both_halves() {
    let conn = two_documents();
    let found = find(&conn, "budget", &config(5), Some(&files(&["doc-a"]))).chunks;
    assert!(!found.is_empty());
    assert!(found.iter().all(|c| c.text.contains("CANARY_ALLOWED")));
    // With both documents allowed, both can be found.
    assert_eq!(find(&conn, "budget", &config(5), Some(&files(&["doc-a", "doc-b"]))).chunks.len(), 2);
    // A document that is in no scope is never found.
    assert!(find(&conn, "budget", &config(5), Some(&[])).chunks.is_empty());
}

#[test]
fn live_transcript_chunks_pass_only_when_their_file_is_allowed() {
    let conn = index();
    conn.execute(
        "INSERT INTO rag_chunks (chunk_id, file_id, chunk_index, text, token_count, source_type, created_at)
         VALUES ('t', 'transcript_abc', 0, 'budget talk CANARY_TRANSCRIPT', 5, 'transcript', 'now')",
        [],
    )
    .unwrap();
    let docs = files(&["doc-a"]);
    assert!(fts_store::search_words(&conn, &["budget"], 5, Some(&docs)).unwrap().is_empty());
    let with_transcript = files(&["doc-a", "transcript_abc"]);
    assert_eq!(fts_store::search_words(&conn, &["budget"], 5, Some(&with_transcript)).unwrap().len(), 1);
}

#[test]
fn the_live_transcript_is_found_only_by_the_meeting_that_owns_it() {
    use super::RagManager;
    let mut rag = RagManager::new(RagConfig { include_transcript: true, ..RagConfig::default() });
    // Nobody owns it yet: no meeting finds it.
    assert_eq!(rag.transcript_file_id_for("m1"), None);
    rag.transcript_indexer_mut().unwrap().set_owner(Some("m1".to_string()));
    let id = rag.transcript_file_id_for("m1").expect("the owner finds it");
    assert!(id.starts_with("transcript_m1_"), "{id}");
    assert_eq!(rag.transcript_file_id_for("m2"), None, "another meeting never does");
    assert_eq!(rag.transcript_file_id_for(""), None);
    // The meeting ends: nobody does.
    rag.transcript_indexer_mut().unwrap().set_owner(None);
    assert_eq!(rag.transcript_file_id_for("m1"), None);
    // A pattern matches one meeting's file ids only (`_` and `%` are literal).
    let pattern = super::transcript_indexer::file_id_pattern("m_1");
    assert_eq!(pattern, r"transcript\_m\_1\_%");
}

#[tokio::test]
async fn finding_nothing_is_not_the_same_as_having_nothing_indexed() {
    use std::sync::{Arc, Mutex};
    let dir = std::env::temp_dir().join(format!("nexq-rag-retrieve-{}", std::process::id()));
    let db = crate::db::DatabaseManager::new(dir.clone()).unwrap();
    chunk(db.connection(), "a", "doc-a", "budget notes", &[1.0, 0.0, 0.0]);
    let db = Arc::new(Mutex::new(db));
    // Keyword mode asks no embedding server.
    let config = RagConfig { search_mode: "keyword".into(), ..RagConfig::default() };
    let (indexed, other) = (files(&["doc-a"]), files(&["doc-b"]));

    let budget = super::RagManager::retrieve(&db, Some("What was the budget of the project?"), "", &config, Some(&indexed)).await.unwrap();
    assert_eq!(budget.unwrap().chunks.len(), 1);
    // The documents were searched and have nothing on it: they are not sent whole instead.
    let kafka = super::RagManager::retrieve(&db, Some("Have you used Apache Kafka in production?"), "", &config, Some(&indexed)).await.unwrap();
    assert!(kafka.unwrap().chunks.is_empty());
    let unindexed = super::RagManager::retrieve(&db, Some("What was the budget of the project?"), "", &config, Some(&other)).await.unwrap();
    assert!(unindexed.is_none());
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}
