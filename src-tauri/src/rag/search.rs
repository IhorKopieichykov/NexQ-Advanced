use rusqlite::{params, Connection};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

use super::config::RagConfig;
use crate::db::rag as rag_db;
use super::fts_store;
use super::query;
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
const RELEVANT_SHARE: f64 = 0.5;
/// The least such distance: close scores say nothing about which chunk is better.
const RELEVANT_GAP: f64 = 0.05;
/// Most places the chunks found with the talk take in the results.
const TALK_PLACES: usize = 2;
/// Most places taken by further sections that have a name from the question.
const NAME_PLACES: usize = 2;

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
    /// The question alone, without the talk.
    pub is_question: bool,
}

/// A chunk's place in one search.
#[derive(Clone)]
struct Ranked {
    chunk_id: String,
    /// What it was ranked by.
    score: f64,
    /// Similarity to the text (cosine); in keyword mode, the share of the best match.
    relevance: f64,
}

/// What one text found.
struct Search {
    /// Every chunk it was compared with, best first.
    all: Vec<Ranked>,
    /// The relevant ones among the best `top_k`.
    picked: Vec<Ranked>,
    /// How many of the best `top_k` were not relevant.
    cut: usize,
    /// The best similarity; none when only the words were compared.
    best: Option<f64>,
}

/// The chunks for the question (the first of `texts`). The question with its talk (the next one)
/// adds to them when it is closer to the documents than the question alone, as a follow-up is.
/// At most `config.top_k`, down to none.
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
    let Some((first, others)) = texts.split_first() else {
        return Ok(Found::default());
    };
    let Search { all, mut picked, cut, best } = search_one(conn, first, config, embeddings, files)?;
    let mut why: HashMap<String, &'static str> = HashMap::new();
    for text in others {
        let found = search_one(conn, text, config, embeddings, files)?;
        let helps = match (best, found.best) {
            (Some(alone), Some(with_talk)) => with_talk >= alone,
            // Words alone don't tell which text is closer.
            _ => picked.is_empty(),
        };
        log::debug!(
            "RAG: the question with the talk is {} (best similarity {:?}, the question alone {best:?})",
            if helps { "used too" } else { "not used, it is no closer to the documents" }, found.best
        );
        if helps {
            let new = found.picked.into_iter().filter(|new| picked.iter().all(|old| old.chunk_id != new.chunk_id));
            let new: Vec<Ranked> = new.take(TALK_PLACES).collect();
            why.extend(new.iter().map(|chunk| (chunk.chunk_id.clone(), "found with the talk")));
            put_in(&mut picked, new, config.top_k);
        }
    }
    if first.is_question && best.is_some() && config.search_mode == "hybrid" {
        let before: HashSet<String> = picked.iter().map(|chunk| chunk.chunk_id.clone()).collect();
        add_sections_with_names(conn, first.text, config, &all, &mut picked, files)?;
        for chunk in picked.iter().filter(|chunk| !before.contains(&chunk.chunk_id)) {
            why.insert(chunk.chunk_id.clone(), "another section with a name from the question");
        }
        for gone in before.iter().filter(|id| picked.iter().all(|chunk| chunk.chunk_id != **id)) {
            log::debug!("RAG: chunk {gone} gave its place to a section with a name from the question");
        }
    }

    let mut chunks = Vec::new();
    for ranked in picked {
        match get_chunk_detail(conn, &ranked.chunk_id) {
            Ok((text, source_file, chunk_index, source_type)) => {
                log::debug!(
                    "RAG PICKED {}. {source_file} #{chunk_index}, relevance {:.3}, score {:.4}, because: {}\n{text}",
                    chunks.len() + 1, ranked.relevance, ranked.score,
                    why.get(&ranked.chunk_id).copied().unwrap_or("among the best and over the cutoff")
                );
                chunks.push(ScoredChunk {
                chunk_id: ranked.chunk_id,
                text,
                score: ranked.score,
                normalized_score: ranked.relevance,
                source_file,
                chunk_index,
                source_type,
                });
            }
            Err(e) => log::warn!("Failed to get chunk detail for {}: {}", ranked.chunk_id, e),
        }
    }
    Ok(Found { chunks, cut })
}

/// Adds `new` in place of the last chunks where there is no room, at most half of `top_k`.
fn put_in(picked: &mut Vec<Ranked>, mut new: Vec<Ranked>, top_k: usize) {
    new.truncate(top_k / 2);
    picked.truncate(top_k - new.len());
    picked.append(&mut new);
}

/// For a question about something named ("In which projects did you use PostgreSQL?"): adds the best
/// chunk with that name from sections that have none among `picked`. One section often has several
/// chunks close to the question, and they leave no room for the others. Without room the new chunks take
/// the places of those that say nothing more about the name, from the end; the first one always stays.
fn add_sections_with_names(
    conn: &Connection,
    question: &str,
    config: &RagConfig,
    all: &[Ranked],
    picked: &mut Vec<Ranked>,
    files: Option<&[String]>,
) -> Result<(), String> {
    let names: Vec<&str> = query::words(question).into_iter().filter(|word| word.is_name).map(|word| word.text).collect();
    let with_name: HashSet<String> =
        fts_store::search_words(conn, &names, all.len(), files)?.into_iter().map(|(chunk_id, _)| chunk_id).collect();
    if with_name.is_empty() {
        return Ok(());
    }
    let headings: HashMap<String, String> = rag_db::get_headings(conn, files)?.into_iter().collect();
    let heading_of = |chunk: &Ranked| headings.get(&chunk.chunk_id);

    let threshold = config.similarity_threshold as f64;
    let mut seen: HashSet<&String> = picked.iter().filter_map(heading_of).collect();
    let mut candidates: Vec<&Ranked> =
        all.iter().filter(|chunk| with_name.contains(&chunk.chunk_id) && chunk.relevance >= threshold).collect();
    candidates.sort_by(|a, b| b.relevance.total_cmp(&a.relevance));
    let mut new: Vec<Ranked> = candidates
        .into_iter()
        .filter(|chunk| heading_of(chunk).is_some_and(|heading| seen.insert(heading)))
        .take(NAME_PLACES)
        .cloned()
        .collect();

    // The places of chunks without the name, or from a section that has a better one with it.
    let mut told: HashSet<Option<&String>> = HashSet::new();
    let mut spare: Vec<usize> = Vec::new();
    for (i, chunk) in picked.iter().enumerate() {
        let adds = with_name.contains(&chunk.chunk_id) && told.insert(heading_of(chunk));
        if i > 0 && !adds {
            spare.push(i);
        }
    }
    let free = config.top_k.saturating_sub(picked.len());
    new.truncate(free + spare.len());
    for _ in free..new.len() {
        if let Some(i) = spare.pop() {
            picked.remove(i);
        }
    }
    picked.append(&mut new);
    Ok(())
}

/// The chunks for one text.
fn search_one(
    conn: &Connection,
    query: &SearchText,
    config: &RagConfig,
    embeddings: &[(String, Vec<f32>)],
    files: Option<&[String]>,
) -> Result<Search, String> {
    let threshold = config.similarity_threshold as f64;
    let words = query::words(query.text);
    let telling = fts_store::telling_words(conn, &words, files)?;
    // An index made with another model has nothing to compare with: the words are all there is.
    let comparable = |embedding: &&[f32]| embeddings.iter().any(|(_, stored)| stored.len() == embedding.len());
    let Some(embedding) = query.embedding.filter(comparable) else {
        let searched = if telling.is_empty() { words.iter().map(|word| word.text).collect() } else { telling };
        let found = fts_store::search_words(conn, &searched, config.top_k, files)?;
        let best = found.first().map_or(0.0, |(_, score)| *score);
        let all: Vec<Ranked> = found
            .into_iter()
            .map(|(chunk_id, score)| Ranked { chunk_id, score, relevance: if best > 0.0 { score / best } else { 0.0 } })
            .collect();
        log_ranking(conn, query, &all, config.top_k, threshold);
        let (picked, cut) = keep_relevant(all.clone(), threshold);
        return Ok(Search { all, picked, cut, best: None });
    };

    let similar = vector_store::search_similar(embedding, embeddings, embeddings.len());
    let cutoff = threshold.max(relevance_cutoff(&similar));
    let best = similar.first().map(|(_, score)| *score as f64);
    let all: Vec<Ranked> = if config.search_mode == "semantic" {
        similar
            .into_iter()
            .map(|(chunk_id, score)| Ranked { chunk_id, score: score as f64, relevance: score as f64 })
            .collect()
    } else {
        let by_words = fts_store::search_words(conn, &telling, embeddings.len(), files)?;
        let weight = config.semantic_weight as f64;
        let merged = rrf_merge(&similar, &by_words, weight, 1.0 - weight);
        let similarity: HashMap<&str, f32> = similar.iter().map(|(id, score)| (id.as_str(), *score)).collect();
        merged
            .into_iter()
            .map(|(chunk_id, score)| {
                // A chunk without an embedding (being indexed right now) is not known to be relevant.
                let relevance = similarity.get(chunk_id.as_str()).map_or(0.0, |score| *score as f64);
                Ranked { chunk_id, score, relevance }
            })
            .collect()
    };
    log_ranking(conn, query, &all, config.top_k, cutoff);
    let (picked, cut) = keep_relevant(all.iter().take(config.top_k).cloned().collect(), cutoff);
    Ok(Search { all, picked, cut, best })
}

/// How the best chunks did, with the places right after them, for the log.
fn log_ranking(conn: &Connection, query: &SearchText, all: &[Ranked], top_k: usize, cutoff: f64) {
    if !log::log_enabled!(log::Level::Debug) || !crate::logging::verbose() {
        return;
    }
    let what = if query.is_question { "the question alone" } else { "the question with the talk, or the talk" };
    log::debug!("RAG ranking for {what}: {} chunks compared, relevance cutoff {cutoff:.3}", all.len());
    for (place, chunk) in all.iter().take(top_k * 2).enumerate() {
        let decision = match chunk.relevance {
            _ if place >= top_k => "out: not among the best",
            relevance if relevance > 0.0 && relevance >= cutoff => "in",
            _ => "out: below the cutoff",
        };
        let (text, file, index, _) = get_chunk_detail(conn, &chunk.chunk_id).unwrap_or_default();
        let start: String = text.chars().take(120).collect::<String>().replace('\n', " ");
        log::debug!("    {}. {decision} | {file} #{index}, relevance {:.3}, score {:.4} | {start}", place + 1, chunk.relevance, chunk.score);
    }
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

    // Sort by RRF score descending; equal scores always come in the same order
    let mut merged: Vec<(String, f64)> = scores.into_iter().collect();
    merged.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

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
