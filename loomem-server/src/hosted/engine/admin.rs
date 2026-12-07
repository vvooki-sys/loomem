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
//! `encrypt_backfill` rewrites every legacy row, so it keeps the HTTP API's
//! operator control: the request names a fresh snapshot through
//! `args.snapshot_token` (same shape and 7-day window as the admin endpoint),
//! or the generation must hold at least one RocksDB checkpoint, whose name
//! then forms the token. A failed run leaves a `failed` progress record, as
//! the HTTP handler does, instead of a `running` one forever.
//!
//! The process waits for a running job at shutdown as it does at `revoke`;
//! the owner should not stop the engine during a maintenance window.
//!
//! A scope whose rows the current key cannot decode never reaches these
//! commands: `open_scope` already fails in the strict lineage scan of
//! `check_index_drift`, so a wrong or missing master key is refused at open.
use super::*;
use anyhow::ensure;
use loomem_core::backfill_trace::TraceLog;
use loomem_core::encrypt_backfill::{
    run_encrypt_backfill, BackfillProgress, EncryptBackfillParams,
};
use loomem_core::storage::keys::ENCRYPT_BACKFILL_PROGRESS_KEY;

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
    let args = request.args.as_ref();
    let task = match request.cmd.as_str() {
        "encrypt_backfill" => {
            let params = backfill_params(&operation, &root, args)?;
            tokio::spawn(blocking(move || backfill(&state, &root, &params)))
        }
        "rekey_name_index" if args.is_some_and(|args| args != &json!({})) => {
            bail!("rekey_name_index takes no arguments")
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

/// One maintenance scan at a time per process, on a lane of its own: the
/// scope open/restore lanes stay free while a migration runs for hours.
async fn blocking<F>(work: F) -> Result<Value>
where
    F: FnOnce() -> Result<Value> + Send + 'static,
{
    super::super::state::maintenance_io(work).await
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
    let run = runtime.block_on(run_encrypt_backfill(
        &state.store,
        &state.graph,
        params,
        &trace,
    ));
    match run {
        Ok(progress) => Ok(serde_json::to_value(progress)?),
        Err(error) => {
            record_failure(&state.store, params, &trace, &error);
            Err(error)
        }
    }
}

/// Mirrors the HTTP handler: a failed run leaves a `failed` record under the
/// progress key and a trace line, never a `running` record forever.
fn record_failure(
    store: &loomem_core::storage::RocksDbStore,
    params: &EncryptBackfillParams,
    trace: &TraceLog,
    error: &anyhow::Error,
) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    let failed = BackfillProgress {
        status: "failed".to_string(),
        snapshot_token: params.snapshot_token.clone(),
        started_at: now,
        updated_at: now,
        per_class: Default::default(),
        error: Some(format!("{error:#}")),
    };
    if let Ok(bytes) = serde_json::to_vec(&failed) {
        let _ = store.put(ENCRYPT_BACKFILL_PROGRESS_KEY, &bytes);
    }
    trace.emit(
        "encrypt_backfill_error",
        json!({ "error": format!("{error:#}") }),
    );
}

/// `batch_size` and `inter_batch_sleep_ms` come from `args` within fixed
/// caps. `snapshot_token` is the operator's statement that a fresh snapshot
/// exists: given explicitly it must satisfy the admin endpoint's validation;
/// absent, the generation must hold a checkpoint and the token is derived
/// from the newest one plus the job's `op_id`, so a trace line names both.
fn backfill_params(
    operation: &str,
    root: &Path,
    args: Option<&Value>,
) -> Result<EncryptBackfillParams> {
    let batch_size = bounded(
        args,
        "batch_size",
        DEFAULT_BATCH_SIZE as u64,
        1,
        MAX_BATCH_SIZE as u64,
    )?;
    let inter_batch_sleep_ms =
        bounded(args, "inter_batch_sleep_ms", 0, 0, MAX_INTER_BATCH_SLEEP_MS)?;
    let snapshot_token = match args.and_then(|args| args.get("snapshot_token")) {
        Some(token) => {
            let token = token.as_str().context("snapshot_token must be a string")?;
            crate::handlers::backfill_encrypt::validate_snapshot_token_today(token)
                .map_err(|reason| anyhow::anyhow!(reason))?;
            token.to_owned()
        }
        None => {
            let checkpoint = newest_checkpoint(root)?;
            let date = loomem_core::timefmt::today_compact();
            format!("snap-{date}-hosted-{}{}", hex(&checkpoint), hex(operation))
        }
    };
    Ok(EncryptBackfillParams {
        snapshot_token,
        batch_size: usize::try_from(batch_size).context("batch_size")?,
        inter_batch_sleep_ms,
    })
}

fn hex(text: &str) -> String {
    text.bytes().map(|byte| format!("{byte:02x}")).collect()
}

/// Newest entry of the generation's `backups/` directory (the scheduler's
/// backup worker and the owner's `engine_backup` both write there, zero
/// padded, so the lexicographic maximum is the newest), no older than the
/// admin endpoint's seven-day window: by the date in a scheduler-style name
/// `checkpoint-YYYY-MM-DD-…`, otherwise by the directory's modification time.
fn newest_checkpoint(root: &Path) -> Result<String> {
    let mut entries: Vec<(String, PathBuf)> = std::fs::read_dir(root.join("backups"))
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().into_owned(),
                entry.path(),
            )
        })
        .collect();
    entries.sort();
    let (name, path) = entries.pop().context(
        "encrypt_backfill requires a checkpoint of this generation or an explicit snapshot_token",
    )?;
    ensure!(
        checkpoint_is_fresh(&name, &path, crate::handlers::backfill_encrypt::utc_today()),
        "newest checkpoint {name} is older than 7 days; take a new one or pass snapshot_token"
    );
    Ok(name)
}

/// `today` is the current UTC date (`None` for a clock outside the calendar,
/// which makes a dated checkpoint count as not fresh).
fn checkpoint_is_fresh(name: &str, path: &Path, today: Option<loomem_core::timefmt::Ymd>) -> bool {
    const WINDOW: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);
    let dated = name
        .strip_prefix("checkpoint-")
        .and_then(|rest| rest.get(..10))
        .and_then(loomem_core::timefmt::parse_ymd_dashed);
    match dated {
        Some(date) => today
            .and_then(|today| loomem_core::timefmt::date_days_between(today, date))
            .is_some_and(|age_days| age_days <= 7),
        None => std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| std::time::SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age <= WINDOW),
    }
}

fn bounded(args: Option<&Value>, key: &str, default: u64, min: u64, max: u64) -> Result<u64> {
    let Some(value) = args.and_then(|args| args.get(key)) else {
        return Ok(default);
    };
    let value = value
        .as_u64()
        .with_context(|| format!("{key} must be a non-negative integer"))?;
    if value < min || value > max {
        bail!("{key} out of range ({min}..={max})");
    }
    Ok(value)
}

#[cfg(test)]
mod checkpoint_tests {
    use super::checkpoint_is_fresh;
    use std::path::Path;

    /// A dated checkpoint is fresh up to seven days old, inclusive.
    #[test]
    fn dated_checkpoint_is_fresh_for_seven_days() {
        let path = Path::new("unused-for-dated-names");
        let today = Some((2026, 6, 10));
        assert!(checkpoint_is_fresh(
            "checkpoint-2026-06-10-120000",
            path,
            today
        ));
        assert!(checkpoint_is_fresh(
            "checkpoint-2026-06-03-120000",
            path,
            today
        ));
        assert!(!checkpoint_is_fresh(
            "checkpoint-2026-06-02-120000",
            path,
            today
        ));
        assert!(!checkpoint_is_fresh(
            "checkpoint-2026-06-03-120000",
            path,
            None
        ));
    }
}
