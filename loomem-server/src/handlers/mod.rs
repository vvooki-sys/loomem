pub mod admin;
pub mod ambient;
pub mod backfill_encrypt;
pub mod bench;
mod cache_invalidation;
pub mod co_occur;
pub mod context;
pub mod dashboard;
pub mod date_filter;
pub mod delete;
pub mod dream_schedule;
pub mod encryption;
pub mod feedback;
pub mod graph_repair;
pub(crate) mod graph_visibility;
pub mod ingest;
pub(crate) mod ingest_date;
pub mod purge;
pub mod scope;
pub mod search;
pub mod stats;
pub mod stream_stats;
pub mod types;
pub mod workers;

// Re-export all public handler functions so the router wiring in `server/routes.rs` doesn't need to change
pub use admin::{
    admin_ui_handler, api_delete_memory_handler, api_purge_namespace_handler,
    api_update_memory_handler, backfill_content_type_handler, backfill_event_dates_handler,
    boost_handler, build_graph_handler, delete_handler, dream_handler, extract_entities_handler,
    generate_memory_md_handler, graph_entity_handler, graph_stats_handler, health_handler,
    index_sync_health_handler, namespaces_handler, purge_namespace_handler, re_embed_all_handler,
    rebuild_tantivy_handler, rekey_name_index_handler, reprocess_legacy_handler,
    reset_backfill_handler, reset_importance_handler, status_handler, tag_tier_handler,
    whoami_handler,
};
pub use ambient::ambient_handler;
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
pub use backfill_encrypt::{
    encrypt_at_rest_backfill_handler, encrypt_at_rest_backfill_status_handler,
};
pub use bench::{admin_bench_history_handler, admin_bench_run_handler};
pub use co_occur::co_occur_handler;
pub use context::context_pack_handler;
pub use dashboard::{dashboard_memory_handler, memory_chain_handler};
pub use dream_schedule::{
    dream_schedule_get_handler, dream_schedule_put_handler, dream_schedule_run_handler,
};
pub use encryption::encryption_status_handler;
pub use feedback::feedback_handler;
pub use graph_repair::graph_entity_stream_repair_handler;
pub use ingest::{embed_missing_handler, retag_all_handler, score_all_handler, store_handler};
pub use search::{associate_handler, search_handler};
use serde_json::json;
pub use stats::{
    advisory_adjust_weights_handler, advisory_effectiveness_handler, advisory_handler,
    advisory_outcome_handler, assoc_consumed_handler, dream_discoveries_handler,
    dream_trigger_handler, stats_feedback_handler, stats_profile_handler, stats_stream_handler,
    stats_summary_handler, stats_trends_handler,
};
pub use stream_stats::{admin_stream_stats_handler, user_stream_stats_handler};
pub use workers::{
    admin_streams_stats_handler, admin_workers_pause_handler, admin_workers_pause_one_handler,
    admin_workers_resume_handler, admin_workers_resume_one_handler, admin_workers_status_handler,
};

/// Refuse (403) a caller without admin authority. For handlers that take
/// the `AuthContext` as an extractor; `admin::require_admin` covers handlers
/// that take the whole request.
pub(crate) fn ensure_admin(auth: &crate::auth::AuthContext) -> Result<(), AppError> {
    if auth.is_admin {
        Ok(())
    } else {
        Err(AppError::Forbidden("Admin access required".into()))
    }
}

/// Refuse (403) a non-admin caller unless chunk `id` is stored in the
/// caller's own stream. An unknown id is refused the same way, so the answer
/// does not tell whether a chunk exists in another stream.
pub(crate) fn ensure_chunk_access(
    state: &crate::AppState,
    auth: &crate::auth::AuthContext,
    id: &str,
) -> Result<(), AppError> {
    if auth.is_admin {
        return Ok(());
    }
    match state.store.get_chunk(id) {
        Ok(Some(chunk)) if chunk.stream == auth.stream_id => Ok(()),
        _ => Err(AppError::Forbidden("access denied".into())),
    }
}

/// Refuse a non-admin caller unless `stream` is its own stream
/// (`auth::validate_stream`): 400 for a malformed stream id, 403 for a
/// stream the caller has no right to. Admins pass unchecked, as before.
pub(crate) fn ensure_stream_access(
    auth: &crate::auth::AuthContext,
    stream: &str,
) -> Result<(), AppError> {
    if auth.is_admin {
        return Ok(());
    }
    crate::auth::validate_stream(auth, Some(stream))
        .map(|_| ())
        .map_err(|status| match status {
            StatusCode::BAD_REQUEST => AppError::BadRequest("Invalid stream id".into()),
            _ => AppError::Forbidden("Cross-stream access denied".into()),
        })
}

/// Ownership rule of the by-id delete and read routes for a non-admin
/// caller: `Ok` when chunk `id` is in the caller's own stream or does not
/// exist; `Err(Some(owner))` when it is in another stream, `Err(None)` when
/// it cannot be read (its owner is then unknown). Admins are not checked
/// (no store read), so their answers stay as they were.
pub(crate) fn check_chunk_owner(
    state: &crate::AppState,
    auth: &crate::auth::AuthContext,
    id: &str,
) -> Result<(), Option<String>> {
    if auth.is_admin {
        return Ok(());
    }
    match state.store.get_chunk(id) {
        Ok(Some(chunk)) if chunk.stream == auth.stream_id => Ok(()),
        Ok(Some(chunk)) => Err(Some(chunk.stream)),
        Ok(None) => Ok(()),
        Err(_) => Err(None),
    }
}

/// Refuse (403) a write by a caller whose key is shared-scope and whose role
/// may not write there — the rule `POST /v1/store` applies.
pub(crate) fn ensure_shared_write(auth: &crate::auth::AuthContext) -> Result<(), AppError> {
    if auth.scope == crate::auth::KeyScope::Shared && !auth.role.can_write() {
        return Err(AppError::Forbidden(
            "Read-only access: write operations not permitted for Reader role on shared scope."
                .into(),
        ));
    }
    Ok(())
}

/// Refuse (403) a delete of shared data by a caller whose key is
/// shared-scope and whose role is not Admin — the rule of
/// `POST /v1/purge/{id}`, with its message.
pub(crate) fn ensure_shared_delete(auth: &crate::auth::AuthContext) -> Result<(), AppError> {
    if auth.scope == crate::auth::KeyScope::Shared && !auth.role.can_delete_shared() {
        return Err(AppError::Forbidden(
            "Admin-only on shared scope: memory_purge requires Admin.".into(),
        ));
    }
    Ok(())
}

/// Shared error type for all handlers.
#[derive(Debug)]
pub enum AppError {
    Internal(anyhow::Error),
    BadRequest(String),
    Forbidden(String),
    NotFound(String),
    /// HTTP 409 Conflict (e.g. queuing a dream pass while the worker is off).
    Conflict(String),
    /// HTTP 413 Payload Too Large (e.g. feedback batch exceeds size cap).
    PayloadTooLarge(String),
}

/// The same message `IntoResponse` puts in the JSON `error` field, for
/// callers that render an error into text (e.g. MCP tool output).
impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AppError::Internal(err) => write!(f, "{err:#}"),
            AppError::BadRequest(message)
            | AppError::Forbidden(message)
            | AppError::NotFound(message)
            | AppError::Conflict(message)
            | AppError::PayloadTooLarge(message) => f.write_str(message),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        match self {
            AppError::Internal(err) => {
                let message = format!("{:#}", err);
                tracing::error!("Request error: {}", message);

                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({
                        "error": message
                    })),
                )
                    .into_response()
            }
            AppError::BadRequest(message) => (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": message
                })),
            )
                .into_response(),
            AppError::Forbidden(message) => (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": message
                })),
            )
                .into_response(),
            AppError::NotFound(message) => (
                StatusCode::NOT_FOUND,
                Json(json!({
                    "error": message
                })),
            )
                .into_response(),
            AppError::Conflict(message) => (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": message
                })),
            )
                .into_response(),
            AppError::PayloadTooLarge(message) => (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(json!({
                    "error": message
                })),
            )
                .into_response(),
        }
    }
}

impl<E> From<E> for AppError
where
    E: Into<anyhow::Error>,
{
    fn from(err: E) -> Self {
        Self::Internal(err.into())
    }
}
