//! Authority checks of the protected surface, driven by a caller that is not
//! an admin.
//!
//! The stock server gives every authenticated request an admin context, so a
//! handler that checks nothing beyond "a context exists" is safe only as long
//! as every caller is an admin. These tests mount the protected route table
//! with a non-admin context (one stream, `Writer`, private key, no admin flag)
//! attached directly. The routes are mounted WITHOUT the auth and rate-limit
//! layers, because the bearer middleware would replace the attached context
//! with an admin one.
//!
//! What they cover:
//!
//! * every `METHOD /path` line of the route snapshot needs a decision in
//!   [`route_cases`]; a new route without one fails the test;
//! * a request that names another stream, a chunk stored in another stream or
//!   the shared stream (the caller has no membership on it) is refused: 403,
//!   or the status and message the handler already used; only the
//!   [`Expect::Allowed`] entries may succeed, with a pinned status;
//! * no response carries the content of a foreign or shared chunk. Those
//!   chunks are stored through `/v1/store`, so they are in the BM25 index and
//!   a retrieval path without its guard would return them;
//! * scope variants (`shared`, `all`, `private`) and own-stream retrieval
//!   ([`variant_cases`]), the ambient response cache, shared-scope roles, and
//!   a caller that does hold a membership on the shared stream;
//! * every tool of `tools/list`, with a foreign stream and a foreign chunk id.
//!
//! What they do not cover: the 8 public routes (`/health`, OAuth) are recorded
//! with a decision but not sent; routes behind the `evaluation` feature are
//! not mounted in the default build; the fixture has no embedder, so vector
//! retrieval is not exercised (the content checks rely on the BM25 index, and
//! routes that only retrieve by vector are covered by their explicit
//! foreign-stream refusal instead). The admin path is pinned by
//! [`admin_statuses_unchanged_on_guarded_routes`].
//!
//! Included from `src/tests/mod.rs` via `#[path]`, so `super::*` is that
//! module (`make_test_app_cfg`, `test_config`, `bf_chunk`, the http imports).

use super::*;
use crate::auth::{AuthContext, KeyScope, StreamMembership};
use loomem_core::storage::{UserRole, DEFAULT_STREAM_ID};
use serde_json::{json, Value};

const ROUTES_SNAPSHOT: &str = include_str!("snapshots/default_routes.txt");

/// The caller's own stream and a stream it has no membership on.
pub(super) const OWN: &str = "__user_owner_a__";
const FOREIGN: &str = "__user_other_b__";
pub(super) const OWN_ID: &str = "authz-own-chunk";
const FOREIGN_ID: &str = "authz-foreign-chunk";
/// Content of the foreign chunks; must never appear in a response.
const FOREIGN_MARKER: &str = "foreign-marker-q7z3";
/// Content of a chunk in the shared (default) stream, on which the caller
/// has no membership; must never appear in a response either.
const SHARED_MARKER: &str = "shared-marker-k4p9";
/// A word every retrievable chunk contains, used as the query.
const QUERY: &str = "zebracommon";

/// What a non-admin caller gets from a route.
#[derive(Clone, Copy, Debug)]
pub(super) enum Expect {
    /// Refused with 403 Forbidden.
    Forbidden,
    /// Refused with the status and message this handler already used for a
    /// foreign stream or chunk before the explicit checks were added.
    Refused(u16, &'static str),
    /// May succeed for a non-admin caller, with this status: the route only
    /// reads or writes the caller's own stream (the reason says why).
    Allowed(u16, &'static str),
    /// Mounted outside the protected router: public by design.
    Public(&'static str),
}

pub(super) struct Case {
    pub(super) route: &'static str,
    pub(super) uri: String,
    pub(super) body: Option<Value>,
    pub(super) expect: Expect,
}

fn case(route: &'static str, uri: &str, body: Option<Value>, expect: Expect) -> Case {
    Case {
        route,
        uri: uri.to_string(),
        body,
        expect,
    }
}

/// One decision per line of `snapshots/default_routes.txt`. Requests name
/// the foreign stream or the foreign chunk wherever the route takes one.
pub(super) fn route_cases() -> Vec<Case> {
    use Expect::{Allowed, Forbidden, Public, Refused};
    let f = FOREIGN;
    let fid = FOREIGN_ID;
    vec![
        case("DELETE /api/memories/{id}", &format!("/api/memories/{fid}"), None, Forbidden),
        case("DELETE /mcp", "/mcp", None, Allowed(200, "ends an MCP session by id; session ids carry no authority, the stream comes from the caller's context")),
        case("GET /.well-known/oauth-authorization-server", "", None, Public("OAuth metadata")),
        case("GET /.well-known/oauth-protected-resource", "", None, Public("OAuth metadata")),
        case("GET /admin/streams/stats", "/admin/streams/stats", None, Forbidden),
        case("GET /admin/ui", "/admin/ui", None, Forbidden),
        case("GET /admin/workers/status", "/admin/workers/status", None, Forbidden),
        // Default scope is shared; the caller has no membership on it.
        case("GET /api/dashboard/memory", "/api/dashboard/memory", None, Forbidden),
        case("GET /api/memories/{id}", &format!("/api/memories/{fid}"), None, Forbidden),
        case("GET /health", "", None, Public("liveness probe")),
        case("GET /oauth/authorize", "", None, Public("OAuth flow")),
        case("GET /v1/admin/backfill/encrypt-at-rest/status", "/v1/admin/backfill/encrypt-at-rest/status", None, Forbidden),
        case("GET /v1/admin/bench/history", "/v1/admin/bench/history", None, Forbidden),
        case("GET /v1/admin/stream-stats", &format!("/v1/admin/stream-stats?stream={f}"), None, Forbidden),
        case("GET /v1/advisory", &format!("/v1/advisory?stream_id={f}"), None, Refused(400, "Access denied: can only view own stream advisories")),
        case("GET /v1/advisory/effectiveness", "/v1/advisory/effectiveness", None, Forbidden),
        case("GET /v1/co_occur", &format!("/v1/co_occur?chunk_id={fid}"), None, Refused(404, "not found")),
        case("GET /v1/dream/discoveries", &format!("/v1/dream/discoveries?stream_id={f}"), None, Refused(400, "Access denied: can only view own stream dream discoveries")),
        case("GET /v1/dream/schedule", "/v1/dream/schedule", None, Forbidden),
        case("GET /v1/encryption/status", "/v1/encryption/status", None, Forbidden),
        case("GET /v1/generate-memory-md", &format!("/v1/generate-memory-md?stream={f}"), None, Forbidden),
        case("GET /v1/graph/entity/{name}", &format!("/v1/graph/entity/alpha?stream={f}"), None, Forbidden),
        case("GET /v1/graph/stats", "/v1/graph/stats", None, Forbidden),
        case("GET /v1/health/index-sync", "/v1/health/index-sync", None, Forbidden),
        case("GET /v1/memory-chain/{id}", &format!("/v1/memory-chain/{fid}"), None, Forbidden),
        case("GET /v1/my/stream-stats", "/v1/my/stream-stats", None, Allowed(200, "statistics of the caller's own stream (see notes: some counters are instance-wide)")),
        case("GET /v1/namespaces", "/v1/namespaces", None, Forbidden),
        case("GET /v1/stats", "/v1/stats", None, Allowed(200, "metrics of the caller's own stream only")),
        case("GET /v1/stats/stream/{id}", &format!("/v1/stats/stream/{f}"), None, Refused(400, "Access denied: can only view own stream stats")),
        case("GET /v1/stats/stream/{id}/profile", &format!("/v1/stats/stream/{f}/profile"), None, Refused(400, "Access denied: can only view own stream profile")),
        case("GET /v1/stats/summary", "/v1/stats/summary", None, Allowed(200, "metrics of the caller's own stream only")),
        case("GET /v1/stats/trends", "/v1/stats/trends?metric=hit_rate", None, Allowed(200, "metrics of the caller's own stream only")),
        case("GET /v1/status", "/v1/status", None, Forbidden),
        case("GET /v1/whoami", "/v1/whoami", None, Allowed(200, "describes the caller's own context")),
        case("POST /admin/workers/pause", "/admin/workers/pause", None, Forbidden),
        case("POST /admin/workers/resume", "/admin/workers/resume", None, Forbidden),
        case("POST /admin/workers/{name}/pause", "/admin/workers/consolidation/pause", None, Forbidden),
        case("POST /admin/workers/{name}/resume", "/admin/workers/consolidation/resume", None, Forbidden),
        case("POST /api/namespace/{ns}/purge", "/api/namespace/foreign/purge", Some(json!({"confirm": false})), Refused(400, "Access denied: cannot purge this namespace")),
        case("POST /mcp", "/mcp", Some(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})), Allowed(200, "each tool call is checked by the dispatcher; see mcp_tools_refuse_foreign_streams_and_ids")),
        case("POST /oauth/authorize", "", None, Public("OAuth flow")),
        case("POST /oauth/register", "", None, Public("OAuth flow")),
        case("POST /oauth/token", "", None, Public("OAuth flow")),
        case("POST /v1/admin/backfill/content-type", "/v1/admin/backfill/content-type", Some(json!({"dry_run": true})), Forbidden),
        case("POST /v1/admin/backfill/encrypt-at-rest", "/v1/admin/backfill/encrypt-at-rest", Some(json!({"snapshot_token": "snap-x"})), Forbidden),
        case("POST /v1/admin/bench/run", "/v1/admin/bench/run", None, Forbidden),
        case("POST /v1/admin/rekey-name-index", "/v1/admin/rekey-name-index", None, Forbidden),
        case("POST /v1/admin/repair/graph-entity-streams", "/v1/admin/repair/graph-entity-streams", None, Forbidden),
        case("POST /v1/advisory/adjust-weights", "/v1/advisory/adjust-weights", None, Forbidden),
        case("POST /v1/advisory/outcome", "/v1/advisory/outcome", Some(json!({"advisory_id": "adv-x", "followed": true})), Forbidden),
        case("POST /v1/ambient", "/v1/ambient", Some(json!({"user_id": "u", "scope": format!("private:{f}")})), Forbidden),
        case("POST /v1/associate", "/v1/associate", Some(json!({"query": "q", "stream_id": f})), Forbidden),
        case("POST /v1/associations/consumed", "/v1/associations/consumed", Some(json!({"chunk_id": fid, "mechanism": "m"})), Forbidden),
        case("POST /v1/backfill-event-dates", "/v1/backfill-event-dates", Some(json!({"dry_run": true})), Forbidden),
        case("POST /v1/boost", "/v1/boost", Some(json!({"id": fid})), Forbidden),
        case("POST /v1/build-graph", "/v1/build-graph", None, Forbidden),
        case("POST /v1/context-pack", "/v1/context-pack", Some(json!({"query": QUERY, "stream": f})), Forbidden),
        case("POST /v1/delete", "/v1/delete", Some(json!({"id": fid})), Refused(400, "Access denied: chunk belongs to another stream")),
        case("POST /v1/dream", "/v1/dream", Some(json!({"stream": f})), Forbidden),
        case("POST /v1/dream/schedule/run", "/v1/dream/schedule/run", None, Forbidden),
        case("POST /v1/dream/trigger", "/v1/dream/trigger", None, Allowed(200, "runs discovery on the caller's own stream only")),
        case("POST /v1/embed-missing", "/v1/embed-missing", None, Forbidden),
        case("POST /v1/extract-entities", "/v1/extract-entities", None, Forbidden),
        case("POST /v1/feedback", "/v1/feedback", Some(json!({"model_version": "m", "prompt_version": "p", "ratings": [{"chunk_id": fid, "usefulness": 3, "harmful": false, "justification": "j"}]})), Refused(400, "all ratings rejected")),
        case("POST /v1/purge-namespace", "/v1/purge-namespace", Some(json!({"stream": f, "dry_run": true})), Refused(400, "Access denied: cannot purge this stream")),
        case("POST /v1/purge/{id}", &format!("/v1/purge/{fid}"), None, Refused(400, "Access denied: chunk belongs to another stream")),
        case("POST /v1/re-embed-all", "/v1/re-embed-all", None, Forbidden),
        case("POST /v1/rebuild-tantivy", "/v1/rebuild-tantivy", None, Forbidden),
        case("POST /v1/reprocess-legacy", "/v1/reprocess-legacy", Some(json!({"dry_run": true})), Forbidden),
        case("POST /v1/reset-backfill", "/v1/reset-backfill", None, Forbidden),
        case("POST /v1/reset-importance", "/v1/reset-importance", None, Forbidden),
        case("POST /v1/retag-all", "/v1/retag-all", None, Forbidden),
        case("POST /v1/score-all", "/v1/score-all", None, Forbidden),
        case("POST /v1/search", "/v1/search", Some(json!({"query": QUERY, "stream": f})), Refused(400, "Access denied: cannot search this stream")),
        case("POST /v1/stats/feedback", "/v1/stats/feedback", Some(json!({"chunk_id": fid, "useful": true})), Allowed(200, "records the rating under the caller's own stream; the chunk is neither read nor changed")),
        case("POST /v1/store", "/v1/store", Some(json!({"content": "c", "stream": f})), Refused(400, "Access denied: cannot write to this stream")),
        case("POST /v1/tag-tier", "/v1/tag-tier", Some(json!({"id": fid, "tier": "core"})), Forbidden),
        case("PUT /api/memories/{id}", &format!("/api/memories/{fid}"), Some(json!({"content": "x"})), Forbidden),
        case("PUT /v1/dream/schedule", "/v1/dream/schedule", Some(json!({"enabled": true, "interval_secs": 3600})), Forbidden),
    ]
}

/// More requests to routes of [`route_cases`]: scope variants, the stream
/// a route actually retrieves from, and own-stream retrieval over an index
/// that holds foreign and shared chunks.
pub(super) fn variant_cases() -> Vec<Case> {
    use Expect::{Allowed, Forbidden, Refused};
    let f = FOREIGN;
    vec![
        case(
            "GET /api/dashboard/memory",
            "/api/dashboard/memory?scope=shared",
            None,
            Forbidden,
        ),
        case(
            "GET /api/dashboard/memory",
            "/api/dashboard/memory?scope=all",
            None,
            Forbidden,
        ),
        case(
            "GET /api/dashboard/memory",
            "/api/dashboard/memory?scope=private",
            None,
            Refused(404, "no private stream"),
        ),
        case(
            "POST /v1/search",
            "/v1/search",
            Some(json!({"query": QUERY, "scope": "shared"})),
            Forbidden,
        ),
        case(
            "POST /v1/search",
            "/v1/search",
            Some(json!({"query": QUERY, "scope": "all"})),
            Forbidden,
        ),
        case(
            "POST /v1/search",
            "/v1/search",
            Some(json!({"query": QUERY})),
            Allowed(200, "searches the caller's own stream"),
        ),
        case(
            "POST /v1/context-pack",
            "/v1/context-pack",
            Some(json!({"query": QUERY})),
            Allowed(200, "packs the caller's own stream"),
        ),
        // Scope the caller may use, stream it may not: the stream decides.
        case(
            "POST /v1/ambient",
            "/v1/ambient",
            Some(json!({"user_id": "u", "scope": OWN, "stream": f, "hint": QUERY})),
            Forbidden,
        ),
        case(
            "POST /v1/ambient",
            "/v1/ambient",
            Some(json!({"user_id": "u", "scope": OWN, "hint": QUERY})),
            Allowed(200, "keeps only chunks of the caller's memberships"),
        ),
        case(
            "POST /v1/ambient",
            "/v1/ambient",
            Some(json!({"user_id": "u", "scope": "shared:__user_default__", "hint": QUERY})),
            Forbidden,
        ),
    ]
}

fn ctx(stream: &str, role: UserRole, scope: KeyScope, extra: &[&str]) -> AuthContext {
    let mut auth =
        AuthContext::single_stream(stream, role, scope, Some("user-a".to_string()), false);
    for s in extra {
        auth.memberships.push(StreamMembership {
            stream_id: (*s).to_string(),
            role,
            source: scope,
        });
    }
    auth
}

/// The non-admin caller of most tests: own stream, Writer, private key.
pub(super) fn non_admin_ctx() -> AuthContext {
    ctx(OWN, UserRole::Writer, KeyScope::Private, &[])
}

/// One stored retrievable chunk (through the admin router, so it lands in
/// the BM25 index). `user_id` is the caller's stream on purpose: a filter on
/// that free-form tag instead of the chunk's stream would let it through.
async fn store_retrievable(admin: &axum::Router, stream: &str, content: &str) {
    let body = json!({"content": format!("{content} {QUERY}"), "stream": stream, "user_id": OWN});
    let (status, text) = send(
        admin.clone(),
        request(
            "POST /v1/store",
            "/v1/store",
            Some(&body),
            Some("admin-token"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&text));
}

/// The protected routes with `auth` attached and no bearer middleware, the
/// admin router over the same state, and a store holding chunks in the
/// caller's stream, a foreign stream and the shared stream.
pub(super) async fn app_for(auth: AuthContext) -> (axum::Router, axum::Router, Arc<AppState>) {
    let mut config = test_config();
    config.namespaces.insert("own".into(), OWN.into());
    config.namespaces.insert("foreign".into(), FOREIGN.into());
    // On, so that /v1/associate reaches its stream check.
    config.associator.enabled = true;
    // No model key, whatever the environment holds: a route that would call
    // a model (a profile or manifest build, for example) fails fast instead.
    config.llm.api_key = None;
    config.llm.api_key_env = "LOOMEM_TEST_NO_MODEL_KEY".to_string();
    let (admin, state) = make_test_app_cfg(config);
    state
        .store
        .store_chunk(&bf_chunk(OWN_ID, OWN, "own chunk"))
        .expect("seed own chunk");
    state
        .store
        .store_chunk(&bf_chunk(FOREIGN_ID, FOREIGN, FOREIGN_MARKER))
        .expect("seed foreign chunk");
    store_retrievable(&admin, OWN, "own retrievable").await;
    store_retrievable(&admin, FOREIGN, FOREIGN_MARKER).await;
    store_retrievable(&admin, DEFAULT_STREAM_ID, SHARED_MARKER).await;
    let app = crate::server::routes::protected_route_table()
        .layer(axum::Extension(auth))
        .with_state(state.clone());
    (app, admin, state)
}

async fn non_admin_app() -> (axum::Router, Arc<AppState>) {
    let (app, _, state) = app_for(non_admin_ctx()).await;
    (app, state)
}

fn request(route: &str, uri: &str, body: Option<&Value>, token: Option<&str>) -> Request<Body> {
    let method = route.split_once(' ').expect("METHOD /path").0;
    let mut builder = Request::builder()
        .method(Method::from_bytes(method.as_bytes()).expect("method"))
        .uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let body = match body {
        Some(b) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    builder.body(body).expect("request")
}

pub(super) fn foreign_chunk_json(state: &AppState) -> Value {
    let chunk = state
        .store
        .get_chunk(FOREIGN_ID)
        .expect("get foreign chunk")
        .expect("foreign chunk present");
    serde_json::to_value(chunk).expect("chunk json")
}

/// Check one request against its expectation; returns a failure line or
/// `None`.
pub(super) async fn check_case(app: &axum::Router, c: &Case) -> Option<String> {
    let req = request(c.route, &c.uri, c.body.as_ref(), None);
    let (status, body) = send(app.clone(), req).await;
    let text = String::from_utf8_lossy(&body);
    let label = format!("{} {}", c.route, c.uri);
    if text.contains(FOREIGN_MARKER) || text.contains(SHARED_MARKER) {
        return Some(format!(
            "{label}: response carries data of another stream: {text}"
        ));
    }
    let ok = match c.expect {
        Expect::Forbidden => status == StatusCode::FORBIDDEN,
        Expect::Refused(code, message) => status.as_u16() == code && text.contains(message),
        Expect::Allowed(code, _) => status.as_u16() == code,
        Expect::Public(_) => unreachable!("public routes are not sent"),
    };
    (!ok).then(|| format!("{label}: {:?} but got {status} {text}", c.expect))
}

#[tokio::test]
async fn every_route_has_an_authority_decision() {
    let snapshot: std::collections::BTreeSet<&str> = ROUTES_SNAPSHOT.lines().collect();
    let cases = route_cases();
    let decided: std::collections::BTreeSet<&str> = cases.iter().map(|c| c.route).collect();
    assert_eq!(decided.len(), cases.len(), "duplicate decision");
    for c in &cases {
        if let Expect::Allowed(_, reason) | Expect::Public(reason) = c.expect {
            assert!(
                !reason.is_empty(),
                "{}: allowlist entry needs a reason",
                c.route
            );
        }
    }
    let missing: Vec<_> = snapshot.difference(&decided).collect();
    let stale: Vec<_> = decided.difference(&snapshot).collect();
    assert!(
        missing.is_empty() && stale.is_empty(),
        "routes without an authority decision: {missing:?}; decisions for unknown routes: {stale:?}"
    );
    for v in variant_cases() {
        assert!(
            snapshot.contains(v.route),
            "variant of unknown route {}",
            v.route
        );
    }
}

/// The seeded foreign and shared chunks are retrievable: the admin finds
/// them, so the content checks below are not vacuous for BM25 retrieval.
#[tokio::test]
async fn seeded_chunks_are_retrievable_by_an_admin() {
    let (_, admin, _) = app_for(non_admin_ctx()).await;
    for stream in [FOREIGN, DEFAULT_STREAM_ID] {
        let body = json!({"query": QUERY, "stream": stream});
        let (status, text) = send(
            admin.clone(),
            request(
                "POST /v1/search",
                "/v1/search",
                Some(&body),
                Some("admin-token"),
            ),
        )
        .await;
        let text = String::from_utf8_lossy(&text);
        assert_eq!(status, StatusCode::OK, "{text}");
        assert!(
            text.contains(FOREIGN_MARKER) || text.contains(SHARED_MARKER),
            "{stream}: seeded chunk not found by search: {text}"
        );
    }
}

#[tokio::test]
async fn non_admin_context_is_refused_outside_its_stream() {
    let (app, state) = non_admin_app().await;
    let before = foreign_chunk_json(&state);
    let mut failures = Vec::new();
    for c in route_cases().into_iter().chain(variant_cases()) {
        if matches!(c.expect, Expect::Public(_)) {
            continue;
        }
        if let Some(f) = check_case(&app, &c).await {
            failures.push(f);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(
        before,
        foreign_chunk_json(&state),
        "foreign chunk changed by a non-admin caller"
    );
}

/// The ambient response cache is keyed by the request, not the caller: a
/// response an admin seeded must not be served to a non-admin caller.
#[tokio::test]
async fn ambient_cache_is_not_shared_with_a_non_admin_caller() {
    let (app, admin, _) = app_for(non_admin_ctx()).await;
    let body = json!({"user_id": "u", "scope": OWN, "hint": QUERY});
    let (status, text) = send(
        admin.clone(),
        request(
            "POST /v1/ambient",
            "/v1/ambient",
            Some(&body),
            Some("admin-token"),
        ),
    )
    .await;
    let text = String::from_utf8_lossy(&text);
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(
        text.contains(FOREIGN_MARKER),
        "the admin response must hold the foreign chunk for this test to mean anything: {text}"
    );
    let (status, text) = send(
        app,
        request("POST /v1/ambient", "/v1/ambient", Some(&body), None),
    )
    .await;
    let text = String::from_utf8_lossy(&text);
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(
        !text.contains(FOREIGN_MARKER) && !text.contains(SHARED_MARKER),
        "non-admin caller got the admin's cached response: {text}"
    );
}

/// A non-admin request never seeds the ambient cache: an admin sending the
/// same request afterwards gets its own, unfiltered answer, not the
/// membership-filtered one the non-admin computed.
#[tokio::test]
async fn ambient_cache_is_not_seeded_by_a_non_admin_caller() {
    let (app, admin, _) = app_for(non_admin_ctx()).await;
    let body = json!({"user_id": "u", "scope": OWN, "hint": QUERY});
    let (status, text) = send(
        app,
        request("POST /v1/ambient", "/v1/ambient", Some(&body), None),
    )
    .await;
    let text = String::from_utf8_lossy(&text);
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(!text.contains(FOREIGN_MARKER), "{text}");
    let (status, text) = send(
        admin,
        request(
            "POST /v1/ambient",
            "/v1/ambient",
            Some(&body),
            Some("admin-token"),
        ),
    )
    .await;
    let text = String::from_utf8_lossy(&text);
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(
        text.contains(FOREIGN_MARKER),
        "admin was served what the non-admin request left in the cache: {text}"
    );
}

/// A caller that does hold a membership on the shared stream is served it.
#[tokio::test]
async fn shared_member_is_served_the_shared_stream() {
    let member = ctx(
        OWN,
        UserRole::Writer,
        KeyScope::Private,
        &[DEFAULT_STREAM_ID],
    );
    let (app, _, _) = app_for(member).await;
    let cases = [
        ("GET /api/dashboard/memory", "/api/dashboard/memory", None),
        (
            "GET /api/dashboard/memory",
            "/api/dashboard/memory?scope=shared",
            None,
        ),
        (
            "POST /v1/search",
            "/v1/search",
            Some(json!({"query": QUERY, "scope": "shared"})),
        ),
    ];
    for (route, uri, body) in cases {
        let (status, text) = send(app.clone(), request(route, uri, body.as_ref(), None)).await;
        let text = String::from_utf8_lossy(&text);
        assert_eq!(status, StatusCode::OK, "{uri}: {text}");
        assert!(
            text.contains(SHARED_MARKER),
            "{uri}: shared chunk missing: {text}"
        );
        assert!(
            !text.contains(FOREIGN_MARKER),
            "{uri}: foreign chunk returned: {text}"
        );
    }
}

/// Shared-scope keys follow the role rules of `/v1/store` and MCP: a Reader
/// may not boost or tag, a Writer may not dream.
#[tokio::test]
async fn shared_scope_roles_are_enforced() {
    let reader = ctx(OWN, UserRole::Reader, KeyScope::Shared, &[]);
    let (app, _, _) = app_for(reader).await;
    for (route, uri, body) in [
        ("POST /v1/boost", "/v1/boost", json!({"id": OWN_ID})),
        (
            "POST /v1/tag-tier",
            "/v1/tag-tier",
            json!({"id": OWN_ID, "tier": "core"}),
        ),
    ] {
        let (status, text) = send(app.clone(), request(route, uri, Some(&body), None)).await;
        let text = String::from_utf8_lossy(&text);
        assert_eq!(status, StatusCode::FORBIDDEN, "{route}: {text}");
        assert!(text.contains("Read-only access"), "{route}: {text}");
    }
    let writer = ctx(OWN, UserRole::Writer, KeyScope::Shared, &[]);
    let (app, _, _) = app_for(writer).await;
    let (status, _) = send(
        app.clone(),
        request(
            "POST /v1/boost",
            "/v1/boost",
            Some(&json!({"id": OWN_ID})),
            None,
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a shared-scope Writer may boost its own chunk"
    );
    let (status, text) = send(
        app,
        request(
            "POST /v1/dream",
            "/v1/dream",
            Some(&json!({"stream": OWN})),
            None,
        ),
    )
    .await;
    let text = String::from_utf8_lossy(&text);
    assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
    assert!(
        text.contains("shared scope: dream requires Admin"),
        "{text}"
    );
}

/// A malformed stream id stays an input error (400), not an authority one.
#[tokio::test]
async fn malformed_stream_is_a_bad_request() {
    let (app, _) = non_admin_app().await;
    let (status, _) = send(
        app,
        request(
            "POST /v1/dream",
            "/v1/dream",
            Some(&json!({"stream": "bad:id"})),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// The routes that now check authority still serve the caller's own data.
#[tokio::test]
async fn non_admin_context_keeps_access_to_its_own_stream() {
    let (app, state) = non_admin_app().await;
    let cases = [
        ("POST /v1/boost", "/v1/boost", json!({"id": OWN_ID}), 200),
        (
            "POST /v1/tag-tier",
            "/v1/tag-tier",
            json!({"id": OWN_ID, "tier": "core"}),
            200,
        ),
        // The dream worker is off in the fixture: past the stream check, the
        // handler answers with its own 400.
        ("POST /v1/dream", "/v1/dream", json!({"stream": OWN}), 400),
        // Ambient over the caller's own stream: served.
        (
            "POST /v1/ambient",
            "/v1/ambient",
            json!({"user_id": "u", "scope": OWN, "stream": OWN, "hint": QUERY}),
            200,
        ),
    ];
    for (route, uri, body, expected) in cases {
        let (status, text) = send(app.clone(), request(route, uri, Some(&body), None)).await;
        assert_eq!(
            status.as_u16(),
            expected,
            "{route}: {}",
            String::from_utf8_lossy(&text)
        );
    }
    let own = state
        .store
        .get_chunk(OWN_ID)
        .expect("get own chunk")
        .expect("own chunk present");
    assert_eq!(own.importance, Some(1.5), "boost reached the own chunk");
}

/// Statuses the admin caller (the fixture's bearer token) gets from the
/// routes that gained a check. Recorded on the revision before the checks
/// were added; the stock server's answers must not change.
const ADMIN_STATUSES: &[(&str, &str, &str, u16)] = &[
    ("GET /v1/status", "/v1/status", "", 200),
    ("POST /v1/retag-all", "/v1/retag-all", "", 200),
    ("POST /v1/embed-missing", "/v1/embed-missing", "", 200),
    ("POST /v1/boost", "/v1/boost", r#"{"id":"missing-id"}"#, 200),
    ("POST /v1/score-all", "/v1/score-all", "", 200),
    ("GET /v1/namespaces", "/v1/namespaces", "", 200),
    (
        "GET /v1/generate-memory-md",
        "/v1/generate-memory-md?stream=__user_owner_a__",
        "",
        200,
    ),
    ("POST /v1/build-graph", "/v1/build-graph", "", 202),
    ("POST /v1/extract-entities", "/v1/extract-entities", "", 202),
    ("POST /v1/re-embed-all", "/v1/re-embed-all", "", 202),
    ("POST /v1/rebuild-tantivy", "/v1/rebuild-tantivy", "", 202),
    (
        "GET /v1/health/index-sync",
        "/v1/health/index-sync",
        "",
        200,
    ),
    ("POST /v1/reset-backfill", "/v1/reset-backfill", "", 200),
    ("POST /v1/reset-importance", "/v1/reset-importance", "", 200),
    (
        "POST /v1/tag-tier",
        "/v1/tag-tier",
        r#"{"id":"missing-id","tier":"core"}"#,
        400,
    ),
    ("GET /v1/graph/stats", "/v1/graph/stats", "", 200),
    (
        "POST /v1/reprocess-legacy",
        "/v1/reprocess-legacy",
        r#"{"dry_run":true}"#,
        400,
    ),
    (
        "POST /v1/dream",
        "/v1/dream",
        r#"{"stream":"__user_other_b__"}"#,
        400,
    ),
    (
        "POST /v1/advisory/outcome",
        "/v1/advisory/outcome",
        r#"{"advisory_id":"adv-x","followed":true}"#,
        200,
    ),
    (
        "POST /v1/associations/consumed",
        "/v1/associations/consumed",
        r#"{"chunk_id":"missing-id","mechanism":"m"}"#,
        200,
    ),
    (
        "POST /v1/ambient",
        "/v1/ambient",
        r#"{"user_id":"u","scope":"__user_owner_a__","stream":"__user_other_b__","hint":"q"}"#,
        200,
    ),
    (
        "GET /v1/advisory/effectiveness",
        "/v1/advisory/effectiveness",
        "",
        200,
    ),
    (
        "POST /v1/advisory/adjust-weights",
        "/v1/advisory/adjust-weights",
        "",
        200,
    ),
    (
        "GET /api/dashboard/memory",
        "/api/dashboard/memory",
        "",
        200,
    ),
    (
        "GET /api/dashboard/memory",
        "/api/dashboard/memory?scope=shared",
        "",
        200,
    ),
    (
        "POST /v1/search",
        "/v1/search",
        r#"{"query":"q","scope":"shared"}"#,
        200,
    ),
    (
        "POST /v1/dream",
        "/v1/dream",
        r#"{"stream":"__user_default__"}"#,
        400,
    ),
];

#[tokio::test]
async fn admin_statuses_unchanged_on_guarded_routes() {
    let (app, _state) = make_test_app();
    let mut actual = Vec::new();
    for (route, uri, body, _) in ADMIN_STATUSES {
        let body: Option<Value> =
            (!body.is_empty()).then(|| serde_json::from_str(body).expect("body json"));
        let (status, _) = send(
            app.clone(),
            request(route, uri, body.as_ref(), Some("admin-token")),
        )
        .await;
        actual.push(status.as_u16());
    }
    let expected: Vec<u16> = ADMIN_STATUSES.iter().map(|e| e.3).collect();
    assert_eq!(actual, expected, "{ADMIN_STATUSES:?}");
}

// The MCP tools/list half of the checks, in its own file to keep this one
// under the file-size limit.
#[path = "route_authority_mcp_tests.rs"]
mod mcp;

// By-id routes over a row the store cannot decode.
#[path = "route_authority_unreadable_tests.rs"]
mod unreadable;

// Shared-scope role rules for five callers over every route and tool.
#[path = "route_authority_roles_tests.rs"]
pub(super) mod roles;
