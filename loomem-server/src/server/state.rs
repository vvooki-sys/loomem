//! Engine state construction: storage, indexes, background workers, the
//! scheduler and the shared [`AppState`].

use super::{policy, ServerOptions};
use crate::{deferred, entity_worker, evaluation_clock, handlers, local_embedding, maintenance};
use crate::{mcp, rate_limiter, resource_guards, AppState};
use anyhow::{Context, Result};
use loomem_core::embedding_queue::{self, EmbeddingQueue};
use loomem_core::entity_extraction_queue::EntityExtractionQueue;
use loomem_core::graph::GraphStore;
use loomem_core::intent_log::IntentLog;
use loomem_core::local_embeddings::LocalEmbedder;
use loomem_core::query_cache::QueryCache;
use loomem_core::query_expansion::QueryExpander;
use loomem_core::workers_registry::{build_registry, WorkerRegistry};
use loomem_core::{
    Config, CostTracker, EntityExtractor, HybridSearchEngine, PiiFilter, RocksDbStore, TantivyIndex,
};
use std::sync::Arc;
use std::time::Instant;
use tracing::info;

type SharedIntentLog = Arc<tokio::sync::Mutex<IntentLog>>;

/// Engine state plus the background work that must be stopped on shutdown.
pub(crate) struct BuiltState {
    /// Shared state handed to the router and the MCP dispatcher.
    pub(crate) state: Arc<AppState>,
    scheduler: Option<SchedulerHandle>,
}

/// Running scheduler: its shutdown channel, task and worker registry.
struct SchedulerHandle {
    shutdown_tx: tokio::sync::broadcast::Sender<()>,
    handle: tokio::task::JoinHandle<()>,
    workers: WorkerRegistry,
}

/// Storage opened and checked: RocksDB, Tantivy (rebuilt when needed), the
/// intent log after recovery, the search engine and the shared HTTP client.
struct Storage {
    store: Arc<RocksDbStore>,
    tantivy: Arc<tokio::sync::Mutex<TantivyIndex>>,
    intent_log: Option<SharedIntentLog>,
    hybrid_search: HybridSearchEngine,
    http_client: reqwest::Client,
}

/// Every engine component shared by the scheduler and the request state.
struct Components {
    storage: Storage,
    local_embedder: Option<Arc<LocalEmbedder>>,
    embedding_queue: Option<EmbeddingQueue>,
    pii_filter: Arc<PiiFilter>,
    query_expander: Arc<QueryExpander>,
    entity_extractor: Arc<EntityExtractor>,
    graph: Arc<GraphStore>,
    entity_extraction_queue: Option<EntityExtractionQueue>,
    event_tx: Option<loomem_core::event_log::EventSender>,
}

impl BuiltState {
    /// Stop the scheduler (waiting up to 10 s) and flush the intent log.
    pub(crate) async fn shutdown(self) {
        if let Some(scheduler) = self.scheduler {
            info!("Shutting down scheduler...");
            if let Err(e) = scheduler.shutdown_tx.send(()) {
                tracing::warn!("Failed to send shutdown signal: {}", e);
            }

            // Wait for scheduler to finish (max 10s)
            match tokio::time::timeout(std::time::Duration::from_secs(10), scheduler.handle).await {
                Ok(Ok(())) => info!("Scheduler shutdown complete"),
                Ok(Err(e)) => tracing::warn!("Scheduler task error: {}", e),
                Err(_) => tracing::warn!("Scheduler shutdown timeout"),
            }
        }
        // Flush intent log
        if let Some(ref ilog) = self.state.intent_log {
            let mut log = ilog.lock().await;
            if let Err(e) = log.flush() {
                tracing::warn!("Failed to flush intent log: {}", e);
            } else {
                info!("Intent log flushed");
            }
        }
    }
}

/// Build the engine state: open and check storage, start the background
/// workers and (when enabled) the scheduler, and assemble [`AppState`].
pub(crate) async fn build_state(opts: &ServerOptions) -> Result<BuiltState> {
    let config = &opts.config;
    let store = open_store(config).await?;
    let storage = open_storage(config, store)?;
    let (parts, cost_tracker) = open_components(config, storage)?;
    let scheduler = start_scheduler(config, &parts, cost_tracker);

    // Load ONNX reranker if configured
    #[cfg(feature = "onnx-rerank")]
    let onnx_reranker = if config.search.rerank_enabled {
        loomem_core::onnx_reranker::try_load(
            config.search.rerank_model_dir.as_deref(),
            config.search.rerank_onnx_max_tokens,
        )
        .map(Arc::new)
    } else {
        None
    };

    // Create application state
    let workers_registry = match &scheduler {
        Some(s) => s.workers.clone(),
        // Scheduler disabled: build a registry so handlers still work.
        None => worker_registry(config),
    };
    let state = AppState::assemble(AppStateParts {
        config: config.clone(),
        store: parts.storage.store,
        tantivy: parts.storage.tantivy,
        hybrid_search: parts.storage.hybrid_search,
        http_client: parts.storage.http_client,
        query_expander: parts.query_expander,
        entity_extractor: parts.entity_extractor,
        intent_log: parts.storage.intent_log,
        embedding_queue: parts.embedding_queue,
        entity_extraction_queue: parts.entity_extraction_queue,
        local_embedder: parts.local_embedder,
        graph: parts.graph,
        pii_filter: parts.pii_filter,
        #[cfg(feature = "onnx-rerank")]
        onnx_reranker,
        event_tx: parts.event_tx,
        workers: workers_registry,
        process_diagnostics: true,
    });
    Ok(BuiltState { state, scheduler })
}

/// Issue #65: fail closed when LLM-backed subsystems are enabled but no API
/// key resolves. A keyless engine silently builds a degraded corpus that is
/// indistinguishable from a healthy one from the outside; refusing to start
/// is safer. Deliberate keyless (laptop) use stays available behind an
/// explicit LOOMEM_ALLOW_KEYLESS=1.
fn check_llm_keys(config: &Config) -> Result<()> {
    let keyless_subsystems = config.llm_dependent_enabled_without_key();
    if !keyless_subsystems.is_empty() {
        if std::env::var("LOOMEM_ALLOW_KEYLESS").as_deref() == Ok("1") {
            tracing::warn!(
                "Running WITHOUT an LLM API key while [{}] are enabled (LOOMEM_ALLOW_KEYLESS=1): \
                 memory_ingest fails with a missing-key error (nothing stored), entity \
                 extraction is off, dream/consolidation fail on every use; memory_store \
                 and search keep working",
                keyless_subsystems.join(", ")
            );
        } else {
            anyhow::bail!(
                "[{}] enabled but no LLM API key found: export {} (or set the [llm] api_key \
                 config field), or start with LOOMEM_ALLOW_KEYLESS=1 to accept degraded keyless mode",
                keyless_subsystems.join(", "),
                config.llm.active_key_env_hint()
            );
        }
    }
    Ok(())
}

/// Startup checks (LLM key, resource guards) and RocksDB opened with its
/// encryption-at-rest provider attached. Also the entry point of the offline
/// `--reembed` maintenance mode, which needs nothing else.
pub(crate) async fn open_store(config: &Config) -> Result<RocksDbStore> {
    check_llm_keys(config)?;

    config.log_summary();

    // Run resource guards
    resource_guards::check_resources(config).await?;

    // Initialize storage
    let data_dir = &config.storage.data_dir;
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("Failed to create data directory: {:?}", data_dir))?;

    let rocksdb_path = data_dir.join("rocksdb");
    let store = RocksDbStore::open(&rocksdb_path, &config.storage.rocksdb)
        .context("Failed to open RocksDB")?;

    // Cycle /134 §B: build the encryption-at-rest provider and inject it into
    // the store. `MasterKeyEnvProvider` when LOOMEM_AT_REST_MASTER_KEY is set,
    // else `NoopProvider`.
    //
    // /159 boot order: attached IMMEDIATELY after RocksDB open, BEFORE any
    // chunk consumer (schema-bump Tantivy rebuild, rebuild flag, drift scan,
    // intent-log recovery). A scan that runs before this attach reads
    // encrypted rows through the default `NoopProvider` and misclassifies
    // every one of them as undecodable.
    //
    // Critical file rationale (cycle /144): adds a fail-fast leg only — when
    // LOOMEM_AT_REST_EXPECT_ENABLED=true and no master key is present, refuse
    // to start instead of silently falling back to plaintext (ADR-013 §8).
    // No change to the read/write/format paths; the enabled/disabled branches
    // are unchanged. Gate logic extracted to `select_encryption_provider`
    // (CC ≤ 10, unit-tested env-free) so `main` stays an orchestrator.
    let store = {
        let raw = loomem_core::MasterKeyEnvProvider::from_env(store.db_arc())?;
        let provider = policy::select_encryption_provider(raw, policy::at_rest_expect_enabled())?;
        store.with_encryption_provider(provider)
    };

    // /157 S3 (AC-5): one-line encryption state after storage open —
    // provider, fingerprint, dek_count; EncryptionStatus carries no secrets.
    info!("{}", store.encryption_provider().status().startup_line());
    Ok(store)
}

/// Tantivy schema version; a stored version below it rebuilds the index.
const CURRENT_SCHEMA_VERSION: u32 = 13; // v13: added event_date field to Tantivy

/// Log the schema mismatch and empty the index directory before it is
/// reopened with the new schema.
fn reset_tantivy_dir(stored_version: u32, tantivy_path: &std::path::Path) -> Result<()> {
    info!(
        "Schema version mismatch: stored={}, current={}",
        stored_version, CURRENT_SCHEMA_VERSION
    );
    info!("Rebuilding Tantivy index...");

    // Delete old index directory before opening with new schema
    if tantivy_path.exists() {
        std::fs::remove_dir_all(tantivy_path).context("Failed to remove old Tantivy directory")?;
    }
    std::fs::create_dir_all(tantivy_path).context("Failed to create Tantivy directory")?;
    Ok(())
}

/// Rebuild a freshly emptied index from RocksDB and record the new schema
/// version.
fn rebuild_tantivy(store: &RocksDbStore, tantivy: &mut TantivyIndex) -> Result<()> {
    // Rebuild from RocksDB
    tantivy
        .rebuild_from_rocksdb(store)
        .context("Failed to rebuild Tantivy index")?;

    // Update schema version
    store
        .set_schema_version(CURRENT_SCHEMA_VERSION)
        .context("Failed to update schema version")?;

    info!("Schema rebuild complete");
    Ok(())
}

/// Open Tantivy, rebuilding it from RocksDB on a schema bump or when the
/// rebuild flag is set, then run the drift check.
fn open_tantivy(config: &Config, store: &RocksDbStore) -> Result<TantivyIndex> {
    // Check schema version and rebuild if needed
    let stored_version = store
        .get_schema_version()
        .context("Failed to get schema version")?;

    let tantivy_path = config.storage.data_dir.join("tantivy");
    let needs_rebuild = stored_version < CURRENT_SCHEMA_VERSION;

    if needs_rebuild {
        reset_tantivy_dir(stored_version, &tantivy_path)?;
    }

    // Initialize Tantivy (fresh dir if rebuild needed)
    let mut tantivy = TantivyIndex::open(&tantivy_path, &config.storage.tantivy)
        .context("Failed to open Tantivy index")?;

    if needs_rebuild {
        rebuild_tantivy(store, &mut tantivy)?;
    } else {
        info!("Schema version OK: {}", stored_version);
    }

    // Cycle /49: explicit Tantivy rebuild flag — set by loomem-migrate after
    // chunk.stream restamp migrations. Independent of schema_version (which
    // only catches schema bumps) and drift detection (which only catches
    // count mismatches; stream-tag staleness preserves count).
    if loomem_core::storage::rebuild_tantivy_if_flag_set(store, &mut tantivy)
        .context("Failed to check/execute tantivy_rebuild_needed flag")?
    {
        // Flag was set and rebuild completed; flag cleared inside the helper.
    }

    maintenance::check_index_drift(&config.storage.tantivy, store, &mut tantivy)?;
    Ok(tantivy)
}

/// Open the intent log and replay it into storage; `None` when disabled.
fn open_intent_log(
    config: &Config,
    store: &RocksDbStore,
    tantivy: &mut TantivyIndex,
) -> Result<Option<SharedIntentLog>> {
    if !config.storage.intent_log.enabled {
        info!("Intent log disabled");
        return Ok(None);
    }
    let mut ilog = IntentLog::open(&config.storage.data_dir, &config.storage.intent_log)
        .context("Failed to open intent log")?;

    let report = loomem_core::intent_log::recover(&mut ilog, store, tantivy)
        .context("Intent log recovery failed")?;
    if report.replayed > 0 || report.skipped > 0 {
        info!(
            "Intent log recovery: {} replayed, {} skipped",
            report.replayed, report.skipped
        );
    }

    Ok(Some(Arc::new(tokio::sync::Mutex::new(ilog))))
}

/// Indexes, search engine, HTTP client and intent log on top of `store`, and
/// the embedding-dimension check.
fn open_storage(config: &Config, store: RocksDbStore) -> Result<Storage> {
    let mut tantivy = open_tantivy(config, &store)?;

    let hybrid_search = evaluation_clock::engine(config.clone())?;

    // Shared HTTP client for all OpenAI-bound calls (extraction, embeddings,
    // rerank, consolidation, …). Long-running instances degrade silently when
    // the keep-alive pool goes stale over hours (server-degradation brief,
    // hypothesis A): without an idle timeout, half-open/zombie connections live
    // forever and new requests hang or return bodies that parse to zero facts.
    // The pool is bounded and actively recycled via config-driven settings —
    // see LlmConfig::build_http_client.
    let http_client = config
        .llm
        .build_http_client()
        .context("Failed to create HTTP client")?;

    info!("Storage initialized successfully");

    // Initialize intent log and run recovery
    let intent_log = open_intent_log(config, &store, &mut tantivy)?;

    // Wrap store and tantivy in Arc for sharing with scheduler
    let store_arc = Arc::new(store);
    let tantivy_arc = Arc::new(tokio::sync::Mutex::new(tantivy));

    // Cycle /010 S4: refuse to start on an embedding-dimension mismatch
    // (e.g. switching provider/model without re-embedding) rather than
    // silently mixing vector sizes in hybrid search.
    store_arc
        .validate_and_record_embedding_dim(config.llm.embedding_dim)
        .context("embedding dimension check failed")?;

    Ok(Storage {
        store: store_arc,
        tantivy: tantivy_arc,
        intent_log,
        hybrid_search,
        http_client,
    })
}

/// Spawn the embedding queue worker when vector search is enabled and an
/// embedder (local model or API key) exists.
fn start_embedding_queue(
    config: &Config,
    storage: &Storage,
    local_embedder: &Option<Arc<LocalEmbedder>>,
) -> Option<EmbeddingQueue> {
    let has_embedder = local_embedder.is_some() || config.llm.get_api_key().is_some();
    if config.storage.vector_enabled && has_embedder {
        let queue = embedding_queue::spawn_worker(
            storage.store.clone(),
            storage.http_client.clone(),
            config.llm.clone(),
            embedding_queue::EmbeddingQueueConfig::default(),
            local_embedder.clone(),
        );
        info!(
            "Embedding queue started (embedding_provider={})",
            config.llm.embedding_provider
        );
        Some(queue)
    } else {
        info!(
            "Embedding queue disabled (vector_enabled={}, api_key={})",
            config.storage.vector_enabled,
            config.llm.get_api_key().is_some()
        );
        None
    }
}

/// Synonym expander from `search.synonyms_file`; empty when it cannot load.
fn load_query_expander(config: &Config) -> Arc<QueryExpander> {
    match QueryExpander::load(std::path::Path::new(&config.search.synonyms_file)) {
        Ok(expander) => {
            info!(
                "Query expander loaded successfully from {}",
                config.search.synonyms_file
            );
            Arc::new(expander)
        }
        Err(e) => {
            info!(
                "Could not load synonyms file ({}), using empty expander: {}",
                config.search.synonyms_file, e
            );
            Arc::new(QueryExpander::empty())
        }
    }
}

/// Entity extractor from `search.entities_file`; a load failure is fatal.
fn load_entity_extractor(config: &Config) -> Result<Arc<EntityExtractor>> {
    match EntityExtractor::load(std::path::Path::new(&config.search.entities_file)) {
        Ok(extractor) => {
            info!(
                "Entity extractor loaded successfully from {}",
                config.search.entities_file
            );
            Ok(Arc::new(extractor))
        }
        Err(e) => {
            anyhow::bail!(
                "Failed to load entities file ({}): {}",
                config.search.entities_file,
                e
            );
        }
    }
}

/// Event log writer; `None` when disabled or when it fails to start.
fn start_event_log(config: &Config) -> Option<loomem_core::event_log::EventSender> {
    // Initialize event log (before scheduler, so scheduler can emit events)
    // /150a Gap 5: surface the *effective* value at boot — the code default is
    // `false` (event_log.rs) but config.toml sets `true`, so the active value
    // depends on which config the instance loads.
    info!("event_log enabled={} (effective)", config.event_log.enabled);
    if config.event_log.enabled {
        match loomem_core::event_log::spawn_writer(&config.storage.data_dir, &config.event_log) {
            Ok(tx) => {
                info!("Event log started");
                Some(tx)
            }
            Err(e) => {
                tracing::warn!("Failed to start event log: {}", e);
                None
            }
        }
    } else {
        info!("Event log disabled");
        None
    }
}

/// Embedders, filters, extractors, graph and workers on top of `storage`.
/// The cost tracker is returned apart: only the scheduler consumes it.
fn open_components(config: &Config, storage: Storage) -> Result<(Components, CostTracker)> {
    // Load local embedding model if the embedding provider is "local".
    // Model dir comes from `embedding_model_path` (falls back to
    // `embedding_model`, treated as a path) when local.
    let local_embedder = local_embedding::load(&config.llm)?;

    // Spawn embedding queue worker (if vector search enabled)
    let embedding_queue = start_embedding_queue(config, &storage, &local_embedder);

    // Initialize PII filter (shared between scheduler and ingest)
    let pii_filter =
        Arc::new(PiiFilter::new(config.pii.clone()).context("Failed to initialize PII filter")?);

    // Initialize cost tracker
    let cost_tracker = CostTracker::new(
        storage.store.clone(),
        config.cost.clone(),
        storage.http_client.clone(),
    );

    // Initialize query expander
    let query_expander = load_query_expander(config);

    // Initialize entity extractor
    let entity_extractor = load_entity_extractor(config)?;

    // Initialize graph store (before scheduler, which needs it)
    let graph = Arc::new(GraphStore::new(storage.store.clone()));

    let entity_extraction_queue = entity_worker::start(
        config,
        storage.store.clone(),
        graph.clone(),
        storage.tantivy.clone(),
        storage.http_client.clone(),
        pii_filter.clone(),
    );

    let event_tx = start_event_log(config);

    let parts = Components {
        storage,
        local_embedder,
        embedding_queue,
        pii_filter,
        query_expander,
        entity_extractor,
        graph,
        entity_extraction_queue,
        event_tx,
    };
    Ok((parts, cost_tracker))
}

/// Worker registry shared by the scheduler and the handlers.
fn worker_registry(config: &Config) -> WorkerRegistry {
    build_registry(
        &config.worker,
        config.retention.hard_purge_interval_secs,
        3600,
        config.dream.schedule_interval_secs,
    )
}

/// Start the scheduler if enabled.
fn start_scheduler(
    config: &Config,
    parts: &Components,
    cost_tracker: CostTracker,
) -> Option<SchedulerHandle> {
    if !config.scheduler.enabled {
        info!("Scheduler is disabled in config");
        return None;
    }
    info!("Scheduler is enabled, starting background tasks");

    let (shutdown_tx, shutdown_rx) = tokio::sync::broadcast::channel(1);

    // Build the shared worker registry (used by both scheduler and handlers).
    let workers_registry = worker_registry(config);

    let scheduler = loomem_core::scheduler::Scheduler::new(
        parts.storage.store.clone(),
        parts.storage.tantivy.clone(),
        parts.storage.http_client.clone(),
        parts.pii_filter.clone(),
        cost_tracker,
        config.clone(),
        shutdown_rx,
        parts.storage.intent_log.clone(),
        parts.entity_extractor.clone(),
        parts.graph.clone(),
        parts.entity_extraction_queue.clone(),
        parts.local_embedder.clone(),
        parts.event_tx.clone(),
        workers_registry.clone(),
    )
    .with_embedding_queue(parts.embedding_queue.clone());

    let handle = tokio::spawn(async move {
        scheduler.run().await;
    });

    Some(SchedulerHandle {
        shutdown_tx,
        handle,
        workers: workers_registry,
    })
}

/// Build the auto-dream trigger from `[dream]` config. Auto-firing is gated on
/// `enabled`: when the dream worker is off, the threshold collapses to `0`
/// (fully disabled) regardless of the configured `auto_trigger_threshold`.
pub(crate) fn build_dream_auto(
    cfg: &loomem_core::dream::DreamConfig,
) -> Arc<loomem_core::dream_auto::DreamAutoTrigger> {
    let threshold = if cfg.enabled {
        cfg.auto_trigger_threshold
    } else {
        0
    };
    Arc::new(loomem_core::dream_auto::DreamAutoTrigger::new(
        threshold,
        cfg.auto_cooldown_secs,
    ))
}

/// The parts of [`AppState`] that differ between the server and the Hosted
/// adapter. [`AppState::assemble`] derives every other field.
pub(crate) struct AppStateParts {
    pub(crate) config: Config,
    pub(crate) store: Arc<RocksDbStore>,
    pub(crate) tantivy: Arc<tokio::sync::Mutex<TantivyIndex>>,
    pub(crate) hybrid_search: HybridSearchEngine,
    pub(crate) http_client: reqwest::Client,
    pub(crate) query_expander: Arc<QueryExpander>,
    pub(crate) entity_extractor: Arc<EntityExtractor>,
    pub(crate) intent_log: Option<SharedIntentLog>,
    pub(crate) embedding_queue: Option<EmbeddingQueue>,
    pub(crate) entity_extraction_queue: Option<EntityExtractionQueue>,
    pub(crate) local_embedder: Option<Arc<LocalEmbedder>>,
    pub(crate) graph: Arc<GraphStore>,
    pub(crate) pii_filter: Arc<PiiFilter>,
    #[cfg(feature = "onnx-rerank")]
    pub(crate) onnx_reranker: Option<Arc<loomem_core::onnx_reranker::OnnxReranker>>,
    pub(crate) event_tx: Option<loomem_core::event_log::EventSender>,
    pub(crate) workers: WorkerRegistry,
    /// Whether status may expose counters shared by the whole process.
    pub(crate) process_diagnostics: bool,
}

impl AppState {
    /// The shared request state over the started components: the rate
    /// limiter, query cache and auto-dream trigger come from `config`; the
    /// MCP sessions, deferred tasks, counters, ambient cache and clocks start
    /// empty.
    pub(crate) fn assemble(parts: AppStateParts) -> Arc<AppState> {
        let config = parts.config;
        // Audit 2026-07-01 item 3: one shared limiter — the /v1 middleware gets
        // it via RouteParams, the MCP dispatcher via AppState.
        let rate_limiter = Arc::new(rate_limiter::RateLimiter::new(config.rate_limit.clone()));

        Arc::new(AppState {
            rate_limiter,
            dream_auto: build_dream_auto(&config.dream),
            graph: parts.graph,
            store: parts.store,
            tantivy: parts.tantivy,
            hybrid_search: parts.hybrid_search,
            http_client: parts.http_client,
            start_time: Instant::now(),
            query_expander: parts.query_expander,
            entity_extractor: parts.entity_extractor,
            intent_log: parts.intent_log,
            embedding_queue: parts.embedding_queue,
            entity_extraction_queue: parts.entity_extraction_queue,
            local_embedder: parts.local_embedder,
            pii_filter: parts.pii_filter,
            query_cache: Arc::new(tokio::sync::Mutex::new(QueryCache::new(
                config.search.cache.clone(),
            ))),
            last_activity: Arc::new(tokio::sync::Mutex::new(Instant::now())),
            #[cfg(feature = "onnx-rerank")]
            onnx_reranker: parts.onnx_reranker,
            event_tx: parts.event_tx,
            mcp_sessions: mcp::session::new_session_store(),
            workers: parts.workers,
            deferred: Arc::new(deferred::DeferredTasks::default()),
            process_diagnostics: parts.process_diagnostics,
            retrieval_counters: Arc::new(handlers::search::RetrievalCounters::default()),
            ambient_cache: Arc::new(loomem_core::ambient::AmbientCache::new()),
            config,
        })
    }
}
