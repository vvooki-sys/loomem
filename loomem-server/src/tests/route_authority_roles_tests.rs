//! Shared-scope role rules of the protected surface, for seven callers on
//! their own stream: a private-scope Writer, Reader and Admin-role caller, a
//! shared-scope Reader, Writer and Admin-role caller (none of these six with
//! the admin flag), and an admin (the context the stock server gives every
//! caller).
//!
//! On a shared-scope key, writing needs a role that can write and deleting
//! needs the Admin role; a private-scope key is not limited by role (the
//! rules of `UserRole`, `POST /v1/store` and the MCP dispatcher). Every
//! protected route and every MCP tool needs an explicit expectation for each
//! of the callers, and a refused request must leave every row of the default
//! column family as it was. Callers with memberships of mixed scope or
//! role are pinned in the child module `memberships`.
//!
//! Requests name the caller's own stream and own chunks, so the role rule is
//! the only thing that can refuse them. Routes that start process-wide
//! background jobs (`build-graph`, `extract-entities`, `re-embed-all`,
//! `rebuild-tantivy`) or a benchmark subprocess (`admin/bench/run`) are not
//! sent as admin; their admin statuses are pinned by
//! `admin_statuses_unchanged_on_guarded_routes`.
//!
//! Included from `route_authority_tests.rs` via `#[path]`, so `super::*` is
//! that module (the fixture, the request helper, the http imports).

use super::*;

/// Number of callers, i.e. columns of the tables below.
pub(in crate::tests) const N: usize = 7;

/// The callers, in the column order of the tables below. The two
/// private-scope callers added last must get the same answers as the
/// private-scope Writer: a private-scope key is not limited by role.
pub(in crate::tests) const CALLERS: [&str; N] = [
    "private Writer",
    "shared Reader",
    "shared Writer",
    "shared Admin-role (no admin flag)",
    "admin",
    "private Reader",
    "private Admin-role (no admin flag)",
];

pub(in crate::tests) fn caller(i: usize) -> AuthContext {
    match i {
        0 => ctx(OWN, UserRole::Writer, KeyScope::Private, &[]),
        1 => ctx(OWN, UserRole::Reader, KeyScope::Shared, &[]),
        2 => ctx(OWN, UserRole::Writer, KeyScope::Shared, &[]),
        3 => ctx(OWN, UserRole::Admin, KeyScope::Shared, &[]),
        5 => ctx(OWN, UserRole::Reader, KeyScope::Private, &[]),
        6 => ctx(OWN, UserRole::Admin, KeyScope::Private, &[]),
        _ => AuthContext::single_stream(
            DEFAULT_STREAM_ID,
            UserRole::Admin,
            KeyScope::Shared,
            None,
            true,
        ),
    }
}

/// Expected answer of one route for one caller.
#[derive(Clone, Copy, Debug)]
pub(in crate::tests) enum R {
    /// Served with this status.
    Ok(u16),
    /// Refused with this status (and this message, when not empty); no
    /// stored row changes.
    No(u16, &'static str),
    /// Not sent, for the reason given.
    Skip(&'static str),
}

const WRITE: &str = "Read-only access";
const DELETE: &str = "requires Admin";
const ADMIN: &str = "";

pub(in crate::tests) struct RoleCase {
    route: &'static str,
    uri: String,
    body: Option<Value>,
    pub(in crate::tests) expect: [R; N],
}

fn rc(route: &'static str, uri: &str, body: Option<Value>, expect: [R; N]) -> RoleCase {
    RoleCase {
        route,
        uri: uri.to_string(),
        body,
        expect,
    }
}

/// Admin-only for every caller without the admin flag; `admin` for the
/// admin.
fn admin_only(admin: R) -> [R; N] {
    let no = R::No(403, ADMIN);
    [no, no, no, no, admin, no, no]
}

const PUBLIC: [R; N] = [R::Skip("public route"); N];
const JOB: R = R::Skip("process-wide background job; admin status pinned elsewhere");

/// One entry per line of `snapshots/default_routes.txt`, in the order they
/// are sent: the destructive ones last, each on its own chunk.
// §complexity carve-out: declarative table, CC=1
pub(in crate::tests) fn role_cases() -> Vec<RoleCase> {
    use R::{No, Ok};
    let all = |s| [Ok(s); N];
    // A shared-scope Reader may not write.
    let write = |s| [Ok(s), No(403, WRITE), Ok(s), Ok(s), Ok(s), Ok(s), Ok(s)];
    // A shared-scope key needs the Admin role.
    let admin_role = |s| {
        let no = No(403, DELETE);
        [Ok(s), no, no, Ok(s), Ok(s), Ok(s), Ok(s)]
    };
    let o = OWN;
    let id = OWN_ID;
    vec![
        rc(
            "GET /.well-known/oauth-authorization-server",
            "",
            None,
            PUBLIC,
        ),
        rc(
            "GET /.well-known/oauth-protected-resource",
            "",
            None,
            PUBLIC,
        ),
        rc("GET /health", "", None, PUBLIC),
        rc("GET /oauth/authorize", "", None, PUBLIC),
        rc("POST /oauth/authorize", "", None, PUBLIC),
        rc("POST /oauth/register", "", None, PUBLIC),
        rc("POST /oauth/token", "", None, PUBLIC),
        // Admin only: refused for every caller without the admin flag.
        rc(
            "GET /admin/streams/stats",
            "/admin/streams/stats",
            None,
            admin_only(Ok(200)),
        ),
        rc("GET /admin/ui", "/admin/ui", None, admin_only(Ok(200))),
        rc(
            "GET /admin/workers/status",
            "/admin/workers/status",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "GET /v1/admin/backfill/encrypt-at-rest/status",
            "/v1/admin/backfill/encrypt-at-rest/status",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "GET /v1/admin/bench/history",
            "/v1/admin/bench/history",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "GET /v1/admin/stream-stats",
            &format!("/v1/admin/stream-stats?stream={o}"),
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "GET /v1/advisory/effectiveness",
            "/v1/advisory/effectiveness",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "GET /v1/dream/schedule",
            "/v1/dream/schedule",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "GET /v1/encryption/status",
            "/v1/encryption/status",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "GET /v1/generate-memory-md",
            &format!("/v1/generate-memory-md?stream={o}"),
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "GET /v1/graph/stats",
            "/v1/graph/stats",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "GET /v1/health/index-sync",
            "/v1/health/index-sync",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "GET /v1/namespaces",
            "/v1/namespaces",
            None,
            admin_only(Ok(200)),
        ),
        rc("GET /v1/status", "/v1/status", None, admin_only(Ok(200))),
        rc(
            "POST /admin/workers/pause",
            "/admin/workers/pause",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "POST /admin/workers/resume",
            "/admin/workers/resume",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "POST /admin/workers/{name}/pause",
            "/admin/workers/consolidation/pause",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "POST /admin/workers/{name}/resume",
            "/admin/workers/consolidation/resume",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "POST /v1/admin/backfill/content-type",
            "/v1/admin/backfill/content-type",
            Some(json!({"dry_run": true})),
            admin_only(Ok(200)),
        ),
        // Admin 400: the sample snapshot token is not a valid one.
        rc(
            "POST /v1/admin/backfill/encrypt-at-rest",
            "/v1/admin/backfill/encrypt-at-rest",
            Some(json!({"snapshot_token": "snap-x"})),
            admin_only(Ok(400)),
        ),
        rc(
            "POST /v1/admin/bench/run",
            "/v1/admin/bench/run",
            None,
            admin_only(R::Skip("spawns a benchmark subprocess")),
        ),
        rc(
            "POST /v1/admin/rekey-name-index",
            "/v1/admin/rekey-name-index",
            None,
            admin_only(Ok(200)),
        ),
        // Admin 400: the repair needs at-rest encryption, off in the fixture.
        rc(
            "POST /v1/admin/repair/graph-entity-streams",
            "/v1/admin/repair/graph-entity-streams",
            None,
            admin_only(Ok(400)),
        ),
        rc(
            "POST /v1/advisory/adjust-weights",
            "/v1/advisory/adjust-weights",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "POST /v1/advisory/outcome",
            "/v1/advisory/outcome",
            Some(json!({"advisory_id": "adv-x", "followed": true})),
            admin_only(Ok(200)),
        ),
        rc(
            "POST /v1/associations/consumed",
            "/v1/associations/consumed",
            Some(json!({"chunk_id": id, "mechanism": "m"})),
            admin_only(Ok(200)),
        ),
        rc(
            "POST /v1/backfill-event-dates",
            "/v1/backfill-event-dates",
            Some(json!({"dry_run": true})),
            admin_only(Ok(200)),
        ),
        rc(
            "POST /v1/build-graph",
            "/v1/build-graph",
            None,
            admin_only(JOB),
        ),
        // Admin 409: dreaming is off in the fixture.
        rc(
            "POST /v1/dream/schedule/run",
            "/v1/dream/schedule/run",
            None,
            admin_only(Ok(409)),
        ),
        rc(
            "POST /v1/embed-missing",
            "/v1/embed-missing",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "POST /v1/extract-entities",
            "/v1/extract-entities",
            None,
            admin_only(JOB),
        ),
        rc(
            "POST /v1/re-embed-all",
            "/v1/re-embed-all",
            None,
            admin_only(JOB),
        ),
        rc(
            "POST /v1/rebuild-tantivy",
            "/v1/rebuild-tantivy",
            None,
            admin_only(JOB),
        ),
        // Admin 400: knowledge extraction is off in the fixture.
        rc(
            "POST /v1/reprocess-legacy",
            "/v1/reprocess-legacy",
            Some(json!({"dry_run": true})),
            admin_only(Ok(400)),
        ),
        rc(
            "POST /v1/reset-backfill",
            "/v1/reset-backfill",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "POST /v1/reset-importance",
            "/v1/reset-importance",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "POST /v1/retag-all",
            "/v1/retag-all",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "POST /v1/score-all",
            "/v1/score-all",
            None,
            admin_only(Ok(200)),
        ),
        rc(
            "PUT /v1/dream/schedule",
            "/v1/dream/schedule",
            Some(json!({"enabled": true, "interval_secs": 3600})),
            admin_only(Ok(200)),
        ),
        // Reads on the caller's own stream: no role rule. (`scope=private`:
        // none of the callers has a per-user private stream, so 404.)
        rc(
            "GET /api/dashboard/memory",
            "/api/dashboard/memory?scope=private",
            None,
            all(404),
        ),
        rc(
            "GET /api/memories/{id}",
            &format!("/api/memories/{id}"),
            None,
            all(200),
        ),
        rc("GET /v1/advisory", "/v1/advisory", None, all(200)),
        // The admin's stream is the default one, so the own chunk is not in it.
        rc(
            "GET /v1/co_occur",
            &format!("/v1/co_occur?chunk_id={id}"),
            None,
            [
                Ok(200),
                Ok(200),
                Ok(200),
                Ok(200),
                Ok(404),
                Ok(200),
                Ok(200),
            ],
        ),
        rc(
            "GET /v1/dream/discoveries",
            "/v1/dream/discoveries",
            None,
            all(200),
        ),
        // 400 for everyone: the sample entity is not in the graph.
        rc(
            "GET /v1/graph/entity/{name}",
            "/v1/graph/entity/alpha",
            None,
            all(400),
        ),
        rc(
            "GET /v1/memory-chain/{id}",
            &format!("/v1/memory-chain/{id}"),
            None,
            all(200),
        ),
        rc(
            "GET /v1/my/stream-stats",
            "/v1/my/stream-stats",
            None,
            all(200),
        ),
        rc("GET /v1/stats", "/v1/stats", None, all(200)),
        rc(
            "GET /v1/stats/stream/{id}",
            &format!("/v1/stats/stream/{o}"),
            None,
            all(200),
        ),
        rc(
            "GET /v1/stats/stream/{id}/profile",
            &format!("/v1/stats/stream/{o}/profile"),
            None,
            all(200),
        ),
        rc("GET /v1/stats/summary", "/v1/stats/summary", None, all(200)),
        rc(
            "GET /v1/stats/trends",
            "/v1/stats/trends?metric=hit_rate",
            None,
            all(200),
        ),
        rc("GET /v1/whoami", "/v1/whoami", None, all(200)),
        rc(
            "POST /v1/search",
            "/v1/search",
            Some(json!({"query": QUERY})),
            all(200),
        ),
        rc(
            "POST /v1/context-pack",
            "/v1/context-pack",
            Some(json!({"query": QUERY})),
            all(200),
        ),
        rc(
            "POST /v1/ambient",
            "/v1/ambient",
            Some(json!({"user_id": "u", "scope": o, "hint": QUERY})),
            all(200),
        ),
        rc(
            "POST /mcp",
            "/mcp",
            Some(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})),
            all(200),
        ),
        rc("DELETE /mcp", "/mcp", None, all(200)),
        // Writes the role model leaves open (usage bookkeeping, ratings,
        // derived associations): no rule on main, none in MCP for
        // `memory_feedback`; listed as undecided in the change's notes.
        rc(
            "POST /v1/stats/feedback",
            "/v1/stats/feedback",
            Some(json!({"chunk_id": id, "useful": true})),
            all(200),
        ),
        rc(
            "POST /v1/feedback",
            "/v1/feedback",
            Some(
                json!({"model_version": "m", "prompt_version": "p", "ratings": [{"chunk_id": id, "usefulness": 3, "harmful": false, "justification": "j"}]}),
            ),
            all(200),
        ),
        rc(
            "POST /v1/dream/trigger",
            "/v1/dream/trigger",
            None,
            all(200),
        ),
        // Writes: the rule of `/v1/store`.
        rc(
            "POST /v1/store",
            "/v1/store",
            Some(json!({"content": "role write", "stream": o})),
            write(200),
        ),
        rc(
            "POST /v1/boost",
            "/v1/boost",
            Some(json!({"id": id})),
            write(200),
        ),
        rc(
            "POST /v1/tag-tier",
            "/v1/tag-tier",
            Some(json!({"id": id, "tier": "core"})),
            write(200),
        ),
        rc(
            "PUT /api/memories/{id}",
            &format!("/api/memories/{id}"),
            Some(json!({"content": "edited by role test"})),
            write(200),
        ),
        // As MCP `memory_associate`; past the rule, the fixture has no
        // embedder (500).
        rc(
            "POST /v1/associate",
            "/v1/associate",
            Some(json!({"query": QUERY})),
            write(500),
        ),
        // As MCP `memory_dream`; past the rule, dreaming is off (400).
        rc(
            "POST /v1/dream",
            "/v1/dream",
            Some(json!({"stream": o})),
            admin_role(400),
        ),
        // Deletes: last, each on its own chunk; the namespace purges empty
        // the caller's stream (the second finds nothing left).
        rc(
            "POST /v1/delete",
            "/v1/delete",
            Some(json!({"id": "role-del"})),
            admin_role(200),
        ),
        rc(
            "DELETE /api/memories/{id}",
            "/api/memories/role-apidel",
            None,
            admin_role(200),
        ),
        rc(
            "POST /v1/purge/{id}",
            "/v1/purge/role-purge",
            None,
            admin_role(200),
        ),
        rc(
            "POST /v1/purge-namespace",
            "/v1/purge-namespace",
            Some(json!({"stream": o, "confirmed": true})),
            admin_role(200),
        ),
        rc(
            "POST /api/namespace/{ns}/purge",
            "/api/namespace/own/purge",
            Some(json!({"confirm": true})),
            admin_role(200),
        ),
    ]
}

/// Every row of the default column family (not only chunk rows), to show a
/// refused request changed nothing.
pub(in crate::tests) fn stored_rows(state: &AppState) -> Vec<(Vec<u8>, Vec<u8>)> {
    state
        .store
        .prefix_scan(b"")
        .map(|(k, v)| (k.to_vec(), v.to_vec()))
        .collect()
}

/// The fixture of [`app_for`] for caller `i`, plus one own chunk per
/// destructive route.
pub(in crate::tests) async fn roles_app(i: usize) -> (axum::Router, Arc<AppState>) {
    let (app, _, state) = app_for(caller(i)).await;
    for id in ["role-del", "role-apidel", "role-purge"] {
        state
            .store
            .store_chunk(&bf_chunk(id, OWN, "role target"))
            .expect("seed role target");
    }
    (app, state)
}

pub(in crate::tests) async fn check_role_case(
    app: &axum::Router,
    state: &AppState,
    c: &RoleCase,
    who: &str,
    expect: R,
) -> Option<String> {
    if let R::Skip(reason) = expect {
        assert!(
            !reason.is_empty(),
            "{}: a skipped request needs a reason",
            c.route
        );
        return None;
    }
    let before = stored_rows(state);
    let (status, text) = send(app.clone(), request(c.route, &c.uri, c.body.as_ref(), None)).await;
    let text = String::from_utf8_lossy(&text);
    let label = format!("{} [{who}]", c.route);
    match expect {
        R::Ok(code) if status.as_u16() == code => None,
        R::No(code, msg) if status.as_u16() == code && text.contains(msg) => (before
            != stored_rows(state))
        .then(|| format!("{label}: refused but stored rows changed")),
        R::Skip(_) => None,
        _ => Some(format!("{label}: expected {expect:?}, got {status} {text}")),
    }
}

#[tokio::test]
async fn every_route_has_a_decision_for_every_caller() {
    let snapshot: std::collections::BTreeSet<&str> = ROUTES_SNAPSHOT.lines().collect();
    let cases = role_cases();
    let decided: std::collections::BTreeSet<&str> = cases.iter().map(|c| c.route).collect();
    assert_eq!(decided.len(), cases.len(), "duplicate role decision");
    let missing: Vec<_> = snapshot.difference(&decided).collect();
    let stale: Vec<_> = decided.difference(&snapshot).collect();
    assert!(
        missing.is_empty() && stale.is_empty(),
        "routes without a role decision: {missing:?}; decisions for unknown routes: {stale:?}"
    );
}

#[tokio::test]
async fn shared_scope_roles_on_every_route() {
    let mut failures = Vec::new();
    for (i, who) in CALLERS.iter().enumerate() {
        let (app, state) = roles_app(i).await;
        for c in role_cases() {
            if let Some(f) = check_role_case(&app, &state, &c, who, c.expect[i]).await {
                failures.push(f);
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ── MCP outcomes ─────────────────────────────────────────────────────────

/// Expected outcome of one MCP tool call.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::tests) enum T {
    /// A JSON-RPC result that is not an error (and not a rejected rating).
    Allowed,
    /// Past the role gate, the tool does not do its work for a reason
    /// unrelated to authorization (a model, embedder or worker the fixture
    /// lacks); the answer's text starts with this, error or not.
    AllowedButFails(&'static str),
    /// Refused by a check other than the role gate; the error's text starts
    /// with this.
    Denied(&'static str),
    /// Refused by the dispatcher's role gate (`gate_tool`).
    Refused,
}

/// Text of the dispatcher's role-gate refusals.
const GATE_TEXTS: [&str; 2] = ["Read-only access", "Admin-only on shared scope"];

/// Whether a `tools/call` response matches `want`; `Err` says why not.
pub(in crate::tests) fn check_tool(body: &Value, want: T) -> Result<(), String> {
    if body.get("error").is_some() {
        return Err(format!("JSON-RPC error {body}"));
    }
    let result = body
        .get("result")
        .ok_or_else(|| format!("no result {body}"))?;
    let is_error = result["isError"] == json!(true);
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    let gated = is_error && GATE_TEXTS.iter().any(|g| text.starts_with(g));
    let ok = match want {
        T::Allowed => !is_error && !text.contains("\"accepted\": 0"),
        T::AllowedButFails(reason) => !gated && text.starts_with(reason),
        T::Denied(reason) => is_error && !gated && text.starts_with(reason),
        T::Refused => gated,
    };
    if ok {
        Ok(())
    } else {
        Err(format!("expected {want:?}, got {body}"))
    }
}

pub(in crate::tests) async fn mcp_post(
    app: &axum::Router,
    body: Value,
    session: Option<&str>,
) -> (Value, Option<String>) {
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
    let sid = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.expect("body");
    (serde_json::from_slice(&bytes).expect("json body"), sid)
}

// Every MCP tool for every caller.
#[path = "route_authority_roles_mcp_tests.rs"]
pub(in crate::tests) mod tools;

// Callers with memberships of mixed scope or role, and `memory_profile`
// with `refresh`.
#[path = "route_authority_memberships_tests.rs"]
pub(in crate::tests) mod memberships;
