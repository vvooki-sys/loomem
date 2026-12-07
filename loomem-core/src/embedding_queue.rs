use anyhow::Result;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::config::LlmConfig;
use crate::llm;
use crate::local_embeddings::LocalEmbedder;
use crate::storage::{EmbeddingTarget, RocksDbStore};

/// A request to embed a chunk's content and store it.
#[derive(Debug)]
struct EmbedRequest {
    target: EmbeddingTarget,
    chunk_id: String,
    content: String,
}

/// Handle for submitting embedding requests to the background queue.
#[derive(Clone)]
pub struct EmbeddingQueue {
    tx: mpsc::Sender<EmbedRequest>,
    store: Arc<RocksDbStore>,
    shutdown: tokio::sync::broadcast::Sender<()>,
    worker: Arc<tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
    /// Accepted requests that no flush has settled yet (queued or in a batch).
    pending: Arc<AtomicUsize>,
}

impl EmbeddingQueue {
    /// Stop accepting worker progress, flush the current batch and join the task.
    /// Existing single-user servers do not call this during ordinary operation.
    pub async fn shutdown(&self) -> Result<()> {
        let _ = self.shutdown.send(());
        let handle = self.worker.lock().await.take();
        if let Some(handle) = handle {
            handle
                .await
                .map_err(|e| anyhow::anyhow!("Embedding worker join: {e}"))?;
        }
        Ok(())
    }

    /// Accepted requests the worker has not settled yet: queued plus the batch
    /// being embedded. Zero after `shutdown` returns.
    pub fn pending(&self) -> usize {
        self.pending.load(Ordering::Acquire)
    }
}

impl EmbeddingQueue {
    /// Submit a chunk for background embedding. Non-blocking, returns immediately.
    /// Returns Err only if the queue is full or closed.
    pub fn enqueue(&self, chunk_id: String, content: String) -> Result<()> {
        let Some(target) = self.store.embedding_target(&chunk_id, &content)? else {
            return Ok(());
        };
        // Count before publishing: the worker may settle the request before
        // `try_send` returns, and the gauge must never wrap below zero.
        self.pending.fetch_add(1, Ordering::AcqRel);
        self.tx
            .try_send(EmbedRequest {
                target,
                chunk_id,
                content,
            })
            .map_err(|e| {
                self.pending.fetch_sub(1, Ordering::AcqRel);
                anyhow::anyhow!("Embedding queue full or closed: {}", e)
            })?;
        Ok(())
    }
}

/// Configuration for the embedding queue worker.
pub struct EmbeddingQueueConfig {
    pub batch_size: usize,
    pub flush_interval_secs: u64,
    pub queue_capacity: usize,
}

impl Default for EmbeddingQueueConfig {
    fn default() -> Self {
        Self {
            batch_size: 50,
            flush_interval_secs: 5,
            queue_capacity: 1000,
        }
    }
}

impl EmbeddingQueueConfig {
    /// Batch size the worker loop uses: at least 1. With `0` the collect
    /// loop broke before awaiting the channel and spun on empty flushes.
    pub fn effective_batch_size(&self) -> usize {
        self.batch_size.max(1)
    }

    /// Flush interval the worker loop waits for: at least one second. With
    /// `0` every deadline was already past, so the loop never awaited the
    /// channel or the shutdown signal.
    pub fn effective_flush_interval(&self) -> tokio::time::Duration {
        tokio::time::Duration::from_secs(self.flush_interval_secs.max(1))
    }
}

struct Worker {
    store: Arc<RocksDbStore>,
    http_client: reqwest::Client,
    llm_config: LlmConfig,
    config: EmbeddingQueueConfig,
    local_embedder: Option<Arc<LocalEmbedder>>,
    pending: Arc<AtomicUsize>,
}

/// Spawn the embedding queue background worker. Returns a handle for submitting requests.
pub fn spawn_worker(
    store: Arc<RocksDbStore>,
    http_client: reqwest::Client,
    llm_config: LlmConfig,
    config: EmbeddingQueueConfig,
    local_embedder: Option<Arc<LocalEmbedder>>,
) -> EmbeddingQueue {
    let (tx, rx) = mpsc::channel(config.queue_capacity);
    let (shutdown, shutdown_rx) = tokio::sync::broadcast::channel(1);
    let pending = Arc::new(AtomicUsize::new(0));

    let worker = tokio::spawn(worker_loop(
        rx,
        Worker {
            store: Arc::clone(&store),
            http_client,
            llm_config,
            config,
            local_embedder,
            pending: Arc::clone(&pending),
        },
        shutdown_rx,
    ));

    EmbeddingQueue {
        tx,
        store,
        shutdown,
        worker: Arc::new(tokio::sync::Mutex::new(Some(worker))),
        pending,
    }
}

async fn worker_loop(
    mut rx: mpsc::Receiver<EmbedRequest>,
    worker: Worker,
    mut shutdown: tokio::sync::broadcast::Receiver<()>,
) {
    let batch_size = worker.config.effective_batch_size();
    let flush_interval = worker.config.effective_flush_interval();
    info!(
        "Embedding queue worker started (batch_size={}, flush_interval={}s)",
        batch_size,
        flush_interval.as_secs()
    );

    let mut batch: Vec<EmbedRequest> = Vec::with_capacity(batch_size);

    loop {
        // Collect items until batch is full or timeout
        let deadline = tokio::time::Instant::now() + flush_interval;

        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() || batch.len() >= batch_size {
                break;
            }

            tokio::select! {
                item = rx.recv() => {
                    match item {
                        Some(req) => batch.push(req),
                        None => {
                            // Channel closed — flush remaining and exit
                            if !batch.is_empty() {
                                flush_pending(&mut batch, &worker).await;
                            }
                            info!("Embedding queue worker shutting down");
                            return;
                        }
                    }
                }
                _ = shutdown.recv() => {
                    rx.close();
                    while let Some(req) = rx.recv().await {
                        batch.push(req);
                        if batch.len() >= batch_size {
                            flush_pending(&mut batch, &worker).await;
                        }
                    }
                    if !batch.is_empty() {
                        flush_pending(&mut batch, &worker).await;
                    }
                    info!("Embedding queue worker shutting down");
                    return;
                }
                _ = tokio::time::sleep(remaining) => {
                    break;
                }
            }
        }

        if !batch.is_empty() {
            flush_pending(&mut batch, &worker).await;
        }
    }
}

/// Flush one batch and settle its requests in the pending gauge.
async fn flush_pending(batch: &mut Vec<EmbedRequest>, worker: &Worker) {
    let count = batch.len();
    flush_batch(
        batch,
        &worker.store,
        &worker.http_client,
        &worker.llm_config,
        &worker.local_embedder,
    )
    .await;
    worker.pending.fetch_sub(count, Ordering::AcqRel);
}

async fn flush_batch(
    batch: &mut Vec<EmbedRequest>,
    store: &RocksDbStore,
    http_client: &reqwest::Client,
    llm_config: &LlmConfig,
    local_embedder: &Option<Arc<LocalEmbedder>>,
) {
    let count = batch.len();
    debug!("Flushing embedding batch of {} items", count);

    let texts: Vec<String> = batch.iter().map(|r| r.content.clone()).collect();
    let results = embed_all(texts, http_client, llm_config, local_embedder).await;

    let mut stored = 0;
    let mut failed = 0;

    // Pairing is by index: `results` always holds exactly one entry per
    // request, so a failing chunk costs only itself (cycle /015). A chunk that
    // still fails is logged by id and left for the embed-missing backfill.
    for (req, result) in batch.drain(..).zip(results) {
        match result.and_then(|embedding| store.store_embedding_if_current(&req.target, embedding))
        {
            Ok(true) => stored += 1,
            Ok(false) => debug!("Discarded obsolete embedding for {}", req.chunk_id),
            Err(e) => {
                warn!("Failed to embed/store chunk {}: {:#}", req.chunk_id, e);
                failed += 1;
            }
        }
    }

    if failed > 0 {
        warn!(
            "Embedding batch: {}/{} stored, {} failed",
            stored, count, failed
        );
    } else {
        debug!("Embedding batch: {} stored", stored);
    }
}

/// Embed every text, returning exactly `texts.len()` results in input order.
///
/// The local path is per-element (one bad chunk no longer discards the batch);
/// the OpenAI path has no per-element granularity, so a failed call is expanded
/// into one error per request rather than silently dropping them.
async fn embed_all(
    texts: Vec<String>,
    http_client: &reqwest::Client,
    llm_config: &LlmConfig,
    local_embedder: &Option<Arc<LocalEmbedder>>,
) -> Vec<Result<Vec<f32>>> {
    let count = texts.len();

    if let Some(embedder) = local_embedder {
        // ONNX inference is synchronous and CPU-bound; run it on the blocking
        // pool so it doesn't park the async worker thread under load.
        let embedder = Arc::clone(embedder);
        match tokio::task::spawn_blocking(move || embedder.embed_batch_lenient(&texts)).await {
            Ok(results) => pad_to(results, count, "local embedder returned no result"),
            Err(e) => all_failed(count, &format!("embedding batch task failed to join: {e}")),
        }
    } else {
        match llm::embed_batch(http_client, llm_config, &texts).await {
            Ok(vectors) => pad_to(
                vectors.into_iter().map(Ok).collect(),
                count,
                "embedding API returned fewer vectors than requests",
            ),
            Err(e) => all_failed(count, &format!("batch embedding API failed: {e:#}")),
        }
    }
}

/// Grow `results` to `count` entries so index pairing stays sound even if an
/// embedder returns a short vector.
fn pad_to(mut results: Vec<Result<Vec<f32>>>, count: usize, reason: &str) -> Vec<Result<Vec<f32>>> {
    while results.len() < count {
        results.push(Err(anyhow::anyhow!("{reason}")));
    }
    results
}

fn all_failed(count: usize, reason: &str) -> Vec<Result<Vec<f32>>> {
    pad_to(Vec::new(), count, reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The HTTP client and LLM settings a worker fixture hands to the worker,
    /// checked on the very value handed on. Fixtures reach the worker only
    /// through [`spawn_fixture_worker`] and [`flush_fixture_batch`], which
    /// pass this value on unchanged, so no fixture can give the worker a
    /// config the guard did not see.
    fn checked_fixture_provider() -> (reqwest::Client, LlmConfig) {
        let llm = crate::test_no_model_key::llm_config();
        let found = crate::test_no_model_key::violations(&llm);
        assert_eq!(
            found,
            Vec::<String>::new(),
            "worker fixture sees a model key"
        );
        (reqwest::Client::new(), llm)
    }

    /// `spawn_worker` with the checked fixture provider and no local model.
    fn spawn_fixture_worker(
        store: Arc<RocksDbStore>,
        config: EmbeddingQueueConfig,
    ) -> EmbeddingQueue {
        let (client, llm) = checked_fixture_provider();
        spawn_worker(store, client, llm, config, None)
    }

    /// `flush_batch` with the checked fixture provider and a local model.
    #[cfg(feature = "local-embeddings")]
    async fn flush_fixture_batch(
        batch: &mut Vec<EmbedRequest>,
        store: &RocksDbStore,
        embedder: LocalEmbedder,
    ) {
        let (client, llm) = checked_fixture_provider();
        flush_batch(batch, store, &client, &llm, &Some(Arc::new(embedder))).await;
    }

    /// The worker's OpenAI embedding path reads the legacy key
    /// (`get_api_key`); with the fixture provider it resolves none.
    #[test]
    fn worker_fixtures_cannot_see_a_model_key() {
        let (_, llm) = checked_fixture_provider();
        assert!(llm.get_api_key().is_none());
        assert!(!llm.completions_key_present());
    }

    /// A zero batch size or flush interval is clamped to 1 before the worker
    /// loop uses it; sane values pass through unchanged.
    #[test]
    fn zero_batch_size_and_flush_interval_are_clamped_to_one() {
        let zero = EmbeddingQueueConfig {
            batch_size: 0,
            flush_interval_secs: 0,
            queue_capacity: 1,
        };
        assert_eq!(zero.effective_batch_size(), 1);
        assert_eq!(
            zero.effective_flush_interval(),
            tokio::time::Duration::from_secs(1)
        );
        let sane = EmbeddingQueueConfig::default();
        assert_eq!(sane.effective_batch_size(), 50);
        assert_eq!(
            sane.effective_flush_interval(),
            tokio::time::Duration::from_secs(5)
        );
    }

    #[test]
    fn pad_to_fills_missing_slots() {
        let padded = pad_to(vec![Ok(vec![0.5_f32])], 3, "short");
        assert_eq!(padded.len(), 3, "one entry per request");
        assert!(padded[0].is_ok());
        assert!(padded[1].is_err() && padded[2].is_err());
    }

    #[test]
    fn pad_to_keeps_longer_input_untouched() {
        let padded = pad_to(vec![Ok(vec![0.5_f32]), Ok(vec![0.25_f32])], 1, "short");
        assert_eq!(padded.len(), 2);
    }

    #[test]
    fn all_failed_yields_one_error_per_request() {
        let results = all_failed(4, "provider down");
        assert_eq!(results.len(), 4);
        assert!(results.iter().all(Result::is_err));
    }

    fn queued_store(dir: &std::path::Path, ids: &[&str]) -> Arc<RocksDbStore> {
        use crate::config::RocksDbConfig;
        let store = RocksDbStore::open(
            dir,
            &RocksDbConfig {
                max_open_files: 100,
                compression: "none".to_string(),
                write_buffer_size: 4 * 1024 * 1024,
                max_write_buffer_number: 2,
            },
        )
        .expect("open store");
        for id in ids {
            let chunk: crate::storage::Chunk = serde_json::from_value(serde_json::json!({
                "id": id, "content": format!("pending fact {id}"), "stream": "test",
                "level": 0, "score": 1.0, "timestamp": 1, "consolidated": false,
                "dormant": false, "in_progress": false
            }))
            .expect("chunk fixture");
            store.store_chunk(&chunk).expect("store chunk");
        }
        Arc::new(store)
    }

    /// Hosted quiesces a scope by calling `shutdown` while requests may still
    /// be queued. Every accepted request must be handed to a flush (not
    /// dropped) and the pending gauge must settle to zero before `shutdown`
    /// returns. No provider is configured, so each flush fails offline; the
    /// gauge proves the hand-off, the warning log proves no silent drop.
    #[tokio::test]
    async fn shutdown_drains_every_pending_request() {
        let temp = tempfile::tempdir().expect("tempdir");
        let ids = ["pending-1", "pending-2", "pending-3"];
        let store = queued_store(temp.path(), &ids);
        let queue = spawn_fixture_worker(
            store,
            EmbeddingQueueConfig {
                batch_size: 50,
                flush_interval_secs: 3600,
                queue_capacity: 8,
            },
        );
        for id in ids {
            queue
                .enqueue(id.to_string(), format!("pending fact {id}"))
                .expect("enqueue");
        }
        assert_eq!(
            queue.pending(),
            ids.len(),
            "requests stay pending until flushed"
        );
        queue.shutdown().await.expect("shutdown");
        assert_eq!(
            queue.pending(),
            0,
            "shutdown must settle every accepted request"
        );
        let late = queue.enqueue("pending-1".into(), "pending fact pending-1".into());
        assert!(late.is_err(), "closed queue must reject late requests");
        assert_eq!(queue.pending(), 0);
    }

    /// Cycle /015 end-to-end regression for the "buried entity" incident: a
    /// flush containing one oversized chunk used to store **zero** embeddings
    /// for the whole batch. Requires the real ONNX model.
    #[cfg(feature = "local-embeddings")]
    #[tokio::test]
    #[ignore = "requires LOOMEM_TEST_EMBED_MODEL"]
    async fn flush_stores_every_chunk_despite_oversized_member() {
        use crate::config::RocksDbConfig;

        let Ok(model_dir) = std::env::var("LOOMEM_TEST_EMBED_MODEL") else {
            eprintln!("skip: set LOOMEM_TEST_EMBED_MODEL=<dir> to run this test");
            return;
        };
        let embedder = LocalEmbedder::load(std::path::Path::new(&model_dir), 384)
            .expect("load local embedding model");

        let temp = tempfile::tempdir().expect("tempdir");
        let store = RocksDbStore::open(
            temp.path(),
            &RocksDbConfig {
                max_open_files: 100,
                compression: "lz4".to_string(),
                write_buffer_size: 4 * 1024 * 1024,
                max_write_buffer_number: 2,
            },
        )
        .expect("open store");

        let oversized = "Szczegółowy raport z zebrania zarządu w sprawie budżetu. ".repeat(90);
        let mut batch: Vec<EmbedRequest> = ["short-1", "short-2", "long-3", "short-4", "short-5"]
            .iter()
            .map(|id| {
                let content = if *id == "long-3" {
                    oversized.clone()
                } else {
                    format!("Krótki fakt o projekcie numer {id}.")
                };
                let chunk: crate::storage::Chunk = serde_json::from_value(serde_json::json!({
                    "id": id, "content": content, "stream": "test", "level": 0,
                    "score": 1.0, "timestamp": 1, "consolidated": false,
                    "dormant": false, "in_progress": false
                }))
                .unwrap();
                store.store_chunk(&chunk).unwrap();
                EmbedRequest {
                    target: store.embedding_target(id, &content).unwrap().unwrap(),
                    chunk_id: (*id).to_string(),
                    content,
                }
            })
            .collect();

        flush_fixture_batch(&mut batch, &store, embedder).await;

        assert!(batch.is_empty(), "flush must drain the batch");
        for id in ["short-1", "short-2", "long-3", "short-4", "short-5"] {
            let embedding = store.get_embedding(id).expect("read embedding");
            assert_eq!(
                embedding.map(|v| v.len()),
                Some(384),
                "chunk {id} must have an embedding"
            );
        }
    }
}
