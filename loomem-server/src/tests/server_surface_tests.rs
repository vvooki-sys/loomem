//! Snapshot tests that pin the public surface of the default server: every
//! registered route (method + path) and the MCP `tools/list` result. They
//! guard refactors of the server wiring: a route or tool that appears,
//! disappears or changes method shows up as a snapshot diff.
//!
//! Included from `src/tests/mod.rs` via `#[path]`, so `super::*` is that
//! module (`make_test_app`, the axum/http imports).
//!
//! To regenerate after an intended change, run the tests with
//! `LOOMEM_UPDATE_SNAPSHOTS=1` and review the diff of `snapshots/`.

use super::*;
use regex::Regex;
use serde_json::{json, Value};

const ROUTES_SNAPSHOT: &str = include_str!("snapshots/default_routes.txt");
const MCP_TOOLS_SNAPSHOT: &str = include_str!("snapshots/default_mcp_tools.json");

/// Compare `actual` with a checked-in snapshot; rewrite it when
/// `LOOMEM_UPDATE_SNAPSHOTS=1`.
fn assert_snapshot(name: &str, expected: &str, actual: &str) {
    if std::env::var("LOOMEM_UPDATE_SNAPSHOTS").as_deref() == Ok("1") {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/tests/snapshots")
            .join(name);
        std::fs::write(&path, actual).expect("write snapshot");
        return;
    }
    assert!(
        expected == actual,
        "snapshot {name} differs; actual:\n{actual}"
    );
}

/// Route table of an axum `Router`, read from its `Debug` output (axum has
/// no public route introspection). One `METHOD /path` line per registered
/// method, sorted; `ANY` for a path served by a plain service. Only the path
/// router is read: the SPA fallback is pinned separately by its own tests.
fn route_table(router: &axum::Router) -> String {
    let debug = format!("{router:?}");
    let path_router = debug
        .split(", fallback_router:")
        .next()
        .expect("path_router section");
    let path_re = Regex::new(r#"RouteId\((\d+)\): "([^"]*)""#).expect("path regex");
    let paths: std::collections::HashMap<&str, &str> = path_re
        .captures_iter(path_router)
        .map(|c| {
            (
                c.get(1).expect("id").as_str(),
                c.get(2).expect("path").as_str(),
            )
        })
        .collect();
    let endpoint_re = Regex::new(
        r"RouteId\((\d+)\): (?:MethodRouter\(MethodRouter \{ (.*?), fallback: |Route\()",
    )
    .expect("endpoint regex");
    let method_re =
        Regex::new(r"\b(get|head|delete|options|patch|post|put|trace|connect): ([A-Za-z]+)")
            .expect("method regex");
    let mut lines = Vec::new();
    for cap in endpoint_re.captures_iter(path_router) {
        let path = paths
            .get(cap.get(1).expect("id").as_str())
            .expect("every endpoint has a path");
        match cap.get(2) {
            None => lines.push(format!("ANY {path}")),
            Some(methods) => {
                for m in method_re.captures_iter(methods.as_str()) {
                    if &m[2] != "None" {
                        lines.push(format!("{} {path}", m[1].to_uppercase()));
                    }
                }
            }
        }
    }
    assert_eq!(
        paths.len(),
        lines
            .iter()
            .map(|l| l.split_once(' ').expect("line").1)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        "every path must carry at least one method"
    );
    lines.sort();
    lines.join("\n") + "\n"
}

#[test]
fn default_routes_match_snapshot() {
    let (app, _) = make_test_app();
    assert_snapshot("default_routes.txt", ROUTES_SNAPSHOT, &route_table(&app));
}

/// POST one JSON-RPC message to `/mcp`; returns the body and session id.
async fn mcp_call(
    app: &axum::Router,
    body: Value,
    session: Option<&str>,
) -> (Value, Option<String>) {
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/mcp")
        .header(header::AUTHORIZATION, "Bearer admin-token")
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

#[tokio::test]
async fn default_mcp_tools_list_matches_snapshot() {
    let (app, _) = make_test_app();
    let init = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "snapshot-test", "version": "0"}
        }
    });
    let (_, sid) = mcp_call(&app, init, None).await;
    let sid = sid.expect("initialize returns a session id");
    let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}});
    let (body, _) = mcp_call(&app, list, Some(&sid)).await;
    let result = body.get("result").expect("tools/list result");
    let actual = serde_json::to_string_pretty(result).expect("pretty json") + "\n";
    assert_snapshot("default_mcp_tools.json", MCP_TOOLS_SNAPSHOT, &actual);
}

/// The builder the stock server binary uses (`server::build_router`)
/// registers the same routes as the test fixture.
#[tokio::test]
async fn build_router_matches_route_snapshot() {
    let (_, state) = make_test_app();
    let app = crate::server::build_router(state).expect("build_router");
    assert_snapshot("default_routes.txt", ROUTES_SNAPSHOT, &route_table(&app));
}

/// The stock router and `api_router(…, BearerToken)` register the same
/// routes with the same Bearer auth and differ in the fallback: the stock
/// router answers a path outside the API with the SPA fallback,
/// `api_router` with a bare 404.
#[tokio::test]
async fn stock_and_bearer_api_router_share_routes_and_auth_but_not_fallback() {
    use crate::server::{api_router, AuthMode};
    // The token comes from a variable cargo sets for every test process, so
    // the test changes no environment.
    let mut config = test_config();
    config.server.auth_token_env = "CARGO_PKG_NAME".to_string();
    let token = env!("CARGO_PKG_NAME");
    let (_, state) = make_test_app_cfg(config);
    let stock = crate::server::build_router(state.clone()).expect("build_router");
    let api = api_router(state, AuthMode::BearerToken).expect("api_router");
    for router in [&stock, &api] {
        let whoami = |token: Option<&str>| {
            let mut req = Request::builder().uri("/v1/whoami");
            if let Some(t) = token {
                req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
            }
            req.body(Body::empty()).expect("request")
        };
        let (status, _) = send(router.clone(), whoami(None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = send(router.clone(), whoami(Some(token))).await;
        assert_eq!(status, StatusCode::OK);
    }
    assert_eq!(route_table(&stock), route_table(&api));
    assert_snapshot("default_routes.txt", ROUTES_SNAPSHOT, &route_table(&api));

    let get = |path: &str| {
        Request::builder()
            .uri(path)
            .body(Body::empty())
            .expect("request")
    };
    for path in ["/", "/settings", "/missing.css"] {
        let spa_only = axum::Router::new().fallback(crate::spa::spa_fallback);
        let expected = send(spa_only, get(path)).await;
        assert_eq!(send(stock.clone(), get(path)).await, expected, "{path}");
        let (status, body) = send(api.clone(), get(path)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert!(body.is_empty(), "{path}: {body:?}");
    }
    let health = send(api, get("/health")).await;
    assert_eq!(send(stock, get("/health")).await, health);
}
