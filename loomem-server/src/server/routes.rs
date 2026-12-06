//! Route table of the server: protected API routes with their auth and
//! rate-limit layers, the public health and OAuth routes, and the SPA
//! fallback. One table serves both auth modes; only the auth layer and the
//! presence of the OAuth routes differ.

#[cfg(feature = "evaluation")]
use crate::evaluation_readiness;
use crate::{auth, handlers, mcp, oauth, rate_limiter, spa, AppState};
use axum::{
    middleware,
    routing::{delete, get, post},
    Router,
};
use std::sync::Arc;

/// How the protected routes authenticate a request.
pub(crate) enum RouteAuth {
    /// The built-in single API key (`Authorization: Bearer`), plus the OAuth
    /// endpoints that hand that key to remote MCP clients.
    BearerToken {
        auth_config: auth::AuthConfig,
        oauth_state: Arc<oauth::OAuthState>,
    },
    /// The host application authenticates upstream and attaches an
    /// [`auth::AuthContext`] to the request; a request without one gets 401.
    /// No OAuth endpoints are mounted.
    External,
}

/// Dependencies for `build_routes()`. Kept in a struct so the function stays
/// within the ≤6 argument limit while the auth and OAuth states are
/// available to the route-layer closures.
pub(crate) struct RouteParams {
    pub(crate) auth: RouteAuth,
    pub(crate) rate_limiter: Arc<rate_limiter::RateLimiter>,
}

/// Assemble the production axum `Router` of the stock binary: the API
/// routes of [`api_routes`] plus the embedded dashboard SPA as fallback.
///
/// Returns the router **before** `TraceLayer` and `.with_state(state)` are
/// applied — those are added by [`super::build_router`]. Extracting this function allows the
/// `router_builds_without_panic` test to exercise every `.route()` registration
/// path, catching axum-0.8 path-validation panics (the cycle/66 bug class)
/// before any deploy reaches production.
pub(crate) fn build_routes(p: RouteParams) -> Router<Arc<AppState>> {
    api_routes(p)
        // Embedded dashboard SPA. Registered as the fallback OUTSIDE the
        // protected router so the login screen loads without a token — the
        // SPA is static; every data call it makes goes through the
        // auth-gated API routes above. API-shaped paths still 404 inside
        // the fallback (spa.rs) instead of leaking the shell to JSON clients.
        .fallback(spa::spa_fallback)
}

/// Every API and MCP route with its layers, without a fallback: the
/// protected routes, `/health` and (in the Bearer mode) the OAuth routes.
pub(crate) fn api_routes(p: RouteParams) -> Router<Arc<AppState>> {
    let routes = Router::new()
        .merge(protected_routes(&p))
        .route("/health", get(handlers::health_handler));
    match &p.auth {
        RouteAuth::BearerToken { oauth_state, .. } => {
            routes.merge(oauth_routes_internal(oauth_state.clone()))
        }
        RouteAuth::External => routes,
    }
}

/// All auth-protected routes plus their middleware layers.
fn protected_routes(p: &RouteParams) -> Router<Arc<AppState>> {
    let routes = protected_route_table();
    #[cfg(feature = "evaluation")]
    let routes = routes.merge(evaluation_readiness_routes(&p.auth));
    let routes = routes
        // Audit 2026-07-01 item 3: per-stream rate limiting. Registered
        // BEFORE the auth layer — axum runs the last-added route_layer
        // outermost, so auth executes first and this layer can read the
        // AuthContext it inserts. Unmapped paths pass through untouched.
        .route_layer({
            let limiter = p.rate_limiter.clone();
            middleware::from_fn(move |req: axum::extract::Request, next: middleware::Next| {
                rate_limiter::rate_limit_middleware(limiter.clone(), req, next)
            })
        });
    with_auth_layer(routes, &p.auth)
}

/// Add the auth layer of the chosen mode to the protected routes. It is the
/// last `route_layer`, so it runs before the rate limiter, which reads the
/// `AuthContext` this layer inserts (Bearer) or requires (External).
fn with_auth_layer(routes: Router<Arc<AppState>>, auth: &RouteAuth) -> Router<Arc<AppState>> {
    match auth {
        RouteAuth::BearerToken { auth_config, .. } => routes.route_layer({
            let ac = auth_config.clone();
            middleware::from_fn(
                move |mut req: axum::extract::Request, next: middleware::Next| {
                    req.extensions_mut().insert(ac.clone());
                    auth::auth_middleware(req, next)
                },
            )
        }),
        RouteAuth::External => {
            routes.route_layer(middleware::from_fn(auth::require_auth_context_middleware))
        }
    }
}

/// The evaluation readiness routes mount only with a configured admin token,
/// so they are absent in the External mode, which has none.
#[cfg(feature = "evaluation")]
fn evaluation_readiness_routes(auth: &RouteAuth) -> Router<Arc<AppState>> {
    match auth {
        RouteAuth::BearerToken { auth_config, .. } => evaluation_readiness::routes(auth_config),
        RouteAuth::External => Router::new(),
    }
}

/// The auth-protected routes without their middleware layers. Only
/// [`protected_routes`] mounts it in the server; tests mount it with a
/// caller context of their own to check each handler's authority checks.
///
/// §1 carve-out: declarative table, CC=1. Body is 88 `.route(path, handler)`
/// entries of uniform shape with zero branching. NLOC mechanically exceeds
/// the §1 ≤100 limit but the cognitive-overload concern §1 protects against
/// is satisfied (CC=1 — single execution path). Sub-splitting the table
/// into thematic sub-builders would relocate, not reduce, the count.
/// Source: CLAUDE.md §1 carve-out paragraph (cycle/79).
pub(crate) fn protected_route_table() -> Router<Arc<AppState>> {
    Router::new()
        .route("/v1/store", post(handlers::store_handler))
        .route("/v1/search", post(handlers::search_handler))
        .route("/v1/ambient", post(handlers::ambient_handler))
        .route("/v1/associate", post(handlers::associate_handler))
        .route("/v1/status", get(handlers::status_handler))
        .route("/v1/whoami", get(handlers::whoami_handler))
        .route("/v1/retag-all", post(handlers::retag_all_handler))
        .route("/v1/embed-missing", post(handlers::embed_missing_handler))
        .route("/v1/boost", post(handlers::boost_handler))
        .route("/v1/score-all", post(handlers::score_all_handler))
        .route("/v1/namespaces", get(handlers::namespaces_handler))
        .route(
            "/v1/generate-memory-md",
            get(handlers::generate_memory_md_handler),
        )
        .route("/v1/delete", post(handlers::delete_handler))
        .route(
            "/v1/purge/{id}",
            post(handlers::purge::api_purge_memory_handler),
        )
        .route(
            "/v1/purge-namespace",
            post(handlers::purge_namespace_handler),
        )
        .route("/v1/build-graph", post(handlers::build_graph_handler))
        .route(
            "/v1/extract-entities",
            post(handlers::extract_entities_handler),
        )
        .route("/v1/re-embed-all", post(handlers::re_embed_all_handler))
        .route(
            "/v1/rebuild-tantivy",
            post(handlers::rebuild_tantivy_handler),
        )
        .route(
            "/v1/health/index-sync",
            get(handlers::index_sync_health_handler),
        )
        .route("/v1/reset-backfill", post(handlers::reset_backfill_handler))
        .route(
            "/v1/backfill-event-dates",
            post(handlers::backfill_event_dates_handler),
        )
        .route(
            "/v1/admin/rekey-name-index",
            post(handlers::rekey_name_index_handler),
        )
        .route(
            "/v1/reset-importance",
            post(handlers::reset_importance_handler),
        )
        .route("/v1/tag-tier", post(handlers::tag_tier_handler))
        .route(
            "/v1/graph/entity/{name}",
            get(handlers::graph_entity_handler),
        )
        .route("/v1/graph/stats", get(handlers::graph_stats_handler))
        .route(
            "/v1/reprocess-legacy",
            post(handlers::reprocess_legacy_handler),
        )
        .route("/v1/dream", post(handlers::dream_handler))
        .route(
            "/v1/dream/schedule",
            get(handlers::dream_schedule_get_handler).put(handlers::dream_schedule_put_handler),
        )
        .route(
            "/v1/dream/schedule/run",
            post(handlers::dream_schedule_run_handler),
        )
        .route("/v1/context-pack", post(handlers::context_pack_handler))
        .route(
            "/api/memories/{id}",
            delete(handlers::api_delete_memory_handler)
                .put(handlers::api_update_memory_handler)
                .get(handlers::admin::api_get_memory_handler),
        )
        .route(
            "/api/dashboard/memory",
            get(handlers::dashboard_memory_handler),
        )
        .route("/v1/memory-chain/{id}", get(handlers::memory_chain_handler))
        .route(
            "/api/namespace/{ns}/purge",
            post(handlers::api_purge_namespace_handler),
        )
        .route("/v1/stats", get(handlers::stats_summary_handler))
        .route("/v1/stats/summary", get(handlers::stats_summary_handler))
        .route("/v1/stats/stream/{id}", get(handlers::stats_stream_handler))
        .route(
            "/v1/stats/stream/{id}/profile",
            get(handlers::stats_profile_handler),
        )
        .route("/v1/stats/trends", get(handlers::stats_trends_handler))
        .route("/v1/stats/feedback", post(handlers::stats_feedback_handler))
        .route(
            "/v1/my/stream-stats",
            get(handlers::user_stream_stats_handler),
        )
        .route(
            "/v1/admin/stream-stats",
            get(handlers::admin_stream_stats_handler),
        )
        .route("/v1/feedback", post(handlers::feedback_handler))
        .route("/v1/advisory", get(handlers::advisory_handler))
        .route(
            "/v1/advisory/outcome",
            post(handlers::advisory_outcome_handler),
        )
        .route(
            "/v1/advisory/effectiveness",
            get(handlers::advisory_effectiveness_handler),
        )
        .route(
            "/v1/advisory/adjust-weights",
            post(handlers::advisory_adjust_weights_handler),
        )
        .route(
            "/v1/associations/consumed",
            post(handlers::assoc_consumed_handler),
        )
        .route(
            "/v1/dream/discoveries",
            get(handlers::dream_discoveries_handler),
        )
        .route("/v1/dream/trigger", post(handlers::dream_trigger_handler))
        // Cycle/128 — Reality bench admin endpoints.
        // Critical file rationale: additive route registration only — two new
        // routes pointing at handlers in `bench.rs`. No change to existing
        // routing or middleware. Covered by router_builds_without_panic.
        // Cycle/142 — content-type backfill (ADR-017). Additive route only;
        // admin-gated in-handler (auth.is_admin → 403). Det-only sidecar write,
        // never store_chunk. Covered by router_builds_without_panic.
        .route(
            "/v1/admin/backfill/content-type",
            post(handlers::backfill_content_type_handler),
        )
        // Cycle/147 — encrypt-at-rest backfill (ADR-013 §7). Additive route only;
        // admin-gated in-handler (non-admin → 403). Spawns background task;
        // zero changes to read/write paths. Covered by router_builds_without_panic.
        .route(
            "/v1/admin/backfill/encrypt-at-rest",
            post(handlers::encrypt_at_rest_backfill_handler),
        )
        .route(
            "/v1/admin/backfill/encrypt-at-rest/status",
            get(handlers::encrypt_at_rest_backfill_status_handler),
        )
        // Cycle/147a — graph:entity stream repair (ADR-013 §7 unblock). Additive
        // route only; admin-gated in-handler (non-admin → 403). Synchronous;
        // defaults dry_run=true (lesson /151). Covered by router_builds_without_panic.
        .route(
            "/v1/admin/repair/graph-entity-streams",
            post(handlers::graph_entity_stream_repair_handler),
        )
        .route(
            "/v1/admin/bench/run",
            post(handlers::admin_bench_run_handler),
        )
        .route(
            "/v1/admin/bench/history",
            get(handlers::admin_bench_history_handler),
        )
        // Cycle /144 — encryption-state observability (ADR-013 §8). Additive
        // route only; admin-gated in-handler (non-admin → 403). Read-only,
        // returns no key/DEK material. Covered by router_builds_without_panic.
        .route(
            "/v1/encryption/status",
            get(handlers::encryption_status_handler),
        )
        .route(
            "/mcp",
            post(mcp::handler::mcp_post_handler).delete(mcp::handler::mcp_delete_handler),
        )
        .route(
            "/admin/workers/pause",
            post(handlers::admin_workers_pause_handler),
        )
        .route(
            "/admin/workers/resume",
            post(handlers::admin_workers_resume_handler),
        )
        .route(
            "/admin/workers/status",
            get(handlers::admin_workers_status_handler),
        )
        .route(
            "/admin/workers/{name}/pause",
            post(handlers::admin_workers_pause_one_handler),
        )
        .route(
            "/admin/workers/{name}/resume",
            post(handlers::admin_workers_resume_one_handler),
        )
        .route(
            "/admin/streams/stats",
            get(handlers::admin_streams_stats_handler),
        )
        .route("/admin/ui", get(handlers::admin_ui_handler))
        // Cycle/107: PAM-inspired temporal co-occurrence POC endpoint.
        // Read-only, stream-scoped, ZERO integration with retrieval pipeline.
        .route("/v1/co_occur", get(handlers::co_occur_handler))
}

/// OAuth 2.0 well-known + token endpoints (unauthenticated, own state).
fn oauth_routes_internal(oauth_state: Arc<oauth::OAuthState>) -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/.well-known/oauth-protected-resource",
            get(oauth::protected_resource_metadata),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(oauth::authorization_server_metadata),
        )
        .route("/oauth/register", post(oauth::register))
        .route(
            "/oauth/authorize",
            get(oauth::authorize_page).post(oauth::authorize_submit),
        )
        .route("/oauth/token", post(oauth::token))
        .with_state(oauth_state)
}
