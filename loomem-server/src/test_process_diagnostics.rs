//! The `process_diagnostics` branch the stock server runs.
//!
//! The shared fixture clears the flag so the store audit log stays in its own
//! directory. With it set, `memory_status` and `memory_stats` report the
//! process-wide LLM failure counters; without it they report zero. These tests
//! pin both sides. Neither tool writes a file.

use std::sync::Arc;

use loomem_core::llm_failures::{global, LlmFailureKind};
use loomem_core::storage::{UserRole, DEFAULT_STREAM_ID};
use serde_json::json;

use crate::auth::{AuthContext, KeyScope};
use crate::mcp::dispatcher::dispatch_tool;
use crate::tests::make_test_app;
use crate::AppState;

fn state_with(process_diagnostics: bool) -> Arc<AppState> {
    let (app, mut state) = make_test_app();
    drop(app);
    Arc::get_mut(&mut state)
        .expect("the router no longer holds the state")
        .process_diagnostics = process_diagnostics;
    state
}

async fn text_of(state: &Arc<AppState>, tool: &str) -> String {
    let auth = AuthContext::single_stream(
        DEFAULT_STREAM_ID,
        UserRole::Admin,
        KeyScope::Private,
        None,
        true,
    );
    let result = dispatch_tool(state, tool, json!({}), DEFAULT_STREAM_ID, &auth)
        .await
        .expect("tool result");
    result.content[0].text.clone()
}

/// The extraction failure count printed after `marker`.
fn extraction_failures(text: &str, marker: &str) -> u64 {
    let after = text
        .split(marker)
        .nth(1)
        .unwrap_or_else(|| panic!("{marker} in {text}"));
    let digits: String = after
        .split("extraction=")
        .nth(1)
        .unwrap_or_else(|| panic!("extraction= in {text}"))
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().expect("count")
}

const STATUS: &str = "LLM failures (last";
const STATS: &str = "llm_failures(global";

#[tokio::test]
async fn memory_status_and_stats_report_process_counters_when_diagnostics_are_on() {
    global().record(LlmFailureKind::Extraction);
    let state = state_with(true);
    assert!(extraction_failures(&text_of(&state, "memory_status").await, STATUS) >= 1);
    assert!(extraction_failures(&text_of(&state, "memory_stats").await, STATS) >= 1);
}

#[tokio::test]
async fn memory_status_and_stats_report_zero_counters_when_diagnostics_are_off() {
    global().record(LlmFailureKind::Extraction);
    let state = state_with(false);
    assert_eq!(
        extraction_failures(&text_of(&state, "memory_status").await, STATUS),
        0
    );
    assert_eq!(
        extraction_failures(&text_of(&state, "memory_stats").await, STATS),
        0
    );
}
