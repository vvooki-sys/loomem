//! `POST /v1/store` and the clock: a reading before 1970 is refused.

use super::*;
use loomem_core::storage::DEFAULT_STREAM_ID;

/// A clock before 1970 has no `u64` timestamp: `POST /v1/store` answers
/// 500 (`AppError::Internal`) and writes nothing; a valid clock reading
/// is the stored chunk's timestamp.
#[tokio::test]
async fn store_refuses_a_clock_before_1970() {
    let (_app, state) = crate::tests::make_test_app();
    let auth = || {
        AuthContext::single_stream(
            DEFAULT_STREAM_ID,
            loomem_core::storage::UserRole::Admin,
            crate::auth::KeyScope::Private,
            None,
            true,
        )
    };
    let payload = || -> StoreRequest {
        serde_json::from_value(serde_json::json!({"content": "Alice works at Acme."})).unwrap()
    };
    let before = state.store.get_all_chunks().unwrap().len();
    let refused = store_at(state.clone(), auth(), payload(), (-1, 0)).await;
    assert!(matches!(refused, Err(AppError::Internal(_))));
    assert_eq!(state.store.get_all_chunks().unwrap().len(), before);

    let stored = store_at(state.clone(), auth(), payload(), (1_792_432_800, 0))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let chunk = state
        .store
        .get_chunk(&stored.0.id)
        .unwrap()
        .expect("stored");
    assert_eq!(chunk.timestamp, 1_792_432_800);
}
