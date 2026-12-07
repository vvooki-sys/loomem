//! The reprocess loop and the clock: a reading before 1970 is refused.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use super::build_extracted_fact_chunk;
use super::reprocess_fact::{reprocess_fact, reprocess_source_chunk, ChunkTally, FactOutcome};
use loomem_core::memory_extractor::ExtractedFact;
use loomem_core::storage::Chunk;

fn source_chunk() -> Chunk {
    serde_json::from_value(serde_json::json!({
        "id": "src-001", "content": "The user said they prefer dark mode.",
        "stream": "test-stream", "level": 0, "score": 1.0, "timestamp": 1_704_067_200,
        "consolidated": false, "dormant": false, "in_progress": false
    }))
    .unwrap()
}

fn dark_mode_fact() -> ExtractedFact {
    ExtractedFact {
        content: "User prefers dark mode".to_string(),
        fact_type: "preference_or_decision".to_string(),
        subject: Some("User".to_string()),
        event_date: None,
        event_date_context: None,
        confidence: 0.95,
        attributed_to: None,
    }
}

/// A clock before 1970 has no `u64` timestamp: the reprocess loop counts the
/// fact as an error and writes nothing; a valid clock reading is the stored
/// fact's timestamp.
#[tokio::test]
async fn reprocess_fact_refuses_a_clock_before_1970() {
    let (_app, state) = crate::tests::make_test_app();
    let src = source_chunk();
    state.store.store_chunk(&src).expect("source chunk");
    let fact = dark_mode_fact();
    assert!(build_extracted_fact_chunk(&src, &fact, "m", (-1, 0)).is_none());
    let before = state.store.get_all_chunks().unwrap();
    assert_eq!(
        reprocess_fact(&state, &src, &fact, (-1, 0)).await,
        FactOutcome::ClockRefused
    );
    assert_eq!(state.store.get_all_chunks().unwrap().len(), before.len());

    let outcome = reprocess_fact(&state, &src, &fact, (1_792_432_800, 0)).await;
    assert_eq!(
        outcome,
        FactOutcome::Persisted {
            contradiction: false,
            stored: true
        }
    );
    let after = state.store.get_all_chunks().unwrap();
    assert_eq!(after.len(), before.len() + 1);
    assert!(after
        .iter()
        .any(|c| c.content == fact.content && c.timestamp == 1_792_432_800));
}

/// A loopback chat provider that counts its calls and returns no facts.
async fn counting_provider() -> (String, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        axum::routing::post(move || {
            let counter = counter.clone();
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                axum::Json(serde_json::json!({
                    "choices": [{"finish_reason": "stop",
                        "message": {"content": "{\"facts\": []}"}}],
                    "usage": {"prompt_tokens": 1, "completion_tokens": 1}
                }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, calls)
}

/// Every `cost:` row, in the default column family and in `costs`.
fn cost_rows(state: &crate::AppState) -> usize {
    let default = state.store.prefix_scan(b"cost:").count();
    let cf = state.store.db().cf_handle("costs").unwrap();
    let costs = state
        .store
        .db()
        .prefix_iterator_cf(&cf, b"cost:")
        .filter_map(Result::ok)
        .take_while(|(key, _)| key.starts_with(b"cost:"))
        .count();
    default + costs
}

/// A clock before 1970 skips the source chunk before extraction: no model
/// call, no `cost:` row, the stored source row byte-identical (so it can be
/// retried), and the chunk counted as one failed, processed chunk. With a
/// valid clock the same chunk goes to the model as before.
#[tokio::test]
async fn source_chunk_is_skipped_before_extraction_for_a_clock_before_1970() {
    let (url, calls) = counting_provider().await;
    let (_app, original) = crate::tests::make_test_app();
    let mut config = original.config.clone();
    config.knowledge_extraction.enabled = true;
    config.llm.provider = "stub".into();
    config.llm.providers.insert(
        "stub".into(),
        serde_json::from_value(serde_json::json!({"base_url": url})).unwrap(),
    );
    let (_app, state) = crate::tests::make_test_app_cfg(config);
    let src = source_chunk();
    state.store.store_chunk(&src).expect("source chunk");
    let key = format!("chunk:L{}:{}", src.level, src.id);
    let row_before = state
        .store
        .get(key.as_bytes())
        .unwrap()
        .expect("stored row");
    let costs_before = cost_rows(&state);

    let tally = reprocess_source_chunk(&state, &src, (-1, 0)).await;
    assert_eq!(
        tally,
        ChunkTally {
            processed: 1,
            errors: 1,
            ..ChunkTally::default()
        }
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0, "no model call");
    assert_eq!(cost_rows(&state), costs_before, "no cost row");
    assert_eq!(
        state.store.get(key.as_bytes()).unwrap().as_deref(),
        Some(row_before.as_slice()),
        "source row unchanged"
    );

    reprocess_source_chunk(&state, &src, (1_792_432_800, 0)).await;
    assert!(
        calls.load(Ordering::SeqCst) > 0,
        "a valid clock reaches the model"
    );
}
