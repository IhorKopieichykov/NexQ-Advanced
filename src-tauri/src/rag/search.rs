use rusqlite::{params, Connection};
use serde::Serialize;
use std::collections::HashMap;

use super::config::RagConfig;
use super::fts_store;
use super::vector_store;

/// A search result with chunk text, score, and source metadata.
#[derive(Debug, Clone, Serialize)]
pub struct ScoredChunk {
    pub chunk_id: String,
    pub text: String,
    /// What it was ranked by: comparable only within one search.
    pub score: f64,
    /// How relevant it is, 0 to 1: the similarity to the question, or in keyword
    /// mode the share of the best match.
    pub normalized_score: f64,
    pub source_file: String,
    pub chunk_index: usize,
    pub source_type: String,
}

/// The part of the way from an average chunk to the best one within which a
/// chunk still counts as relevant. Models spread their similarities differently,
/// so it is not a plain distance.
const RELEVANT_SHARE: f64 = 0.4;
/// The least such distance: close scores say nothing about which chunk is better.
const RELEVANT_GAP: f64 = 0.05;
/// Most places the chunks found by the talk take in the results of a follow-up question.
const TALK_PLACES: usize = 2;

/// The chunks worth showing to the model, best first.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub chunks: Vec<ScoredChunk>,
    /// Chunks among the best `top_k` that were left out as not relevant.
    pub cut: usize,
}

/// One text to search for, with its embedding (none in keyword mode).
pub struct SearchText<'a> {
    pub text: &'a str,
    pub embedding: Option<&'a [f32]>,
}

/// A chunk's place in one search.
struct Ranked {
    chunk_id: String,
    /// What it was ranked by.
    score: f64,
    /// Similarity to the text (cosine); in keyword mode, the share of the best match.
    relevance: f64,
}

/// The chunks for the question (the first of `texts`), and for a follow-up also
/// those for the question with its talk. At most `config.top_k`, down to none.
///
/// `embeddings` are those of the allowed files; `files` limits the keyword search
/// to the same files (None = all) before the top candidates are taken.
pub fn search(
    conn: &Connection,
    texts: &[SearchText],
    config: &RagConfig,
    embeddings: &[(String, Vec<f32>)],
    files: Option<&[String]>,
) -> Result<Found, String> {
    let mut picked: Vec<Ranked> = Vec::new();
    let mut cut = 0;
    for (i, text) in texts.iter().enumerate() {
        let (mut found, left_out) = search_one(conn, text, config, embeddings, files)?;
        if i == 0 {
            (picked, cut) = (found, left_out);
            continue;
        }
        found.retain(|new| picked.iter().all(|old| old.chunk_id != new.chunk_id));
        found.truncate(TALK_PLACES.min(config.top_k / 2));
        picked.truncate(config.top_k - found.len());
        picked.append(&mut found);
    }

    let mut chunks = Vec::new();
    for ranked in picked {
        match get_chunk_detail(conn, &ranked.chunk_id) {
            Ok((text, source_file, chunk_index, source_type)) => chunks.push(ScoredChunk {
                chunk_id: ranked.chunk_id,
                text,
                score: ranked.score,
                normalized_score: ranked.relevance,
                source_file,
                chunk_index,
                source_type,
            }),
            Err(e) => log::warn!("Failed to get chunk detail for {}: {}", ranked.chunk_id, e),
        }
    }
    Ok(Found { chunks, cut })
}

/// The best `top_k` chunks for one text, without the irrelevant ones, and how many those were.
fn search_one(
    conn: &Connection,
    query: &SearchText,
    config: &RagConfig,
    embeddings: &[(String, Vec<f32>)],
    files: Option<&[String]>,
) -> Result<(Vec<Ranked>, usize), String> {
    let threshold = config.similarity_threshold as f64;
    // An index made with another model has nothing to compare with: the words are all there is.
    let comparable = |embedding: &&[f32]| embeddings.iter().any(|(_, stored)| stored.len() == embedding.len());
    let Some(embedding) = query.embedding.filter(comparable) else {
        let found = fts_store::search_keywords(conn, query.text, config.top_k, files)?;
        let best = found.first().map_or(0.0, |(_, score)| *score);
        let ranked = found
            .into_iter()
            .map(|(chunk_id, score)| Ranked { chunk_id, score, relevance: if best > 0.0 { score / best } else { 0.0 } })
            .collect();
        return Ok(keep_relevant(ranked, threshold));
    };

    let similar = vector_store::search_similar(embedding, embeddings, embeddings.len());
    let cutoff = threshold.max(relevance_cutoff(&similar));
    let ranked = if config.search_mode == "semantic" {
        similar
            .into_iter()
            .take(config.top_k)
            .map(|(chunk_id, score)| Ranked { chunk_id, score: score as f64, relevance: score as f64 })
            .collect()
    } else {
        let by_words = fts_store::search_keywords(conn, query.text, embeddings.len(), files)?;
        let weight = config.semantic_weight as f64;
        let merged = rrf_merge(&similar, &by_words, weight, 1.0 - weight);
        let similarity: HashMap<&str, f32> = similar.iter().map(|(id, score)| (id.as_str(), *score)).collect();
        merged
            .into_iter()
            .take(config.top_k)
            .map(|(chunk_id, score)| {
                // A chunk without an embedding (being indexed right now) is not known to be relevant.
                let relevance = similarity.get(chunk_id.as_str()).map_or(0.0, |score| *score as f64);
                Ranked { chunk_id, score, relevance }
            })
            .collect()
    };
    Ok(keep_relevant(ranked, cutoff))
}

fn keep_relevant(mut ranked: Vec<Ranked>, cutoff: f64) -> (Vec<Ranked>, usize) {
    let all = ranked.len();
    ranked.retain(|chunk| chunk.relevance > 0.0 && chunk.relevance >= cutoff);
    let cut = all - ranked.len();
    (ranked, cut)
}

/// The least similarity a chunk needs next to the best one. `similar`: every
/// chunk searched, most similar first.
fn relevance_cutoff(similar: &[(String, f32)]) -> f64 {
    let Some((_, best)) = similar.first() else { return 0.0 };
    let average = similar[similar.len() / 2].1;
    let best = *best as f64;
    best - (RELEVANT_SHARE * (best - average as f64)).max(RELEVANT_GAP)
}

/// Reciprocal Rank Fusion (RRF) merge of two ranked result lists.
///
/// Uses the standard RRF formula: score = weight / (k + rank)
/// where k = 60 is the standard RRF constant.
///
/// - `semantic`: Vec of (chunk_id, similarity_score) from vector search
/// - `keyword`: Vec of (chunk_id, bm25_score) from keyword search
/// - `sem_weight`: weight for semantic results
/// - `kw_weight`: weight for keyword results
///
/// Returns Vec of (chunk_id, rrf_score) sorted descending by score.
fn rrf_merge(
    semantic: &[(String, f32)],
    keyword: &[(String, f64)],
    sem_weight: f64,
    kw_weight: f64,
) -> Vec<(String, f64)> {
    const K: f64 = 60.0;
    let mut scores: HashMap<String, f64> = HashMap::new();

    // Add semantic scores by rank
    for (rank, (id, _score)) in semantic.iter().enumerate() {
        let rrf_score = sem_weight / (K + (rank + 1) as f64);
        *scores.entry(id.clone()).or_insert(0.0) += rrf_score;
    }

    // Add keyword scores by rank
    for (rank, (id, _score)) in keyword.iter().enumerate() {
        let rrf_score = kw_weight / (K + (rank + 1) as f64);
        *scores.entry(id.clone()).or_insert(0.0) += rrf_score;
    }

    // Sort by RRF score descending
    let mut merged: Vec<(String, f64)> = scores.into_iter().collect();
    merged.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    merged
}

/// Retrieve chunk text and source metadata from the database.
///
/// Joins `rag_chunks` with `context_resources` to get file name and type.
fn get_chunk_detail(
    conn: &Connection,
    chunk_id: &str,
) -> Result<(String, String, usize, String), String> {
    let sql = "
        SELECT c.text, COALESCE(r.name, c.file_id), c.chunk_index, c.source_type
        FROM rag_chunks c
        LEFT JOIN context_resources r ON r.id = c.file_id
        WHERE c.chunk_id = ?1
    ";

    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("Chunk detail query failed: {}", e))?;

    stmt.query_row(params![chunk_id], |row| {
        let text: String = row.get(0)?;
        let source_file: String = row.get(1)?;
        let chunk_index: usize = row.get::<_, i64>(2)? as usize;
        let source_type: String = row.get(3)?;
        Ok((text, source_file, chunk_index, source_type))
    })
    .map_err(|e| format!("Chunk {} not found: {}", chunk_id, e))
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
