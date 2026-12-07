//! `memory_store` and the clock: a reading before 1970 is refused.

use super::*;
use serde_json::json;

/// The `(id: <uuid>)` in a memory_store confirmation.
fn stored_id(text: &str) -> String {
    let after = text
        .split("(id: ")
        .nth(1)
        .expect("an id in the confirmation");
    after
        .split([')', ',', ' '])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// A clock before 1970 has no `u64` timestamp: `memory_store` answers
/// with a tool error and writes nothing; a valid clock reading is the
/// stored chunk's timestamp.
#[tokio::test]
async fn store_refuses_a_clock_before_1970() {
    let (_app, state) = crate::tests::make_test_app();
    let args = json!({"content": "Alice works at Acme."});
    let before = state.store.get_all_chunks().unwrap().len();
    let refused = store_stamp::tool_store_at(&state, args.clone(), "clock", None, None, (-1, 0))
        .await
        .expect("tool result");
    assert_eq!(refused.is_error, Some(true));
    assert!(refused.content[0].text.contains("before 1970"));
    assert_eq!(state.store.get_all_chunks().unwrap().len(), before);

    let stored = store_stamp::tool_store_at(&state, args, "clock", None, None, (1_792_432_800, 0))
        .await
        .expect("tool result");
    assert_ne!(stored.is_error, Some(true), "{}", stored.content[0].text);
    let id = stored_id(&stored.content[0].text);
    let chunk = state.store.get_chunk(&id).unwrap().expect("stored");
    assert_eq!(chunk.timestamp, 1_792_432_800);
}
