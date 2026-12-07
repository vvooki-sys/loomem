//! Profile cache read with a `generated_at` later than the clock.

use std::sync::atomic::{AtomicU64, Ordering};

use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

use super::*;

/// A subscriber that enables every level, so the arguments of `debug!` lines
/// are evaluated as they are when debug logging is switched on.
struct EnableAll(AtomicU64);

impl Subscriber for EnableAll {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(self.0.fetch_add(1, Ordering::Relaxed) + 1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, _: &Event<'_>) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

fn store(dir: &Path) -> RocksDbStore {
    let config = crate::config::RocksDbConfig {
        max_open_files: 100,
        compression: "none".to_string(),
        write_buffer_size: 4 * 1024 * 1024,
        max_write_buffer_number: 2,
    };
    RocksDbStore::open(dir.join("db"), &config).expect("open store")
}

/// A cache file stamped later than the clock (clock stepped back) is read
/// with an age of zero: the cached profile is returned, with debug logging
/// on, without an overflow.
#[tokio::test]
async fn a_future_cached_profile_is_returned_without_overflow() {
    let _guard = tracing::subscriber::set_default(EnableAll(AtomicU64::new(0)));
    let dir = tempfile::TempDir::new().expect("tempdir");
    let store = store(dir.path());
    let cached = UserProfile {
        summary: "cached".to_string(),
        stream: "s".to_string(),
        generated_at: crate::timefmt::now_secs() + 86_400,
        ..Default::default()
    };
    let path = profile_cache_path(dir.path(), "s");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    std::fs::write(&path, serde_json::to_vec(&cached).expect("json")).expect("write");
    // Even if the cache read regresses, the fallback generation must not
    // reach a real model key.
    let llm = LlmConfig {
        api_key_env: "LOOMEM_TEST_NO_MODEL_KEY".to_string(),
        ..LlmConfig::default()
    };

    let profile = get_or_generate_profile(
        &Client::new(),
        &llm,
        &ProfileConfig::default(),
        &store,
        "s",
        dir.path(),
        false,
    )
    .await
    .expect("cached profile");

    assert_eq!(profile.summary, "cached");
    assert_eq!(profile.generated_at, cached.generated_at);
}
