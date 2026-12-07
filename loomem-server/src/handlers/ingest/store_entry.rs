//! `POST /v1/store`: the handler reads the clock and refuses a reading
//! before 1970 before the store runs.

use std::sync::Arc;

use axum::extract::State;
use axum::Json;

use super::super::types::{StoreRequest, StoreResponse};
use super::super::AppError;
use crate::auth::AuthContext;
use crate::AppState;

pub async fn store_handler(
    State(state): State<Arc<AppState>>,
    axum::Extension(auth): axum::Extension<AuthContext>,
    Json(payload): Json<StoreRequest>,
) -> Result<Json<StoreResponse>, AppError> {
    store_at(state, auth, payload, loomem_core::timefmt::now()).await
}

/// [`store_handler`] with the clock reading injected, so a test can pass a
/// clock before 1970: it has no `u64` timestamp, so the store is refused
/// (500) before anything is written, rather than stamped with a wrapped one.
pub(super) async fn store_at(
    state: Arc<AppState>,
    auth: AuthContext,
    payload: StoreRequest,
    now: loomem_core::timefmt::UnixInstant,
) -> Result<Json<StoreResponse>, AppError> {
    let stored_timestamp = u64::try_from(now.0)
        .map_err(|_| AppError::Internal(anyhow::anyhow!("system clock reads before 1970")))?;
    super::store_stamped(state, auth, payload, (now.0, stored_timestamp)).await
}

#[cfg(test)]
#[path = "clock_tests.rs"]
mod clock_tests;
