//! Scope status and encryption-at-rest maintenance for the shared engine.
//!
//! `status` reports the scope's encryption state next to the retrieval
//! counters. Two maintenance commands run the ADR-013 migrations for one
//! scope: `encrypt_backfill` (§7, idempotent re-encryption of legacy
//! plaintext rows) and `rekey_name_index` (§4, plaintext index suffixes →
//! HMAC tokens). Neither is routed through the scheduler: its worker table
//! is fixed and returns no result.
//!
//! Both rewrite rows that ingest, extraction and the scheduler also write,
//! and `rekey_name_index` reads each entity without the store's lifecycle
//! lock. They therefore run only on a **quiesced** scope: `quiesce` has
//! refused further jobs, stopped the scheduler and drained the queues, so a
//! maintenance job is the scope's only writer. The work is synchronous
//! RocksDB IO and runs on the blocking pool; it has no cooperative checkpoint,
//! so its write phase is durable from the start and `revoke` waits for it
//! instead of aborting it (a revoked, half-rekeyed scope would otherwise keep
//! its database open past the acknowledgement). Afterwards the owner revokes
//! and reopens the scope at a new epoch, as after a restore.
//!
//! A scope whose rows the current key cannot decode never reaches these
//! commands: `open_scope` already fails in the strict lineage scan of
//! `check_index_drift`, so a wrong or missing master key is refused at open.
use super::*;
use loomem_core::backfill_trace::TraceLog;
use loomem_core::encrypt_backfill::{run_encrypt_backfill, EncryptBackfillParams};

const DEFAULT_BATCH_SIZE: usize = 500;
const MAX_BATCH_SIZE: usize = 5_000;
const MAX_INTER_BATCH_SLEEP_MS: u64 = 1_000;
/// Per-generation directory holding the backfill trace (`backfill-<date>.jsonl`).
const TRACE_DIR: &str = "backfill-trace";

pub(super) fn handles(cmd: &str) -> bool {
    matches!(cmd, "encrypt_backfill" | "rekey_name_index")
}

/// Scope status: runtime, retrieval counters, queue depths and the non-secret
/// encryption snapshot (`EncryptionStatus` carries no key material).
/// `undecodable_chunks` is the count of the most recent full chunk scan (every
/// `open_scope` performs one; `null` means no scan yet).
pub(super) fn status(engine: &SharedEngine, context: ScopeContext) -> Result<Value> {
    engine.ensure_epoch(&context)?;
    let entry = engine.scopes.get(&context.scope).context("scope absent")?;
    let active_jobs = engine
        .jobs
        .values()
        .filter(|job| job.context.scope == context.scope)
        .count();
    let store = &entry.runtime.state.store;
    Ok(engine.reply(
        context,
        json!({
            "root": entry.runtime.root,
            "quiesced": entry.runtime.is_quiesced(),
            "active_jobs": active_jobs,
            "vector_enabled": engine.config.storage.vector_enabled,
            "embedding_provider": engine.config.llm.embedding_provider,
            "embedding_dim": engine.config.llm.embedding_dim,
            "rerank_loaded": entry.runtime.rerank_loaded(),
            "retrieval": entry.runtime.state.retrieval_counters.snapshot(),
            "queues": entry.runtime.queue_depths(),
            "encryption": store.encryption_provider().status(),
            "undecodable_chunks": store
                .last_scan_decode_summary()
                .map(|summary| summary.undecodable),
        }),
    ))
}

/// Accepts one maintenance job for a quiesced scope; the result arrives via
/// `await`. Parameters are validated here, before any job exists.
pub(super) async fn handle(engine: &mut SharedEngine, request: Request) -> Result<Value> {
    let context = request.context()?;
    let operation = request.operation()?;
    let (state, root) = quiesced_scope(engine, &context)?;
    let task = match request.cmd.as_str() {
        "encrypt_backfill" => {
            let params = backfill_params(&operation, request.args.as_ref())?;
            tokio::spawn(blocking(move || backfill(&state, &root, &params)))
        }
        "rekey_name_index" => tokio::spawn(blocking(move || {
            let (rows_migrated, rows_already_current) = state.graph.rekey_name_index()?;
            Ok(json!({
                "rows_migrated": rows_migrated,
                "rows_already_current": rows_already_current,
            }))
        })),
        other => bail!("unknown maintenance command: {other}"),
    };
    let write_phase = Arc::new(WritePhase::durable());
    engine.insert_job(operation.clone(), context.clone(), task, write_phase);
    Ok(engine.reply(context, json!({"accepted": true, "op_id": operation})))
}

/// The scope must be quiesced (its only writer is then this job), bound to
/// the request context and free of other jobs, so at most one maintenance
/// job runs per scope and no `op_id` can be duplicated.
fn quiesced_scope(
    engine: &SharedEngine,
    context: &ScopeContext,
) -> Result<(Arc<crate::AppState>, PathBuf)> {
    engine.ensure_scope_context(context)?;
    let entry = engine
        .scopes
        .get(&context.scope)
        .context("scope not open")?;
    if !entry.runtime.is_quiesced() {
        bail!("maintenance requires a quiesced scope")
    }
    if engine
        .jobs
        .values()
        .any(|job| job.context.scope == context.scope)
    {
        bail!("scope still has accepted jobs; await or revoke them first")
    }
    Ok((entry.runtime.state.clone(), entry.runtime.root.clone()))
}

async fn blocking<F>(work: F) -> Result<Value>
where
    F: FnOnce() -> Result<Value> + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .context("join blocking maintenance job")?
}

/// The core backfill is an `async fn` whose only awaits are the optional
/// inter-batch sleeps, so it is driven on the blocking thread by a private
/// current-thread runtime instead of occupying an async worker for the scan.
fn backfill(state: &crate::AppState, root: &Path, params: &EncryptBackfillParams) -> Result<Value> {
    let trace_dir = root.join(TRACE_DIR);
    std::fs::create_dir_all(&trace_dir).context("create backfill trace directory")?;
    let trace = TraceLog::new(&trace_dir.to_string_lossy());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .context("backfill runtime")?;
    let progress = runtime.block_on(run_encrypt_backfill(
        &state.store,
        &state.graph,
        params,
        &trace,
    ))?;
    Ok(serde_json::to_value(progress)?)
}

/// `snapshot_token` follows the ADR-013 §7 shape
/// (`snap-{YYYYMMDD}-{instance}-{hex}`) with the job's `op_id` hex-encoded,
/// so a trace line can be matched to the Hosted operation that produced it.
/// `batch_size` and `inter_batch_sleep_ms` come from `args` within fixed caps.
fn backfill_params(operation: &str, args: Option<&Value>) -> Result<EncryptBackfillParams> {
    let batch_size = bounded(
        args,
        "batch_size",
        DEFAULT_BATCH_SIZE as u64,
        MAX_BATCH_SIZE as u64,
    )?;
    let inter_batch_sleep_ms = bounded(args, "inter_batch_sleep_ms", 0, MAX_INTER_BATCH_SLEEP_MS)?;
    let date = chrono::Utc::now().format("%Y%m%d");
    let hex: String = operation
        .bytes()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(EncryptBackfillParams {
        snapshot_token: format!("snap-{date}-hosted-{hex}"),
        batch_size: usize::try_from(batch_size).context("batch_size")?,
        inter_batch_sleep_ms,
    })
}

fn bounded(args: Option<&Value>, key: &str, default: u64, max: u64) -> Result<u64> {
    let Some(value) = args.and_then(|args| args.get(key)) else {
        return Ok(default);
    };
    let value = value
        .as_u64()
        .with_context(|| format!("{key} must be a non-negative integer"))?;
    if value > max || (key == "batch_size" && value == 0) {
        bail!("{key} out of range (max {max})");
    }
    Ok(value)
}
