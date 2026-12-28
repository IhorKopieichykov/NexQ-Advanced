use rusqlite::{params, Connection};

use super::query::Word;

/// A word in a larger share of the chunks says little about any of them.
const RARE_SHARE: f64 = 0.08;

/// The files as the queries take them: a JSON list, or NULL for every file.
fn allowed(files: Option<&[String]>) -> Result<Option<String>, String> {
    files.map(serde_json::to_string).transpose().map_err(|e| e.to_string())
}

/// The words that tell chunks apart: those in the index that are rare in it or
/// look like a name. Only the chunks of `files` count (None = all).
pub fn telling_words<'a>(conn: &Connection, words: &[Word<'a>], files: Option<&[String]>) -> Result<Vec<&'a str>, String> {
    let allowed = allowed(files)?;
    let all: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM rag_chunks WHERE ?1 IS NULL OR file_id IN (SELECT value FROM json_each(?1))",
            params![allowed],
            |row| row.get(0),
        )
        .map_err(|e| format!("Counting chunks failed: {}", e))?;
    let mut stmt = conn
        .prepare(
            "SELECT COUNT(*) FROM rag_fts f JOIN rag_chunks c ON c.rowid = f.rowid
             WHERE rag_fts MATCH ?1 AND (?2 IS NULL OR c.file_id IN (SELECT value FROM json_each(?2)))",
        )
        .map_err(|e| format!("FTS count prepare failed: {}", e))?;
    let mut telling = Vec::new();
    for word in words {
        let count: i64 = stmt
            .query_row(params![any_of(&[word.text]), allowed], |row| row.get(0))
            .map_err(|e| format!("FTS count failed: {}", e))?;
        if count > 0 && (word.is_name || count as f64 <= RARE_SHARE * all as f64) {
            telling.push(word.text);
        }
    }
    Ok(telling)
}

/// Perform a BM25-scored search for any of `words` against the `rag_fts` FTS5 table.
///
/// - `conn`: SQLite connection with the `rag_fts` and `rag_chunks` tables
/// - `words`: what to look for (quoted here for FTS5)
/// - `limit`: maximum number of results
/// - `files`: only chunks of these files may match (None = every chunk). The
///   filter is part of the query, so `limit` counts allowed chunks only.
///
/// Returns Vec of (chunk_id, score), best first.
pub fn search_words(
    conn: &Connection,
    words: &[&str],
    limit: usize,
    files: Option<&[String]>,
) -> Result<Vec<(String, f64)>, String> {
    if words.is_empty() {
        return Ok(Vec::new());
    }

    let sql = "
        SELECT c.chunk_id, bm25(rag_fts) AS score
        FROM rag_fts f
        JOIN rag_chunks c ON c.rowid = f.rowid
        WHERE rag_fts MATCH ?1
          AND (?3 IS NULL OR c.file_id IN (SELECT value FROM json_each(?3)))
        ORDER BY score, c.chunk_id
        LIMIT ?2
    ";

    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("FTS query prepare failed: {}", e))?;

    let rows = stmt
        .query_map(params![any_of(words), limit as i64, allowed(files)?], |row| {
            let chunk_id: String = row.get(0)?;
            let score: f64 = row.get(1)?;
            Ok((chunk_id, score))
        })
        .map_err(|e| format!("FTS query execution failed: {}", e))?;

    let mut results = Vec::new();
    for row in rows {
        let (chunk_id, score) = row.map_err(|e| format!("FTS row read error: {}", e))?;
        // BM25 returns negative scores (more negative = more relevant);
        // negate to get positive scores where higher = more relevant
        results.push((chunk_id, -score));
    }

    Ok(results)
}

/// The FTS5 query for any of the words, each quoted.
fn any_of(words: &[&str]) -> String {
    let quoted: Vec<String> = words.iter().map(|word| format!("\"{}\"", word.replace('"', "\"\""))).collect();
    quoted.join(" OR ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rag::query::words;

    #[test]
    fn every_word_is_quoted() {
        assert_eq!(any_of(&["hello", "world"]), "\"hello\" OR \"world\"");
        assert_eq!(any_of(&["say \"hello\""]), "\"say \"\"hello\"\"\"");
    }

    /// Twenty chunks of one file: "project" is in all of them, "PostgreSQL" in five, "salary" in one.
    fn index() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        for i in 0..20 {
            let text = format!("project {} {}", if i < 5 { "PostgreSQL" } else { "" }, if i == 7 { "salary" } else { "" });
            conn.execute(
                "INSERT INTO rag_chunks (chunk_id, file_id, chunk_index, text, token_count, source_type, created_at)
                 VALUES (?1, 'doc', ?1, ?2, 5, 'file', 'now')",
                params![i, text],
            )
            .unwrap();
        }
        conn
    }

    #[test]
    fn rare_words_and_names_are_told_from_the_rest_by_the_index() {
        let conn = index();
        let asked = words("What salary did the project with PostgreSQL and Kafka have?");
        assert_eq!(telling_words(&conn, &asked, None).unwrap(), ["salary", "PostgreSQL"]);
        let other = ["another".to_string()];
        assert!(telling_words(&conn, &asked, Some(&other)).unwrap().is_empty(), "only the allowed files count");
        // The same word without the look of a name is too common.
        assert!(telling_words(&conn, &words("which used postgresql"), None).unwrap().is_empty());
    }

    #[test]
    fn no_words_find_nothing() {
        assert!(search_words(&index(), &[], 5, None).unwrap().is_empty());
        assert_eq!(search_words(&index(), &["salary"], 5, None).unwrap().len(), 1);
    }
}
