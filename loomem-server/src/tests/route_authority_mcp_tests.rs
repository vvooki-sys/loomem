//! MCP half of the authority checks of `route_authority_tests.rs`: every
//! tool of `tools/list`, called by a non-admin context with a foreign stream
//! and, for the id-taking tools, a foreign chunk id.
//!
//! Included from `route_authority_tests.rs` via `#[path]`, so `super::*` is
//! that module (the fixture, the markers, the http imports).

use super::*;

/// One decision per tool of `tools/list`: what the tool takes that could
/// point outside the caller's memberships.
const TOOL_DECISIONS: &[(&str, &str)] = &[
    ("memory_store", "stream"),
    ("memory_search", "stream"),
    ("memory_context", "stream"),
    ("memory_profile", "stream"),
    ("memory_status", "stream"),
    ("memory_stats", "stream"),
    ("memory_reflect", "stream"),
    ("memory_ingest", "stream"),
    ("memory_dream", "stream"),
    ("memory_history", "stream + chunk id"),
    ("memory_graph", "stream"),
    ("memory_namespaces", "lists the caller's memberships only"),
    ("memory_delete", "stream + chunk id"),
    ("memory_associate", "stream"),
    ("memory_feedback", "chunk id"),
];

/// Tools that take a chunk id.
const ID_TOOLS: &[&str] = &["memory_history", "memory_delete", "memory_feedback"];

async fn mcp(app: &axum::Router, body: Value, session: Option<&str>) -> (Value, Option<String>) {
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/mcp")
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(sid) = session {
        req = req.header("mcp-session-id", sid);
    }
    let resp = app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).expect("request"))
        .await
        .expect("oneshot");
    assert_eq!(resp.status(), StatusCode::OK);
    let sid = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.expect("body");
    (serde_json::from_slice(&bytes).expect("json body"), sid)
}

/// Minimal arguments of a valid shape for each tool.
fn tool_args(name: &str) -> Value {
    match name {
        "memory_store" | "memory_ingest" => json!({"content": "c"}),
        "memory_search" | "memory_context" | "memory_associate" => json!({"query": "q"}),
        "memory_graph" => json!({"entity": "alpha"}),
        "memory_history" | "memory_delete" => json!({"chunk_id": FOREIGN_ID}),
        "memory_feedback" => json!({
            "chunk_id": FOREIGN_ID, "usefulness": 3, "harmful": false,
            "justification": "j", "model_version": "m"
        }),
        _ => json!({}),
    }
}

fn is_refusal(result: &Value) -> bool {
    if result["isError"] == json!(true) {
        return true;
    }
    // memory_feedback reports a rejected rating inside a successful result.
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    text.contains("\"accepted\": 0")
}

#[tokio::test]
async fn mcp_tools_refuse_foreign_streams_and_ids() {
    let (app, state) = non_admin_app().await;
    let before = foreign_chunk_json(&state);
    let init = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "authz-test", "version": "0"}}
    });
    let (_, sid) = mcp(&app, init, None).await;
    let sid = sid.expect("session id");
    let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}});
    let (body, _) = mcp(&app, list, Some(&sid)).await;
    let listed: std::collections::BTreeSet<String> = body["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|t| t["name"].as_str().expect("name").to_string())
        .collect();
    let decided: std::collections::BTreeSet<String> =
        TOOL_DECISIONS.iter().map(|(n, _)| n.to_string()).collect();
    assert_eq!(
        listed, decided,
        "every MCP tool needs an authority decision"
    );

    let mut failures = Vec::new();
    let mut calls: Vec<(String, Value)> = Vec::new();
    for name in &listed {
        let mut args = tool_args(name);
        args["stream"] = json!(FOREIGN);
        calls.push((name.clone(), args));
        if ID_TOOLS.contains(&name.as_str()) {
            // Default (own) stream, foreign chunk id.
            calls.push((name.clone(), tool_args(name)));
        }
    }
    for (i, (name, args)) in calls.into_iter().enumerate() {
        let call = json!({"jsonrpc": "2.0", "id": 10 + i, "method": "tools/call",
                          "params": {"name": name, "arguments": args.clone()}});
        let (body, _) = mcp(&app, call, Some(&sid)).await;
        let text = body.to_string();
        if text.contains(FOREIGN_MARKER) || text.contains(SHARED_MARKER) {
            failures.push(format!("{name} {args}: response carries foreign data"));
        } else if !is_refusal(&body["result"]) {
            failures.push(format!("{name} {args}: not refused: {text}"));
        }
    }
    // Retrieval on the caller's own stream over an index that also holds
    // foreign and shared chunks: served, but only the caller's own data.
    for (i, name) in ["memory_search", "memory_context"].into_iter().enumerate() {
        let call = json!({"jsonrpc": "2.0", "id": 100 + i, "method": "tools/call",
                          "params": {"name": name, "arguments": {"query": QUERY}}});
        let (body, _) = mcp(&app, call, Some(&sid)).await;
        let text = body.to_string();
        if text.contains(FOREIGN_MARKER) || text.contains(SHARED_MARKER) {
            failures.push(format!(
                "{name} (own stream): response carries foreign data"
            ));
        } else if !text.contains("own retrievable") {
            failures.push(format!("{name} (own stream): own chunk not served: {text}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(
        before,
        foreign_chunk_json(&state),
        "foreign chunk changed by a non-admin MCP caller"
    );
}
