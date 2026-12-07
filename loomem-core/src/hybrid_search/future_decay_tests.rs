//! Time decay in ranking for a document stamped later than the clock.

use super::super::HybridSearchEngine;
use crate::tantivy_index::SearchResult;

fn hit(id: &str, timestamp: i64) -> SearchResult {
    SearchResult {
        id: id.to_string(),
        content: format!("content of {id}"),
        user_id: "u".to_string(),
        app_id: "a".to_string(),
        level: 0,
        timestamp,
        stream: "s".to_string(),
        score: 10.0,
    }
}

/// A future-dated document (clock stepped back, data from another host)
/// gets at most the decay factor of age zero, so it never outranks an
/// otherwise identical current document. The engine clock is fixed to the
/// same instant as the current document, so a second boundary between two
/// clock reads cannot age it.
#[test]
fn a_future_dated_document_is_not_boosted() {
    const NOW: i64 = 1_792_430_400;
    let config = crate::hybrid_search::tests::test_config();
    let engine = HybridSearchEngine::with_fixed_time(config.clone(), NOW);
    let now = NOW;
    let future = now + 30 * 86_400;

    assert!(engine.compute_time_decay(future, 0, &config.search.decay) <= 1.0);

    let results = engine
        .fuse_with_vector(
            vec![hit("current", now), hit("future", future)],
            vec![],
            None,
        )
        .expect("fusion succeeds");
    let factor = |id: &str| {
        results
            .iter()
            .find(|r| r.id == id)
            .expect("present")
            .time_decay_factor
    };
    assert!(factor("future") <= factor("current"));
    assert_ne!(
        results[0].id, "future",
        "a future date must not lift the ranking"
    );
}
