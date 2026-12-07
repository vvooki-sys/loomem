//! `memory_store` stamped with an injected clock reading.

use std::sync::Arc;

use serde_json::Value;

use super::{JsonRpcError, ToolResult};
use crate::AppState;
use loomem_core::timefmt;

pub(super) async fn tool_store(
    state: &Arc<AppState>,
    args: Value,
    stream_id: &str,
    user_id: Option<String>,
) -> Result<ToolResult, JsonRpcError> {
    tool_store_at(state, args, stream_id, user_id, None, timefmt::now()).await
}

#[cfg(feature = "hosted-engine")]
#[allow(dead_code)] // only the Hosted library target calls this
pub(crate) async fn hosted_store(
    state: &Arc<AppState>,
    args: Value,
    stream_id: &str,
    user_id: Option<String>,
    record_id: String,
) -> Result<ToolResult, JsonRpcError> {
    tool_store_at(
        state,
        args,
        stream_id,
        user_id,
        Some(record_id),
        timefmt::now(),
    )
    .await
}

/// `memory_store` stamped with the clock reading `now` (injected so a test
/// can pass a clock before 1970). Such a clock has no `u64` timestamp: the
/// store is refused with a tool error before anything is written, rather
/// than stamped with a wrapped one.
pub(super) async fn tool_store_at(
    state: &Arc<AppState>,
    args: Value,
    stream_id: &str,
    user_id: Option<String>,
    record_id: Option<String>,
    now: timefmt::UnixInstant,
) -> Result<ToolResult, JsonRpcError> {
    let Ok(timestamp) = u64::try_from(now.0) else {
        return Ok(ToolResult::error(
            "Failed to store: system clock reads before 1970".to_string(),
        ));
    };
    super::tool_store_inner(state, args, stream_id, user_id, record_id, timestamp).await
}
