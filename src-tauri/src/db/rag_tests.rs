use super::*;
use crate::db::{migrations, workspace_migrations};

fn database() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    migrations::run(&conn).unwrap();
    workspace_migrations::run_steps(&conn, None, workspace_migrations::STEPS).unwrap();
    conn
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn section(id: &str, parent: Option<&str>, kind: &'static str) -> SectionRecord {
    SectionRecord { section_id: id.into(), parent_id: parent.map(str::to_string), position: 0, kind, title: id.into() }
}

fn chunk(id: &str, file: &str, section: Option<&str>, text: &str) -> ChunkRecord {
    ChunkRecord {
        chunk_id: id.into(),
        file_id: file.into(),
        chunk_index: 0,
        text: text.into(),
        token_count: 1,
        source_type: "file".into(),
        section_id: section.map(str::to_string),
        kind: "block",
    }
}

#[test]
fn the_step_empties_the_index_and_can_run_again() {
    let conn = Connection::open_in_memory().unwrap();
    migrations::run(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO rag_chunks (chunk_id, file_id, chunk_index, text, token_count, source_type, created_at)
         VALUES ('old', 'd1', 0, 'budget', 1, 'file', 'now');
         INSERT INTO rag_embeddings (chunk_id, embedding) VALUES ('old', x'00');
         INSERT INTO meetings (id, title, start_time) VALUES ('m1', 'Call', '2026-01-01T10:00:00Z');
         INSERT INTO context_resources (id, name, file_type, file_path, loaded_at, index_status)
         VALUES ('d1', 'd1', 'txt', 'x', 'now', 'indexed');",
    )
    .unwrap();
    migrate_sections(&conn).unwrap();
    migrate_sections(&conn).unwrap();
    for table in ["rag_chunks", "rag_embeddings", "rag_sections"] {
        assert_eq!(count(&conn, &format!("SELECT COUNT(*) FROM {table}")), 0, "{table}");
    }
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM rag_fts WHERE rag_fts MATCH 'budget'"), 0);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM context_resources WHERE index_status = 'none'"), 1);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM meetings"), 1);
}

#[test]
fn a_file_is_replaced_whole_and_deleted_with_its_sections() {
    let conn = database();
    let put = |file: &str, text: &str| {
        let (root, id) = (format!("{file}-root"), format!("{file}-chunk"));
        replace_file_index(&conn, file, &[section(&root, None, "root")], &[chunk(&id, file, Some(&root), text)]).unwrap();
        store_embedding(&conn, &id, &[0]).unwrap();
    };
    put("a", "first");
    put("b", "other");
    put("a", "second");
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM rag_chunks"), 2);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM rag_sections"), 2);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM rag_fts WHERE rag_fts MATCH 'first'"), 0);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM rag_fts WHERE rag_fts MATCH 'second'"), 1);

    delete_chunks_by_file(&conn, "a").unwrap();
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM rag_sections WHERE file_id = 'b'"), 1);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM rag_sections"), 1);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM rag_embeddings"), 1);
    clear_all_chunks(&conn).unwrap();
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM rag_sections"), 0);
}

#[test]
fn a_chunk_belongs_to_the_nearest_heading_above_it() {
    let conn = database();
    let sections = [
        section("root", None, "root"),
        section("work", Some("root"), "heading"),
        section("shop", Some("work"), "heading"),
        section("stack", Some("shop"), "label"),
    ];
    let chunks = [
        chunk("in-root", "a", Some("root"), "x"),
        chunk("in-shop", "a", Some("shop"), "x"),
        chunk("in-stack", "a", Some("stack"), "x"),
        chunk("of-talk", "a", None, "x"),
    ];
    replace_file_index(&conn, "a", &sections, &chunks).unwrap();
    let mut found = get_headings(&conn, Some(&["a".to_string()])).unwrap();
    found.sort();
    assert_eq!(found, [("in-shop".into(), "shop".into()), ("in-stack".into(), "shop".into())]);
    assert!(get_headings(&conn, Some(&["b".to_string()])).unwrap().is_empty());
}
