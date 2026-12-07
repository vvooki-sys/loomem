//! Implicit boost cooldown against a `last_implicit_boost` later than the clock.

use tempfile::TempDir;

use super::{Chunk, RocksDbConfig, RocksDbStore};

fn store() -> (TempDir, RocksDbStore) {
    let tmp = TempDir::new().expect("tempdir");
    let config = RocksDbConfig {
        max_open_files: 100,
        compression: "none".to_string(),
        write_buffer_size: 4 * 1024 * 1024,
        max_write_buffer_number: 2,
    };
    let store = RocksDbStore::open(tmp.path(), &config).expect("open store");
    (tmp, store)
}

fn chunk(last_implicit_boost: Option<u64>) -> Chunk {
    serde_json::from_value(serde_json::json!({
        "id": "boosted", "content": "c", "stream": "s", "level": 0, "score": 1.0,
        "timestamp": 1_000, "consolidated": false, "dormant": false, "in_progress": false,
        "prompt_version": null, "source_ids": null, "last_decay": null, "metadata": null,
        "importance": 1.0, "last_implicit_boost": last_implicit_boost
    }))
    .expect("chunk")
}

/// A boost stamped later than the clock (clock stepped back, data from
/// another host) counts as "boosted just now": the cooldown holds, so no
/// boost is applied and the chunk is not rewritten.
#[test]
fn a_future_last_boost_keeps_the_cooldown() {
    let (_tmp, store) = store();
    let future = crate::timefmt::now_secs() + 86_400;
    store.store_chunk(&chunk(Some(future))).expect("store");

    let boosted = store
        .implicit_boost("boosted", 0.1, 2.0, 3_600)
        .expect("boost");

    assert!(!boosted, "the cooldown must not be skipped");
    let after = store.get_chunk("boosted").expect("get").expect("exists");
    assert_eq!(after.importance, Some(1.0));
    assert_eq!(after.last_implicit_boost, Some(future));
}

/// What release builds did before the fix: `now - last` wrapped to about
/// 2^64, which is never below the cooldown, so the boost was applied.
#[test]
fn a_wrapped_cooldown_age_is_never_below_the_cooldown() {
    let now = 1_000u64;
    let wrapped = now.wrapping_sub(now + 86_400);
    assert!(wrapped >= 3_600);
}
