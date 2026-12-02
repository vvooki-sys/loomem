use crate::config::{EntityExtractionConfig, LlmConfig};
use crate::cost_tracker::CostTracker;
use crate::graph::{GraphContributionTarget, GraphStore};
use crate::{llm_ner, pii_filter::PiiFilter, storage::RocksDbStore, tantivy_index::TantivyIndex};
use anyhow::Result;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};
mod publication;
#[cfg(test)]
mod tests;

struct ExtractRequest {
    chunk_id: String,
    content: String,
    stream: String,
    dict_entities: Vec<(String, String)>,
    target: GraphContributionTarget,
}

#[derive(Clone)]
pub struct EntityExtractionQueue {
    tx: mpsc::Sender<ExtractRequest>,
    graph: Arc<GraphStore>,
    shutdown: tokio::sync::broadcast::Sender<()>,
    worker: Arc<tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
    /// Accepted requests that no flush has settled yet (queued or in a batch).
    pending: Arc<AtomicUsize>,
}
impl EntityExtractionQueue {
    /// Accepted requests the worker has not settled yet. Zero after `shutdown`.
    pub fn pending(&self) -> usize {
        self.pending.load(Ordering::Acquire)
    }

    /// Flush accepted work and join the worker before Hosted seals a generation.
    pub async fn shutdown(&self) -> Result<()> {
        let _ = self.shutdown.send(());
        let handle = self.worker.lock().await.take();
        if let Some(handle) = handle {
            handle
                .await
                .map_err(|e| anyhow::anyhow!("Entity worker join: {e}"))?;
        }
        Ok(())
    }

    pub fn enqueue(
        &self,
        chunk_id: String,
        content: String,
        stream: String,
        dict_entities: Vec<(String, String)>,
    ) -> Result<()> {
        let target = self
            .graph
            .capture_contribution_target(&chunk_id, &stream, &content)?;
        // Count before publishing so a fast worker cannot settle the request
        // ahead of the increment and wrap the gauge.
        self.pending.fetch_add(1, Ordering::AcqRel);
        self.tx
            .try_send(ExtractRequest {
                chunk_id,
                content,
                stream,
                dict_entities,
                target,
            })
            .map_err(|e| {
                self.pending.fetch_sub(1, Ordering::AcqRel);
                anyhow::anyhow!("Entity extraction queue full or closed: {}", e)
            })?;
        Ok(())
    }
}

/// Configured privacy policy follows asynchronous extraction through publication.
pub struct EntityExtractionWorkerContext {
    pub llm_config: LlmConfig,
    pub cost_tracker: Arc<CostTracker>,
    pub config: EntityExtractionConfig,
    pub pii_filter: Arc<PiiFilter>,
}
struct Worker {
    store: Arc<RocksDbStore>,
    graph: Arc<GraphStore>,
    tantivy: Arc<tokio::sync::Mutex<TantivyIndex>>,
    http_client: reqwest::Client,
    context: EntityExtractionWorkerContext,
    pending: Arc<AtomicUsize>,
}
pub fn spawn_worker(
    store: Arc<RocksDbStore>,
    graph: Arc<GraphStore>,
    tantivy: Arc<tokio::sync::Mutex<TantivyIndex>>,
    http_client: reqwest::Client,
    context: EntityExtractionWorkerContext,
) -> EntityExtractionQueue {
    let (tx, rx) = mpsc::channel(context.config.queue_capacity);
    let (shutdown, shutdown_rx) = tokio::sync::broadcast::channel(1);
    let pending = Arc::new(AtomicUsize::new(0));
    let worker = tokio::spawn(worker_loop(
        rx,
        Worker {
            store,
            graph: graph.clone(),
            tantivy,
            http_client,
            context,
            pending: Arc::clone(&pending),
        },
        shutdown_rx,
    ));
    EntityExtractionQueue {
        tx,
        graph,
        shutdown,
        worker: Arc::new(tokio::sync::Mutex::new(Some(worker))),
        pending,
    }
}
async fn worker_loop(
    mut rx: mpsc::Receiver<ExtractRequest>,
    worker: Worker,
    mut shutdown: tokio::sync::broadcast::Receiver<()>,
) {
    let config = &worker.context.config;
    info!(
        "Entity extraction queue started (batch_size={}, flush={}s, confidence={})",
        config.batch_size, config.flush_interval_secs, config.confidence_threshold
    );

    let mut batch: Vec<ExtractRequest> = Vec::with_capacity(config.batch_size);
    let mut batch_tokens: usize = 0;
    let flush_interval = tokio::time::Duration::from_secs(config.flush_interval_secs);

    loop {
        let deadline = tokio::time::Instant::now() + flush_interval;

        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero()
                || batch.len() >= config.batch_size
                || batch_tokens >= config.max_tokens_per_batch
            {
                break;
            }

            tokio::select! {
                item = rx.recv() => {
                    match item {
                        Some(req) => {
                            batch_tokens += llm_ner::estimate_tokens(&req.content);
                            batch.push(req);
                        }
                        None => {
                            if !batch.is_empty() {
                                flush_batch(&mut batch, &mut batch_tokens, &worker).await;
                            }
                            info!("Entity extraction queue shutting down");
                            return;
                        }
                    }
                }
                _ = shutdown.recv() => {
                    drain_queue(&mut rx, &mut batch, &mut batch_tokens, &worker).await;
                    info!("Entity extraction queue shutting down");
                    return;
                }
                _ = tokio::time::sleep(remaining) => {
                    break;
                }
            }
        }

        if !batch.is_empty() {
            flush_batch(&mut batch, &mut batch_tokens, &worker).await;
        }
    }
}

async fn drain_queue(
    rx: &mut mpsc::Receiver<ExtractRequest>,
    batch: &mut Vec<ExtractRequest>,
    tokens: &mut usize,
    worker: &Worker,
) {
    rx.close();
    while let Some(request) = rx.recv().await {
        *tokens += llm_ner::estimate_tokens(&request.content);
        batch.push(request);
        if batch.len() >= worker.context.config.batch_size
            || *tokens >= worker.context.config.max_tokens_per_batch
        {
            flush_batch(batch, tokens, worker).await;
        }
    }
    if !batch.is_empty() {
        flush_batch(batch, tokens, worker).await;
    }
}

async fn flush_batch(batch: &mut Vec<ExtractRequest>, tokens: &mut usize, worker: &Worker) {
    if let Err(error) = extract_batch(batch, worker).await {
        warn!(error = %format!("{error:#}"), "Entity extraction batch failed");
    }
    worker.pending.fetch_sub(batch.len(), Ordering::AcqRel);
    batch.clear();
    *tokens = 0;
}

async fn extract_batch(batch: &[ExtractRequest], worker: &Worker) -> Result<()> {
    worker.context.cost_tracker.check_budget()?;
    let Ok(provider) = worker.context.llm_config.active_provider() else {
        return Ok(());
    };
    let chunks: Vec<_> = batch
        .iter()
        .filter(|request| request_is_live(worker, request))
        .map(|request| {
            llm_ner::prepare_entry(
                &request.chunk_id,
                &request.content,
                &request.dict_entities,
                &worker.context.pii_filter,
            )
        })
        .collect();
    if chunks.is_empty() {
        return Ok(());
    }
    let config = &worker.context.config;
    let (extractions, input, output) =
        match llm_ner::extract_entities_llm(&worker.http_client, &provider, &config.model, &chunks)
            .await
        {
            Ok(result) => result,
            Err(error) => {
                crate::llm_failures::global().record(crate::llm_failures::LlmFailureKind::Ner);
                return Err(error);
            }
        };
    if let Err(error) = worker
        .context
        .cost_tracker
        .record(input, output, &config.model)
    {
        warn!(%error, "Failed to record entity extraction cost");
    }
    let (filtered, rejected) =
        llm_ner::filter_by_confidence(&extractions, config.confidence_threshold);
    debug!(
        count = filtered.len(),
        rejected = rejected.len(),
        "Entity extraction completed"
    );
    for extraction in &filtered {
        let Some(request) = batch
            .iter()
            .find(|request| request.chunk_id == extraction.chunk_id)
        else {
            continue;
        };
        if let Err(error) = publication::publish(worker, request, extraction).await {
            warn!(%error, "Entity extraction publication rejected");
        }
    }
    worker.tantivy.lock().await.commit()?;
    Ok(())
}

fn request_is_live(worker: &Worker, request: &ExtractRequest) -> bool {
    worker
        .store
        .get_chunk(&request.chunk_id)
        .ok()
        .flatten()
        .is_some_and(|chunk| {
            chunk.deleted_at.is_none()
                && chunk.stream == request.stream
                && chunk.content == request.content
        })
}
