//! Tests of `server::AuthMode::External`: the router serves a protected
//! route only when the host application attached an `AuthContext` to the
//! request, answers 401 otherwise, mounts no OAuth routes and needs no token
//! at start-up. A non-admin context gets exactly what it says: its own
//! streams, its memberships on MCP, no admin-only routes.
//!
//! Included from `src/tests/mod.rs` via `#[path]`, so `super::*` is that
//! module (`make_test_app`, `make_test_app_cfg`, `send`, the http imports).

use super::*;
use crate::auth::{AuthContext, KeyScope, StreamMembership};
use crate::server::{api_router, AuthMode};
use loomem_core::storage::UserRole;
use serde_json::{json, Value};

const ROUTES_SNAPSHOT: &str = include_str!("snapshots/default_routes.txt");
const MCP_TOOLS_SNAPSHOT: &str = include_str!("snapshots/default_mcp_tools.json");

/// Stream of the context the test host attaches.
const HOST_STREAM: &str = "host_session_stream";

/// `METHOD /path` lines of the route snapshot.
fn snapshot_routes() -> Vec<(Method, String)> {
    ROUTES_SNAPSHOT
        .lines()
        .map(|line| {
            let (method, path) = line.split_once(' ').expect("METHOD /path");
            (
                Method::from_bytes(method.as_bytes()).expect("method"),
                path.to_string(),
            )
        })
        .collect()
}

fn is_oauth_route(path: &str) -> bool {
    path.starts_with("/.well-known/oauth-") || path.starts_with("/oauth/")
}

/// Replace every `{param}` segment with a sample value.
fn sample_path(path: &str) -> String {
    path.split('/')
        .map(|seg| {
            if seg.starts_with('{') && seg.ends_with('}') {
                "sample1"
            } else {
                seg
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// A request with a JSON body, optionally carrying a Bearer header.
fn request(method: Method, path: &str, bearer: Option<&str>, body: &Value) -> Request<Body> {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = bearer {
        req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    req.body(Body::from(body.to_string())).expect("request")
}

/// The router a host would build: its own layer attaches `ctx` to every
/// request, the External API router serves them.
fn host_app(api: axum::Router, ctx: AuthContext) -> axum::Router {
    axum::Router::new()
        .fallback_service(api)
        .layer(axum::middleware::from_fn(
            move |mut req: axum::extract::Request, next: axum::middleware::Next| {
                req.extensions_mut().insert(ctx.clone());
                next.run(req)
            },
        ))
}

fn host_context(stream: &str) -> AuthContext {
    AuthContext::single_stream(stream, UserRole::Admin, KeyScope::Shared, None, true)
}

fn external_router() -> (axum::Router, Arc<AppState>) {
    let (_, state) = make_test_app();
    let app = api_router(state.clone(), AuthMode::External).expect("external router");
    (app, state)
}

/// Every protected route of the snapshot, with and without a Bearer header
/// (the fixture's valid token), answers 401 when no context is attached.
#[tokio::test]
async fn external_mode_refuses_every_protected_route_without_context() {
    let (app, _) = external_router();
    let protected: Vec<_> = snapshot_routes()
        .into_iter()
        .filter(|(m, p)| !(m == Method::GET && p == "/health") && !is_oauth_route(p))
        .collect();
    for mcp in [Method::POST, Method::DELETE] {
        assert!(protected.contains(&(mcp, "/mcp".to_string())));
    }
    let mut checked = 0;
    for (method, path) in &protected {
        // Any segment value reaches the auth layer; 401 must come before the
        // handler would look the value up.
        let uri = sample_path(path);
        for bearer in [None, Some("admin-token")] {
            let req = request(method.clone(), &uri, bearer, &json!({}));
            let (status, _) = send(app.clone(), req).await;
            assert_eq!(
                status,
                StatusCode::UNAUTHORIZED,
                "{method} {uri} (bearer: {bearer:?})"
            );
            checked += 1;
        }
    }
    assert_eq!(checked, protected.len() * 2);
    // `GET /mcp` is not a registered method (MCP over GET is not served);
    // it must not reach a handler either.
    for bearer in [None, Some("admin-token")] {
        let (status, _) = send(
            app.clone(),
            request(Method::GET, "/mcp", bearer, &json!({})),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "GET /mcp (bearer: {bearer:?})"
        );
    }
    assert!(protected.len() >= 70, "only {} routes", protected.len());
}

/// The OAuth routes exist to hand out the built-in token; External mounts
/// none of them, and `/health` stays public.
#[tokio::test]
async fn external_mode_mounts_no_oauth_routes_and_keeps_health_public() {
    let (app, _) = external_router();
    let oauth: Vec<_> = snapshot_routes()
        .into_iter()
        .filter(|(_, p)| is_oauth_route(p))
        .collect();
    assert_eq!(oauth.len(), 6);
    for (method, path) in oauth {
        let (status, _) = send(
            app.clone(),
            request(method.clone(), &path, None, &json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
    }
    let (status, _) = send(app, request(Method::GET, "/health", None, &json!({}))).await;
    assert_eq!(status, StatusCode::OK);
}

/// With an attached context a read route answers exactly what the Bearer
/// router answers to the valid token.
#[tokio::test]
async fn external_mode_with_context_matches_bearer_mode() {
    let (bearer_app, state) = make_test_app();
    let external = api_router(state, AuthMode::External).expect("external router");
    let host = host_app(external, host_context(DEFAULT_STREAM));
    for path in ["/v1/whoami", "/v1/namespaces"] {
        let via_bearer = send(
            bearer_app.clone(),
            request(Method::GET, path, Some("admin-token"), &json!({})),
        )
        .await;
        let via_host = send(host.clone(), request(Method::GET, path, None, &json!({}))).await;
        assert_eq!(via_bearer.0, StatusCode::OK, "{path}");
        assert_eq!(via_host, via_bearer, "{path}");
    }
}

const DEFAULT_STREAM: &str = loomem_core::storage::DEFAULT_STREAM_ID;

/// POST one JSON-RPC message to `/mcp` of `app` (no auth header).
async fn mcp_call(
    app: &axum::Router,
    body: Value,
    session: Option<&str>,
) -> (Value, Option<String>) {
    let mut req = request(Method::POST, "/mcp", None, &body);
    if let Some(sid) = session {
        req.headers_mut()
            .insert("mcp-session-id", sid.parse().expect("session header"));
    }
    let resp = app.clone().oneshot(req).await.expect("oneshot");
    assert_eq!(resp.status(), StatusCode::OK);
    let sid = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.expect("body");
    (serde_json::from_slice(&bytes).expect("json body"), sid)
}

/// `initialize`, then return the session id.
async fn mcp_session(app: &axum::Router) -> String {
    let init = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "external-auth-test", "version": "0"}
        }
    });
    let (_, sid) = mcp_call(app, init, None).await;
    sid.expect("initialize returns a session id")
}

async fn mcp_tool(app: &axum::Router, sid: &str, id: u64, name: &str, args: Value) -> String {
    let call = json!({
        "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": name, "arguments": args}
    });
    let (body, _) = mcp_call(app, call, Some(sid)).await;
    let result = body
        .get("result")
        .unwrap_or_else(|| panic!("{name}: {body}"));
    assert_ne!(result["isError"], json!(true), "{name}: {body}");
    result["content"][0]["text"]
        .as_str()
        .expect("text content")
        .to_string()
}

/// MCP over the External router with an attached context lists the same
/// tools as the default server.
#[tokio::test]
async fn external_mode_mcp_tools_list_matches_snapshot() {
    let (external, _) = external_router();
    let host = host_app(external, host_context(DEFAULT_STREAM));
    let sid = mcp_session(&host).await;
    let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}});
    let (body, _) = mcp_call(&host, list, Some(&sid)).await;
    let result = body.get("result").expect("tools/list result");
    let actual = serde_json::to_string_pretty(result).expect("pretty json") + "\n";
    assert_eq!(actual, MCP_TOOLS_SNAPSHOT);
}

/// `memory_store` and `memory_search` act on the stream of the context the
/// host attached.
#[tokio::test]
async fn external_mode_mcp_store_and_search_use_attached_stream() {
    let (external, state) = external_router();
    let host = host_app(external, host_context(HOST_STREAM));
    let sid = mcp_session(&host).await;
    let content = "The quarterly review moved to Thursday afternoon.";
    let stored = mcp_tool(&host, &sid, 3, "memory_store", json!({"content": content})).await;
    let id = stored
        .split("(id: ")
        .nth(1)
        .and_then(|rest| rest.split([')', ',', ' ']).next())
        .unwrap_or_else(|| panic!("no id in: {stored}"));
    let chunk = state
        .store
        .get_chunk_scoped(id, HOST_STREAM)
        .expect("read chunk")
        .expect("chunk stored in the attached stream");
    assert_eq!(chunk.content, content);
    let found = mcp_tool(
        &host,
        &sid,
        4,
        "memory_search",
        json!({"query": "quarterly review Thursday"}),
    )
    .await;
    assert!(found.contains("quarterly review"), "search: {found}");
}

/// The network auth policy does not apply to External: a non-loopback host
/// without a token builds, while Bearer refuses as before.
#[tokio::test]
async fn external_mode_needs_no_token_on_non_loopback_host() {
    let mut config = test_config();
    config.server.host = "0.0.0.0".into();
    config.server.auth_token_env = String::new();
    let (_, state) = make_test_app_cfg(config);
    assert!(api_router(state.clone(), AuthMode::External).is_ok());
    let err = api_router(state, AuthMode::BearerToken).expect_err("Bearer must refuse");
    assert!(err.to_string().contains("refusing to start"), "got: {err}");
}

/// The auth layer runs before the rate limiter: refused requests without a
/// context never reach the limiter and do not spend the budget of the stream
/// it would have charged, so a following request with a context still gets
/// through and the one after it is limited.
#[tokio::test]
async fn external_mode_refusals_do_not_spend_rate_limit_budget() {
    let (fixture, mut state) = make_test_app();
    drop(fixture);
    let limits = loomem_core::config::RateLimitConfig {
        enabled: true,
        search_rpm: 1,
        store_rpm: 1,
        delete_rpm: 1,
    };
    Arc::get_mut(&mut state)
        .expect("state not shared once the fixture router is dropped")
        .rate_limiter = Arc::new(rate_limiter::RateLimiter::new(limits));
    let external = api_router(state, AuthMode::External).expect("external router");
    let search = json!({"query": "budget"});
    for _ in 0..3 {
        let req = request(Method::POST, "/v1/search", None, &search);
        let (status, _) = send(external.clone(), req).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let host = host_app(external, host_context(DEFAULT_STREAM));
    let first = send(
        host.clone(),
        request(Method::POST, "/v1/search", None, &search),
    )
    .await;
    assert_eq!(first.0, StatusCode::OK, "{:?}", first.1);
    let second = send(host, request(Method::POST, "/v1/search", None, &search)).await;
    assert_eq!(second.0, StatusCode::TOO_MANY_REQUESTS);
}

// ── Non-admin attached contexts ─────────────────────────────────────────

/// A non-admin (Writer, shared scope) context on `stream`, with extra
/// stream memberships of the same role.
fn writer_context(stream: &str, extra: &[&str]) -> AuthContext {
    let mut ctx =
        AuthContext::single_stream(stream, UserRole::Writer, KeyScope::Shared, None, false);
    for other in extra {
        ctx.memberships.push(StreamMembership {
            stream_id: (*other).to_string(),
            role: UserRole::Writer,
            source: KeyScope::Shared,
        });
    }
    ctx
}

fn writer_host() -> axum::Router {
    let (external, _) = external_router();
    host_app(external, writer_context(HOST_STREAM, &[]))
}

/// REST routes that validate the requested stream refuse another stream
/// for a non-admin context and serve its own.
#[tokio::test]
async fn external_non_admin_context_is_held_to_its_stream_on_rest() {
    let host = writer_host();
    let pack = |stream: &str| json!({"query": "plans", "stream": stream});
    let (status, body) = send(
        host.clone(),
        request(
            Method::POST,
            "/v1/context-pack",
            None,
            &pack("other_stream"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body:?}");
    let (status, body) = send(
        host.clone(),
        request(Method::POST, "/v1/context-pack", None, &pack(HOST_STREAM)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");

    let entity = |stream: &str| format!("/v1/graph/entity/sample1?stream={stream}");
    let (status, body) = send(
        host.clone(),
        request(Method::GET, &entity("other_stream"), None, &json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body:?}");
    let (status, body) = send(
        host.clone(),
        request(Method::GET, &entity(HOST_STREAM), None, &json!({})),
    )
    .await;
    // Past the stream check: the empty graph has no such entity.
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body:?}");
    assert!(String::from_utf8_lossy(&body).contains("Entity not found"));

    // Search refuses a foreign stream too; this handler maps the refusal
    // to 400, not 403 (pre-existing mapping in `request_scope.rs`).
    let search = |stream: &str| json!({"query": "plans", "stream": stream});
    let (status, body) = send(
        host.clone(),
        request(Method::POST, "/v1/search", None, &search("other_stream")),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body:?}");
    assert!(String::from_utf8_lossy(&body).contains("Access denied"));
    let (status, body) = send(
        host,
        request(Method::POST, "/v1/search", None, &search(HOST_STREAM)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
}

/// An admin-only route refuses a non-admin context with 403.
#[tokio::test]
async fn external_non_admin_context_gets_403_on_admin_only_route() {
    let (status, body) = send(
        writer_host(),
        request(Method::GET, "/v1/dream/schedule", None, &json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body:?}");
    let (external, _) = external_router();
    let admin = host_app(external, host_context(HOST_STREAM));
    let (status, body) = send(
        admin,
        request(Method::GET, "/v1/dream/schedule", None, &json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
}

/// MCP tool calls with an explicit `stream` are held to the context's
/// memberships: a second membership is usable, a stream outside the list
/// is refused with a tool error.
#[tokio::test]
async fn external_non_admin_context_is_held_to_its_memberships_on_mcp() {
    const SECOND: &str = "host_second_stream";
    let (external, state) = external_router();
    let host = host_app(external, writer_context(HOST_STREAM, &[SECOND]));
    let sid = mcp_session(&host).await;

    let content = "Second stream note about the spring schedule.";
    let stored = mcp_tool(
        &host,
        &sid,
        3,
        "memory_store",
        json!({"content": content, "stream": SECOND}),
    )
    .await;
    let id = stored
        .split("(id: ")
        .nth(1)
        .and_then(|rest| rest.split([')', ',', ' ']).next())
        .unwrap_or_else(|| panic!("no id in: {stored}"));
    let chunk = state
        .store
        .get_chunk_scoped(id, SECOND)
        .expect("read chunk")
        .expect("chunk stored in the second membership");
    assert_eq!(chunk.content, content);

    let call = json!({
        "jsonrpc": "2.0", "id": 4, "method": "tools/call",
        "params": {"name": "memory_store",
                   "arguments": {"content": "not allowed", "stream": "other_stream"}}
    });
    let (body, _) = mcp_call(&host, call, Some(&sid)).await;
    assert!(body.get("error").is_none(), "{body}");
    let result = &body["result"];
    assert_eq!(result["isError"], json!(true), "{body}");
    let text = result["content"][0]["text"].as_str().expect("text");
    assert_eq!(
        text,
        "Access denied: no membership on stream 'other_stream'."
    );
}

/// Memberships on streams other than the primary one are not compared with
/// the global role, so this context is admitted. With the admin flag, REST
/// acts on such a stream with the global role and scope, MCP with the
/// membership's role and source (documented as not covered on
/// `AuthMode::External`); this pins today's answers.
#[tokio::test]
async fn external_admin_context_other_stream_membership_is_decided_as_today() {
    const SECOND: &str = "host_second_stream";
    let (external, state) = external_router();
    let mut ctx = host_context(HOST_STREAM);
    ctx.memberships.push(StreamMembership {
        stream_id: SECOND.to_string(),
        role: UserRole::Reader,
        source: KeyScope::Shared,
    });
    assert_eq!(crate::auth::context_is_well_formed(&ctx), Ok(()));
    let host = host_app(external, ctx);
    let in_second = |content: &str| {
        state
            .store
            .get_all_chunks()
            .expect("all chunks")
            .iter()
            .any(|c| c.stream == SECOND && c.content == content)
    };

    let rest = "Stored on the second stream over REST.";
    let (status, body) = send(
        host.clone(),
        request(
            Method::POST,
            "/v1/store",
            None,
            &json!({"content": rest, "stream": SECOND}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert!(in_second(rest));

    let sid = mcp_session(&host).await;
    let mcp = "Stored on the second stream over MCP.";
    let call = json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "memory_store",
                   "arguments": {"content": mcp, "stream": SECOND}}
    });
    let (body, _) = mcp_call(&host, call, Some(&sid)).await;
    assert_eq!(body["result"]["isError"], json!(true), "{body}");
    assert!(!in_second(mcp));
}

// ── The route-authority table, end to end in External mode ─────────────

use super::route_authority as authority;

/// Every non-public case of the route-authority table, as a request without
/// a Bearer header.
fn authority_requests() -> Vec<(String, Request<Body>)> {
    authority::route_cases()
        .into_iter()
        .filter(|c| !matches!(c.expect, authority::Expect::Public(_)))
        .map(|c| {
            let (method, _) = c.route.split_once(' ').expect("METHOD /path");
            let method = Method::from_bytes(method.as_bytes()).expect("method");
            let body = c.body.clone().unwrap_or_else(|| json!({}));
            (
                format!("{} {}", c.route, c.uri),
                request(method, &c.uri, None, &body),
            )
        })
        .collect()
}

/// Through the real `api_router` (auth and rate-limit layers, tracing) with
/// the non-admin context attached by an outer layer, as a host would, every
/// decision of the route-authority table holds, including the content and
/// unchanged-chunk checks; without a context every case gets 401, and with
/// a malformed context every case is refused with 500.
#[tokio::test]
async fn external_mode_holds_route_authority_decisions_end_to_end() {
    let (_, _, state) = authority::app_for(authority::non_admin_ctx()).await;
    let external = api_router(state.clone(), AuthMode::External).expect("external router");
    let host = host_app(external.clone(), authority::non_admin_ctx());
    let before = authority::foreign_chunk_json(&state);
    let mut failures = Vec::new();
    let cases = authority::route_cases()
        .into_iter()
        .chain(authority::variant_cases());
    for c in cases.filter(|c| !matches!(c.expect, authority::Expect::Public(_))) {
        failures.extend(authority::check_case(&host, &c).await);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(before, authority::foreign_chunk_json(&state));

    let mut malformed = authority::non_admin_ctx();
    malformed.stream_id = "access:evil".into();
    let broken_host = host_app(external.clone(), malformed);
    let requests = authority_requests();
    assert!(requests
        .iter()
        .any(|(label, _)| label.starts_with("POST /mcp")));
    for (label, req) in requests {
        let (status, _) = send(external.clone(), req).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "no context: {label}");
    }
    for (label, req) in authority_requests() {
        let (status, _) = send(broken_host.clone(), req).await;
        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "malformed context: {label}"
        );
    }
}

// The shared-scope role table for seven callers, end to end in this mode.
#[path = "external_auth_roles_tests.rs"]
mod roles_end_to_end;
