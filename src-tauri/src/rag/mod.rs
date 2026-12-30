pub mod config;
pub mod chunker;
pub mod outline;
pub mod embedder;
pub mod vector_store;
pub mod fts_store;
pub mod query;
pub mod search;
pub mod prompt_builder;
pub mod file_processor;
mod xlsx;
pub mod transcript_indexer;

#[cfg(test)]
mod isolation_tests;

use std::time::Instant;

use crate::pipeline::trace;
use std::sync::{Arc, Mutex};
use config::RagConfig;
use embedder::OllamaEmbedder;
use search::{Found, SearchText};
use transcript_indexer::TranscriptIndexer;
use crate::db::rag as rag_db;
use crate::db::DatabaseManager;
use crate::user_error::UserError;
use crate::context::token_counter::count_tokens;
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};

/// Progress event payload emitted during file indexing.
#[derive(Debug, Clone, serde::Serialize)]
struct IndexProgress {
    file_id: String,
    file_name: String,
    chunks_total: usize,
    chunks_embedded: usize,
    status: String,
}

/// Central orchestrator for the RAG pipeline.
///
/// Owns the configuration, embedding client, and optional transcript indexer.
/// Provides methods for indexing files, searching, and managing the index.
pub struct RagManager {
    config: RagConfig,
    embedder: OllamaEmbedder,
    transcript_indexer: Option<TranscriptIndexer>,
}

impl RagManager {
    /// Create a new RagManager from a configuration.
    ///
    /// Sets up the Ollama embedder and optionally creates a TranscriptIndexer
    /// if `config.include_transcript` is true.
    pub fn new(config: RagConfig) -> Self {
        let embedder = OllamaEmbedder::new(&config.ollama_url);
        let transcript_indexer = if config.include_transcript {
            Some(TranscriptIndexer::new(config.chunk_size))
        } else {
            None
        };
        Self {
            config,
            embedder,
            transcript_indexer,
        }
    }

    /// Get a reference to the current configuration.
    pub fn config(&self) -> &RagConfig {
        &self.config
    }

    /// Get the Ollama base URL.
    pub fn embedder_url(&self) -> String {
        self.embedder.base_url().to_string()
    }

    /// Update the configuration. Recreates the embedder and toggles
    /// the transcript indexer as needed.
    pub fn update_config(&mut self, config: RagConfig) {
        self.embedder = OllamaEmbedder::new(&config.ollama_url);
        if config.include_transcript && self.transcript_indexer.is_none() {
            self.transcript_indexer = Some(TranscriptIndexer::new(config.chunk_size));
        } else if !config.include_transcript {
            self.transcript_indexer = None;
        }
        self.config = config;
    }

    /// The file id of the running transcript's chunks, but only for the meeting
    /// that owns them: another meeting, a past one or a request outside any
    /// meeting never gets it.
    pub fn transcript_file_id_for(&self, meeting_id: &str) -> Option<String> {
        self.transcript_indexer
            .as_ref()
            .filter(|t| t.owner() == Some(meeting_id))
            .map(|t| t.file_id().to_string())
    }

    /// Get a mutable reference to the transcript indexer, if enabled.
    pub fn transcript_indexer_mut(&mut self) -> Option<&mut TranscriptIndexer> {
        self.transcript_indexer.as_mut()
    }

    /// Index a file: split the text into sections and blocks, store them, embed in batches,
    /// store embeddings, and update the resource index status.
    ///
    /// This is a static async method — extract config from RagManager under lock,
    /// then call this without holding any MutexGuard across awaits.
    ///
    /// Emits "rag_index_progress" events via the Tauri app handle.
    ///
    /// Returns the total number of chunks created.
    pub async fn index_file_async(
        db: &Arc<Mutex<DatabaseManager>>,
        file_id: &str,
        text: &str,
        file_name: &str,
        app_handle: &AppHandle,
        config: &RagConfig,
        embedder_url: &str,
    ) -> Result<usize, UserError> {
        let embedder = OllamaEmbedder::new(embedder_url);

        // Phase 1: Split the text into sections and blocks (no DB needed)
        let (sections, chunk_records) = index_records(file_id, text, config);

        if chunk_records.is_empty() {
            return Ok(0);
        }

        let total_chunks = chunk_records.len();

        let _ = app_handle.emit(
            "rag_index_progress",
            &IndexProgress {
                file_id: file_id.to_string(),
                file_name: file_name.to_string(),
                chunks_total: total_chunks,
                chunks_embedded: 0,
                status: "chunking".to_string(),
            },
        );

        // Phase 2: Put them into the DB in place of the file's old ones (brief lock, no await)
        {
            let db_guard = db.lock().map_err(|_| UserError::busy())?;
            rag_db::replace_file_index(db_guard.connection(), file_id, &sections, &chunk_records)
                .map_err(UserError::db_write)?;
        } // lock released before async work

        // Phase 3: Embed in batches (async, no DB lock held)
        let mut chunks_embedded: usize = 0;
        let mut batch_embeddings: Vec<(String, Vec<u8>)> = Vec::new();

        for batch_start in (0..chunk_records.len()).step_by(config.batch_size) {
            let batch_end = (batch_start + config.batch_size).min(chunk_records.len());
            let batch = &chunk_records[batch_start..batch_end];

            let texts: Vec<String> = batch.iter().map(|c| c.text.clone()).collect();
            let embeddings = embedder
                .embed_documents(texts, &config.embedding_model)
                .await?;

            for (record, embedding) in batch.iter().zip(embeddings.iter()) {
                let embedding_bytes = vector_store::f32_vec_to_bytes(embedding);
                batch_embeddings.push((record.chunk_id.clone(), embedding_bytes));
            }

            chunks_embedded += batch.len();

            let _ = app_handle.emit(
                "rag_index_progress",
                &IndexProgress {
                    file_id: file_id.to_string(),
                    file_name: file_name.to_string(),
                    chunks_total: total_chunks,
                    chunks_embedded,
                    status: "embedding".to_string(),
                },
            );
        }

        // Phase 4: Store all embeddings + update status (brief lock, no await)
        {
            let db_guard = db.lock().map_err(|_| UserError::busy())?;
            let conn = db_guard.connection();
            for (chunk_id, embedding_bytes) in &batch_embeddings {
                rag_db::store_embedding(conn, chunk_id, embedding_bytes)
                    .map_err(UserError::db_write)?;
            }
            rag_db::update_index_status(conn, file_id, "indexed")
                .map_err(UserError::db_write)?;
        }

        let _ = app_handle.emit(
            "rag_index_progress",
            &IndexProgress {
                file_id: file_id.to_string(),
                file_name: file_name.to_string(),
                chunks_total: total_chunks,
                chunks_embedded: total_chunks,
                status: "complete".to_string(),
            },
        );

        log::info!(
            "Indexed file '{}' ({} chunks, {} embeddings)",
            file_name,
            total_chunks,
            chunks_embedded
        );

        Ok(total_chunks)
    }

    /// Remove all chunks and embeddings for a file from the index.
    pub fn remove_file_index(conn: &Connection, file_id: &str) -> Result<(), UserError> {
        rag_db::delete_chunks_by_file(conn, file_id)
            .map_err(UserError::db_write)?;
        rag_db::update_index_status(conn, file_id, "none")
            .map_err(UserError::db_write)?;
        Ok(())
    }

    /// Clear the entire RAG index (all chunks, embeddings, and FTS data).
    pub fn clear_index(conn: &Connection) -> Result<(), UserError> {
        rag_db::clear_all_chunks(conn)
            .map_err(UserError::db_write)?;
        Ok(())
    }

    /// What the documents say about `question`, asked after `talk` (the end of the
    /// transcript, used where it brings the question closer to the documents: see [`search::search`]).
    ///
    /// `None`: nothing of these files is indexed, so nothing was searched (and no
    /// embedding was made). An empty result means the documents have nothing on it.
    ///
    /// `files` limits the search to the chunks of those files (None = all):
    /// the limit is applied before ranking, so the top results are all allowed.
    pub async fn retrieve(
        db: &Arc<Mutex<DatabaseManager>>,
        question: Option<&str>,
        talk: &str,
        config: &RagConfig,
        files: Option<&[String]>,
    ) -> Result<Option<Found>, UserError> {
        if !matches!(config.search_mode.as_str(), "hybrid" | "semantic" | "keyword") {
            return Err(UserError::new("rag.searchModeUnknown").with("mode", config.search_mode.as_str()));
        }
        let texts = query::search_texts(question, talk);
        let began = Instant::now();
        let elapsed = |from: Instant| from.elapsed().as_millis() as u64;
        trace::stage("rag: index check");
        let indexed = {
            let guard = db.lock().map_err(|_| UserError::busy())?;
            rag_db::has_chunks(guard.connection(), files).map_err(UserError::db_read)?
        };
        let checked = elapsed(began);
        if !indexed {
            log::info!("RAG: nothing is indexed for these files, no search");
            return Ok(None);
        }
        if texts.is_empty() {
            log::info!("RAG: neither a question nor talk to search for");
            return Ok(Some(Found::default()));
        }

        for (index, text) in texts.iter().enumerate() {
            log::debug!("RAG search text {}: {text}", index + 1);
        }
        let at = Instant::now();
        trace::stage("rag: embedding");
        let vectors = if config.search_mode == "keyword" {
            Vec::new()
        } else {
            OllamaEmbedder::new(&config.ollama_url).embed_queries(&texts, &config.embedding_model).await.inspect_err(|error| {
                log::warn!("RAG: the embedding failed after {} ms: {error}", elapsed(at));
            })?
        };
        let embedding = elapsed(at);
        let searched: Vec<SearchText> = texts
            .iter()
            .enumerate()
            .map(|(i, text)| SearchText {
                text,
                embedding: vectors.get(i).map(Vec::as_slice),
                is_question: question == Some(text.as_str()),
            })
            .collect();

        let at = Instant::now();
        trace::stage("rag: waiting for the database");
        let guard = db.lock().map_err(|_| UserError::busy())?;
        let waited = elapsed(at);
        let conn = guard.connection();
        let at = Instant::now();
        trace::stage("rag: loading vectors");
        let stored = if vectors.is_empty() { Vec::new() } else { load_embeddings(conn, files)? };
        let loading = elapsed(at);
        let at = Instant::now();
        trace::stage("rag: search");
        let found = search::search(conn, &searched, config, &stored, files).map_err(UserError::db_read)?;
        log::info!(
            "RAG took {} ms: index check {checked}, embedding {embedding}, waiting for the database {waited}, loading {} vectors {loading}, search {} | {} mode, top {}: {} chunks found, {} left out as not relevant",
            elapsed(began), stored.len(), elapsed(at), config.search_mode, config.top_k, found.chunks.len(), found.cut
        );
        trace::sample("rag: whole search", elapsed(began));
        trace::sample("rag: embedding", embedding);
        Ok(Some(found))
    }

    /// Get the current RAG index status (chunk counts, file counts, etc.).
    pub fn get_status(conn: &Connection) -> Result<rag_db::RagIndexStatus, UserError> {
        rag_db::get_index_status(conn)
            .map_err(UserError::db_read)
    }
}

/// The sections and blocks of a document as they go into the database. Their ids come from the file, the
/// place and the text, so the same document always has the same index.
fn index_records(
    file_id: &str,
    text: &str,
    config: &RagConfig,
) -> (Vec<rag_db::SectionRecord>, Vec<rag_db::ChunkRecord>) {
    let outline = outline::outline(text, config.chunk_size, config.chunk_overlap);
    let ids: Vec<String> = outline
        .sections
        .iter()
        .enumerate()
        .map(|(i, section)| stable_id(&[file_id, "section", &i.to_string(), &section.title]))
        .collect();
    let sections = outline
        .sections
        .iter()
        .enumerate()
        .map(|(i, section)| rag_db::SectionRecord {
            section_id: ids[i].clone(),
            parent_id: section.parent.map(|parent| ids[parent].clone()),
            position: i as i64,
            kind: section.kind.as_str(),
            title: section.title.clone(),
        })
        .collect();
    let chunks = outline
        .blocks
        .into_iter()
        .enumerate()
        .map(|(i, block)| rag_db::ChunkRecord {
            chunk_id: stable_id(&[file_id, "block", &i.to_string(), &block.text]),
            file_id: file_id.to_string(),
            chunk_index: i as i64,
            token_count: count_tokens(&block.text) as i64,
            text: block.text,
            source_type: "file".to_string(),
            section_id: Some(ids[block.section].clone()),
            kind: block.kind.as_str(),
        })
        .collect();
    (sections, chunks)
}

/// An id made of `parts`: the same parts always give the same one.
fn stable_id(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.finalize().iter().take(16).map(|byte| format!("{byte:02x}")).collect()
}

/// How often the embedding model is asked for during a meeting: well within the
/// time Ollama keeps it after a request.
const KEEP_LOADED_EVERY: std::time::Duration = std::time::Duration::from_secs(300);

/// Keeps the embedding model loaded for as long as `running` says so, so that no
/// answer waits for it to load. Does nothing while there is nothing to search.
pub async fn keep_model_loaded(
    rag: Arc<Mutex<RagManager>>,
    db: Arc<Mutex<DatabaseManager>>,
    running: impl Fn() -> bool,
) {
    while running() {
        let config = rag.lock().ok().map(|rag| rag.config().clone());
        let indexed = db.lock().is_ok_and(|db| rag_db::has_chunks(db.connection(), None).unwrap_or(false));
        if let Some(config) = config.filter(|config| indexed && config.search_mode != "keyword") {
            if let Err(e) = OllamaEmbedder::new(&config.ollama_url).keep_loaded(&config.embedding_model).await {
                log::warn!("The embedding model could not be loaded ahead: {e}");
            }
        }
        tokio::time::sleep(KEEP_LOADED_EVERY).await;
    }
}

/// Load the embeddings of the allowed files (all when `files` is None) into
/// memory for vector search.
///
/// Returns Vec of (chunk_id, embedding_vector) pairs.
pub fn load_embeddings(conn: &Connection, files: Option<&[String]>) -> Result<Vec<(String, Vec<f32>)>, UserError> {
    let rows = match files {
        Some(files) => rag_db::get_embeddings_for_files(conn, files),
        None => rag_db::get_all_embeddings(conn),
    }
    .map_err(UserError::db_read)?;

    let embeddings: Vec<(String, Vec<f32>)> = rows
        .into_iter()
        .map(|(chunk_id, bytes)| {
            let vec = vector_store::bytes_to_f32_vec(&bytes);
            (chunk_id, vec)
        })
        .collect();

    Ok(embeddings)
}
