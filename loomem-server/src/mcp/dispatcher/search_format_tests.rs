//! Full-text snapshot of the `memory_search` output after the line renderer
//! moved into `search_format`: header, one line per hit (plain, `[UPDATED]`,
//! trust tier `b`) and footer, scores masked. Plus the `[trust:?]` sentinel
//! for a hit whose chunk is not in the store.
use super::search_format::{render_line, render_lines};
use super::tool_search;
use crate::handlers::types::SearchResult;
use crate::AppState;
use loomem_core::storage::Chunk;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;

const STREAM: &str = "search-format";
const RECORDED: i64 = 1_704_067_200; // 2024-01-01

fn chunk(id: &str, content: &str) -> Chunk {
    serde_json::from_value(json!({
        "id": id, "content": content,
        "stream": STREAM, "level": 0, "score": 1.0, "timestamp": RECORDED,
        "consolidated": false, "dormant": false, "in_progress": false
    }))
    .unwrap()
}

async fn persist(state: &Arc<AppState>, chunk: Chunk) {
    let content = chunk.content.clone();
    crate::handlers::ingest::persist_chunk(
        state, chunk, &content, "default", "default", STREAM, 0, RECORDED, None, None,
    )
    .await
    .unwrap();
}

/// Three live hits: a plain note, a successor (`supersedes_id` set, its
/// predecessor stored but no longer latest) and a low-trust note.
async fn seed(state: &Arc<AppState>) {
    persist(state, chunk("plain", "snapfixture plain note")).await;
    let mut old = chunk("old", "snapfixture stale note");
    old.is_latest = false;
    persist(state, old).await;
    let mut updated = chunk("updated", "snapfixture updated note");
    updated.supersedes_id = Some("old".into());
    persist(state, updated).await;
    let mut low = chunk("lowtrust", "snapfixture guarded note");
    low.trust_level = Some("b".into());
    persist(state, low).await;
}

/// The line each fixture id must render to, score masked.
fn expected_line(index: usize, id: &str) -> String {
    let (tag, content, note) = match id {
        "plain" => ("[trust:a1 ×1.00]", "snapfixture plain note", ""),
        "updated" => (
            "[trust:a1 ×1.00]",
            "snapfixture updated note",
            " [UPDATED — supersedes older version]",
        ),
        "lowtrust" => ("[trust:b ×0.80]", "snapfixture guarded note", ""),
        other => panic!("unexpected hit {other}"),
    };
    format!("{index}. [2024-01-01] {tag} {content}{note} (score: #) (id: {id})\n")
}

fn mask_scores(text: &str) -> String {
    regex::Regex::new(r"\(score: [0-9.]+\)")
        .unwrap()
        .replace_all(text, "(score: #)")
        .into_owned()
}

fn hit_ids(text: &str) -> Vec<String> {
    regex::Regex::new(r"\(id: ([^)]+)\)")
        .unwrap()
        .captures_iter(text)
        .map(|c| c[1].to_string())
        .collect()
}

#[tokio::test]
async fn tool_search_text_is_header_rendered_lines_and_footer() {
    let (_, state) = crate::tests::make_test_app();
    seed(&state).await;
    let result = tool_search(&state, json!({"query": "snapfixture", "top_k": 5}), STREAM)
        .await
        .unwrap();
    assert_ne!(result.is_error, Some(true));
    let text = mask_scores(&result.content[0].text);

    // Ranking among equal-length ties is not part of this contract; the
    // snapshot is rebuilt in the observed id order and compared whole.
    let ids = hit_ids(&text);
    assert_eq!(ids.len(), 3, "{text}");
    let mut expected = "Found 3 relevant memories:\n\n".to_string();
    for (i, id) in ids.iter().enumerate() {
        expected.push_str(&expected_line(i + 1, id));
    }
    expected.push_str("\nNote: When facts have dates, ALWAYS prefer the most recent version. Items marked [UPDATED] supersede older versions.");
    assert_eq!(text, expected);
}

fn hit(id: &str, timestamp: Option<i64>, content_type: Option<&str>) -> SearchResult {
    SearchResult {
        id: id.into(),
        content: format!("ghost {id}"),
        score: 0.5,
        metadata: timestamp.map(|ts| json!({"timestamp": ts})),
        trace_info: None,
        signal_breakdown: None,
        content_type: content_type.map(str::to_string),
        content_type_source: None,
        evidence: None,
    }
}

#[test]
fn render_line_marks_a_missing_chunk_with_the_trust_sentinel() {
    let (_, state) = crate::tests::make_test_app();
    assert_eq!(
        render_line(
            &state.store,
            0,
            &hit("g1", Some(RECORDED), None),
            None,
            false
        ),
        "1. [2024-01-01] [trust:?] ghost g1 (score: 0.50) (id: g1)\n"
    );
    assert_eq!(
        render_line(
            &state.store,
            4,
            &hit("g2", None, Some("case_study")),
            None,
            false
        ),
        "5. [] [case_study] [trust:?] ghost g2 (score: 0.50) (id: g2)\n"
    );
    let both = [hit("g1", Some(RECORDED), None), hit("g2", None, None)];
    assert_eq!(
        render_lines(&state.store, &both, &HashMap::new(), false),
        "1. [2024-01-01] [trust:?] ghost g1 (score: 0.50) (id: g1)\n\
         2. [] [trust:?] ghost g2 (score: 0.50) (id: g2)\n"
    );
    assert_eq!(render_lines(&state.store, &[], &HashMap::new(), false), "");
}

/// A legacy chunk carrying an event date that differs from its record date
/// (stored at `RECORDED` = 2024-01-01).
fn dated_chunk(id: &str, event_date: &str) -> Chunk {
    let mut c = chunk(id, &format!("ghost {id}"));
    let fact = loomem_core::memory_extractor::ExtractedFact {
        content: c.content.clone(),
        fact_type: "event".into(),
        subject: None,
        event_date: Some(event_date.to_string()),
        event_date_context: None,
        confidence: 0.9,
        attributed_to: None,
    };
    c.extraction_meta = Some(fact.to_extraction_meta(None, STREAM));
    c
}

/// Stage 2: with a storage-date filter active (`stored_axis` true, set from
/// `time_filter`), the `[date]` label is the record date Stage 1 cut on, not
/// the event date; without it the label is the event date exactly as before.
#[tokio::test]
async fn stored_axis_switches_the_date_label_to_the_record_date() {
    let (_, state) = crate::tests::make_test_app();
    persist(&state, dated_chunk("dated", "2020-02-03")).await;
    let hit = hit("dated", Some(RECORDED), None);
    assert_eq!(
        render_line(&state.store, 0, &hit, None, false),
        "1. [2020-02-03] [trust:a1 ×1.00] ghost dated (score: 0.50) (id: dated)\n",
        "event axis (no time_filter) keeps the event date"
    );
    assert_eq!(
        render_line(&state.store, 0, &hit, None, true),
        "1. [2024-01-01] [trust:a1 ×1.00] ghost dated (score: 0.50) (id: dated)\n",
        "storage axis (time_filter) shows the record date, never the event date"
    );
}

const DAY0: i64 = 1_685_577_600; // 2023-06-01

/// A legacy chunk with an explicit record timestamp and an event date on a
/// different day, so its two axes never collide.
fn dated_chunk_at(id: &str, content: &str, event_date: &str, ts: i64) -> Chunk {
    let mut c: Chunk = serde_json::from_value(json!({
        "id": id, "content": content,
        "stream": STREAM, "level": 0, "score": 1.0, "timestamp": ts,
        "consolidated": false, "dormant": false, "in_progress": false
    }))
    .unwrap();
    let fact = loomem_core::memory_extractor::ExtractedFact {
        content: content.into(),
        fact_type: "event".into(),
        subject: None,
        event_date: Some(event_date.to_string()),
        event_date_context: None,
        confidence: 0.9,
        attributed_to: None,
    };
    c.extraction_meta = Some(fact.to_extraction_meta(None, STREAM));
    c
}

/// Persist a chunk at its own record timestamp (unlike `persist`, which pins
/// every chunk to `RECORDED`).
async fn persist_at(state: &Arc<AppState>, chunk: Chunk) {
    let content = chunk.content.clone();
    let ts = i64::try_from(chunk.timestamp).unwrap();
    crate::handlers::ingest::persist_chunk(
        state, chunk, &content, "default", "default", STREAM, 0, ts, None, None,
    )
    .await
    .unwrap();
}

/// Test app with day grouping and predecessor lines on, LLM pinned off.
fn grouped_state_with_predecessor() -> Arc<AppState> {
    let (_, original) = crate::tests::make_test_app();
    let mut config = original.config.clone();
    config.mcp.search_include_predecessor = true;
    config.mcp.search_group_by = loomem_core::config::SearchGroupBy::Day;
    config.llm.api_key = None;
    config.llm.api_key_env = "LOOMEM_TEST_KEY_THAT_IS_NEVER_SET".into();
    config.llm.providers.clear();
    crate::tests::make_test_app_cfg(config).1
}

/// Stage 2, through the public `tool_search` entry point (not the renderers
/// directly): `time_filter` must switch EVERY displayed date — the hit `[date]`,
/// the `## <day>` group header and the `↳ previously` predecessor line — to the
/// storage axis, and omitting it must keep them all on the event axis. This is
/// the test that fails if `tool_search` ever stops computing/forwarding the
/// `stored_axis` flag to any of those three renderers.
#[tokio::test]
async fn tool_search_time_filter_switches_every_displayed_date_to_the_storage_axis() {
    let state = grouped_state_with_predecessor();
    // Predecessor (no longer latest): event 2019-01-01, recorded 2023-06-01.
    let mut old = dated_chunk_at("pp-old", "stage2pubpath earlier value", "2019-01-01", DAY0);
    old.is_latest = false;
    persist_at(&state, old).await;
    // The hit: event 2020-02-03, recorded 2024-01-01, supersedes the old one.
    let mut cur = dated_chunk_at(
        "pp-cur",
        "stage2pubpath current value",
        "2020-02-03",
        RECORDED,
    );
    cur.supersedes_id = Some("pp-old".into());
    persist_at(&state, cur).await;

    // No time_filter → event axis for the hit, the day header and the predecessor.
    let event = tool_search(
        &state,
        json!({"query": "stage2pubpath", "top_k": 1}),
        STREAM,
    )
    .await
    .unwrap();
    let t = &event.content[0].text;
    assert!(t.contains("## 2020-02-03"), "event-date day header: {t}");
    assert!(t.contains("[2020-02-03]"), "hit shows the event date: {t}");
    assert!(
        t.contains("↳ previously [2019-01-01]:"),
        "predecessor shows its event date: {t}"
    );
    assert!(
        !t.contains("2024-01-01") && !t.contains("2023-06-01"),
        "no storage dates leak onto the event axis: {t}"
    );

    // time_filter set → storage axis everywhere; the hit passes (recorded 2024-01-01).
    let stored = tool_search(
        &state,
        json!({"query": "stage2pubpath", "top_k": 1, "time_filter": "2024-01-01"}),
        STREAM,
    )
    .await
    .unwrap();
    let s = &stored.content[0].text;
    assert!(s.contains("## 2024-01-01"), "storage-date day header: {s}");
    assert!(s.contains("[2024-01-01]"), "hit shows the record date: {s}");
    assert!(
        s.contains("↳ previously [2023-06-01]:"),
        "predecessor shows its record date: {s}"
    );
    assert!(
        !s.contains("2020-02-03") && !s.contains("2019-01-01"),
        "no event dates leak onto the storage axis: {s}"
    );
}
