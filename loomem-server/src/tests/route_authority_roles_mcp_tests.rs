//! MCP half of the role tables of `route_authority_roles_tests.rs`: every
//! tool of `tools/list` for every caller, with an explicit outcome per cell
//! ([`T`]): served, served but failing for a stated reason unrelated to
//! authorization, or refused by the role gate.
//!
//! Included from `route_authority_roles_tests.rs` via `#[path]`, so
//! `super::*` is that module (the callers, `stored_rows`, `mcp_post`,
//! `check_tool`) and, through it, the route-authority fixture.

use super::*;

// ── MCP ──────────────────────────────────────────────────────────────────

/// The fixture has no model key: every profile build fails.
const NO_MODEL: &str = "Profile generation failed: LLM provider not available";
/// The fixture has no embedder: associations cannot be computed.
const NO_EMBEDDER: &str = "Association failed: Internal(No embedding provider available)";
/// Dreaming is off in the fixture's configuration.
const DREAM_OFF: &str = "Dream worker is disabled in config.";
/// The target chunk is in the caller's own stream, but the admin's default
/// stream is the shared one, so the tool's own stream check denies it (not
/// a role rule: the stock admin context reaches only its memberships over
/// MCP). `admin_works_on_its_own_stream_over_mcp` pins the positive path.
const OTHER_STREAM: &str = "Access denied: this memory belongs to another stream.";

/// One entry per tool of `tools/list`, in the order they are called (the
/// delete last), with the outcome for each caller (columns as `CALLERS`).
pub(in crate::tests) const TOOL_ROLES: &[(&str, [T; N])] = {
    use T::{Allowed as A, AllowedButFails as F, Denied as D, Refused as R};
    &[
        ("memory_search", [A; N]),
        ("memory_context", [A; N]),
        ("memory_profile", [F(NO_MODEL); N]),
        ("memory_status", [A; N]),
        ("memory_stats", [A; N]),
        ("memory_reflect", [A; N]),
        ("memory_graph", [A; N]),
        ("memory_namespaces", [A; N]),
        ("memory_history", [A, A, A, A, D(OTHER_STREAM), A, A]),
        ("memory_feedback", [A; N]),
        ("memory_store", [A, R, A, A, A, A, A]),
        ("memory_ingest", [A, R, A, A, A, A, A]),
        (
            "memory_associate",
            [
                F(NO_EMBEDDER),
                R,
                F(NO_EMBEDDER),
                F(NO_EMBEDDER),
                F(NO_EMBEDDER),
                F(NO_EMBEDDER),
                F(NO_EMBEDDER),
            ],
        ),
        (
            "memory_dream",
            [
                F(DREAM_OFF),
                R,
                R,
                F(DREAM_OFF),
                F(DREAM_OFF),
                F(DREAM_OFF),
                F(DREAM_OFF),
            ],
        ),
        ("memory_delete", [A, R, R, A, D(OTHER_STREAM), A, A]),
    ]
};

pub(in crate::tests) fn role_tool_args(name: &str) -> Value {
    match name {
        "memory_store" | "memory_ingest" => json!({"content": "role tool write"}),
        "memory_search" | "memory_context" | "memory_associate" => json!({"query": QUERY}),
        "memory_graph" => json!({"entity": "alpha"}),
        "memory_history" | "memory_delete" => json!({"chunk_id": OWN_ID}),
        "memory_feedback" => json!({
            "chunk_id": OWN_ID, "usefulness": 3, "harmful": false,
            "justification": "j", "model_version": "m"
        }),
        _ => json!({}),
    }
}

#[tokio::test]
async fn shared_scope_roles_on_every_mcp_tool() {
    let mut failures = Vec::new();
    for (i, who) in CALLERS.iter().enumerate() {
        let (app, state) = roles_app(i).await;
        let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                       "clientInfo": {"name": "roles-test", "version": "0"}}});
        let (_, sid) = mcp_post(&app, init, None).await;
        let sid = sid.expect("session id");
        if i == 0 {
            let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}});
            let (body, _) = mcp_post(&app, list, Some(&sid)).await;
            let listed: std::collections::BTreeSet<String> = body["result"]["tools"]
                .as_array()
                .expect("tools")
                .iter()
                .map(|t| t["name"].as_str().expect("name").to_string())
                .collect();
            let decided: std::collections::BTreeSet<String> =
                TOOL_ROLES.iter().map(|(n, _)| n.to_string()).collect();
            assert_eq!(listed, decided, "every MCP tool needs a role decision");
        }
        for (n, (name, expect)) in TOOL_ROLES.iter().enumerate() {
            let before = stored_rows(&state);
            let call = json!({"jsonrpc": "2.0", "id": 10 + n, "method": "tools/call",
                "params": {"name": name, "arguments": role_tool_args(name)}});
            let (body, _) = mcp_post(&app, call, Some(&sid)).await;
            let want = expect[i];
            if let Err(why) = check_tool(&body, want) {
                failures.push(format!("{name} [{who}]: {why}"));
            } else if matches!(want, T::Refused | T::Denied(_)) && before != stored_rows(&state) {
                failures.push(format!("{name} [{who}]: refused but stored rows changed"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The admin caller on a chunk in its own default stream: `memory_history`
/// and `memory_delete` are allowed and do their work.
#[tokio::test]
async fn admin_works_on_its_own_stream_over_mcp() {
    const ADMIN: usize = 4;
    const TARGET: &str = "role-admin-own";
    let (app, state) = roles_app(ADMIN).await;
    state
        .store
        .store_chunk(&bf_chunk(TARGET, DEFAULT_STREAM_ID, "admin own target"))
        .expect("seed admin target");
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "roles-test", "version": "0"}}});
    let sid = mcp_post(&app, init, None).await.1.expect("session id");
    let call = |id, name| {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": name, "arguments": {"chunk_id": TARGET}}})
    };
    let (body, _) = mcp_post(&app, call(2, "memory_history"), Some(&sid)).await;
    check_tool(&body, T::Allowed).expect("history allowed");
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(
        text.contains(&format!("id: {TARGET}")),
        "history entry missing: {body}"
    );
    let (body, _) = mcp_post(&app, call(3, "memory_delete"), Some(&sid)).await;
    check_tool(&body, T::Allowed).expect("delete allowed");
    let gone = state
        .store
        .get_chunk(TARGET)
        .expect("get chunk")
        .is_none_or(|c| c.deleted_at.is_some());
    assert!(gone, "admin delete left the chunk in place: {body}");
}
