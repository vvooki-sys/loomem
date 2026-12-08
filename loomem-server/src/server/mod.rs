//! Server wiring: engine state, HTTP router, bind policy and graceful
//! shutdown. The `loomem-server` binary is a thin wrapper around [`run`]
//! (and [`reembed`] for the offline `--reembed` mode).
//!
//! The order matters: state first (storage, workers, scheduler), then the
//! router (auth token, network policy, OAuth), then the listener, then the
//! scheduler and intent-log shutdown.
//!
//! # Embedding the server
//!
//! A binary that embeds the server composes the same pieces itself:
//! [`build_state`], [`api_router`], [`serve`] and [`BuiltState::shutdown`].
//! [`api_router`] takes an [`AuthMode`]:
//!
//! - [`AuthMode::BearerToken`] is what the stock binary runs: the single API
//!   key named by `server.auth_token_env`, the network auth policy and the
//!   OAuth endpoints.
//! - [`AuthMode::External`] is for a host application that authenticates
//!   requests before they reach the router. The router resolves no token,
//!   mounts no OAuth endpoints and does not read the `Authorization` header:
//!   a protected route serves a request only if the host attached an
//!   [`AuthContext`](crate::auth::AuthContext) to its extensions, and answers
//!   401 otherwise. `/health` stays public. The router takes a ready
//!   context or refuses; Loomem creates and manages no accounts.
//!   See [`AuthMode::External`] for the contract on the attached context.
//!
//! ```no_run
//! use axum::{extract::Request, http::StatusCode, middleware::Next, response::Response};
//! use loomem_core::storage::DEFAULT_STREAM_ID;
//! use loomem_server::auth::{AuthContext, KeyScope, UserRole};
//! use loomem_server::server::{api_router, build_state, serve, AuthMode};
//!
//! /// Stand-in for the host's own authentication. Replace it with a real
//! /// verification (a session store lookup, a signature check, mutual TLS…);
//! /// no header value the client sends is enough on its own.
//! fn host_has_authenticated(_req: &Request) -> bool {
//!     false
//! }
//!
//! async fn attach_context(mut req: Request, next: Next) -> Result<Response, StatusCode> {
//!     if host_has_authenticated(&req) {
//!         req.extensions_mut().insert(AuthContext::single_stream(
//!             DEFAULT_STREAM_ID,
//!             UserRole::Admin,
//!             KeyScope::Shared,
//!             None,
//!             true,
//!         ));
//!     }
//!     // Without a context the request still reaches the router, which answers 401.
//!     Ok(next.run(req).await)
//! }
//!
//! # async fn host(config: loomem_core::Config) -> anyhow::Result<()> {
//! let built = build_state(&config).await?;
//! let app = axum::Router::new()
//!     .fallback_service(api_router(built.state.clone(), AuthMode::External)?)
//!     .layer(axum::middleware::from_fn(attach_context));
//! serve(app, &config).await?;
//! built.shutdown().await;
//! # Ok(())
//! # }
//! ```

pub(crate) mod policy;
pub(crate) mod routes;
mod serve;
pub(crate) mod state;

pub use serve::serve;
/// Async, so it runs inside a Tokio runtime, and spawns background tasks
/// there: it opens storage and the indexes, starts the background workers
/// and, when `[scheduler] enabled`, the scheduler. After serving, call
/// [`BuiltState::shutdown`] to stop the scheduler and flush the intent log.
pub use state::build_state;
pub use state::BuiltState;

use crate::{auth, maintenance, oauth, AppState};
use anyhow::Result;
use axum::Router;
use loomem_core::Config;
use std::sync::Arc;
use tower_http::trace::TraceLayer;
use tracing::info;

/// How the protected routes of the router authenticate a request.
///
/// Non-exhaustive: a `match` on it outside this crate needs a wildcard arm.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum AuthMode {
    /// The single API key from the env var named by `server.auth_token_env`
    /// (`Authorization: Bearer`), the network auth policy and the OAuth
    /// endpoints. What the stock binary runs.
    #[default]
    BearerToken,
    /// The host application authenticates upstream and attaches an
    /// [`AuthContext`](crate::auth::AuthContext) to each request; a
    /// protected route answers 401 to a request without one. No token is
    /// resolved, the `Authorization` header is not read and no OAuth
    /// endpoints are mounted.
    ///
    /// Contract: any well-formed and consistent attached context (defined
    /// below) is accepted. Its stream, memberships, role and admin flag are
    /// the host's decision. Each protected route checks the caller's
    /// authority against them: its own
    /// stream and memberships, the role on a shared-scope key, and the admin
    /// flag for the admin-only routes. Those checks are a boundary the host
    /// relies on; the route-authority tests drive non-admin callers, among
    /// them the seven callers of the shared-scope role table, over every
    /// protected route and MCP tool, and both tables run through this mode
    /// end to end. Not covered by those checks:
    /// instance-wide diagnostic counters stay visible in
    /// `GET /v1/my/stream-stats` and the MCP `memory_status` and
    /// `memory_stats` tools; `DELETE /mcp` ends any MCP session whose id the
    /// caller knows; MCP `memory_history` and `memory_delete` answer an
    /// error, not a refusal, for a chunk the store cannot read; the
    /// shared-scope role entry of the changelog lists the other behaviours
    /// left as they are.
    ///
    /// Guarantee for the primary stream: REST decides by the context's global
    /// role and scope, while MCP decides by the membership's role and source
    /// when a call names a `stream`. The router refuses a context whose
    /// membership on its own primary stream differs from the global role or
    /// scope, so REST and MCP use the same role and scope inputs for the
    /// primary stream, including when a call names it explicitly.
    ///
    /// This guarantee applies to the primary stream. Secondary streams
    /// and stored user records follow these route rules:
    /// - Without the admin flag, a membership on another stream is reachable
    ///   over MCP, decided by that membership's role and source, but not over
    ///   REST, except through the reads of `POST /v1/ambient` and of
    ///   `scope=shared`.
    /// - With the admin flag, REST acts on any stream with the context's
    ///   global role and scope, while MCP acts only on membership streams,
    ///   with the membership's role and source; the two can disagree on
    ///   write, delete and dream for a stream other than the primary one.
    /// - `scope=private` resolves a stored user record by `user_id`,
    ///   independently of memberships. When a database contains user records
    ///   from another system, a host must remove those records before
    ///   admitting `scope=private`.
    ///
    /// Other limits the host must know. An ordinary profile read (`memory_profile`,
    /// `POST /v1/context-pack`) regenerates a missing, expired or stale
    /// cached profile with a model call for any caller who can read, so a
    /// host that wants to bound that cost has to bound it itself. Over MCP an
    /// admin context is bound to its memberships like any caller (stream
    /// resolution does not consult the admin flag), so a host that needs an
    /// admin to act on another stream over MCP must attach a context holding
    /// a membership on it; REST admin routes are not limited this way. Loomem
    /// creates and manages no accounts; it records the host's `user_id` as
    /// given, as an attribution label on what it stores and as the key of
    /// its purge audit log.
    ///
    /// Well formed means: its `stream_id` and every membership's
    /// `stream_id` pass [`is_valid_stream_id`](crate::auth::is_valid_stream_id)
    /// (stream ids become storage key components); a `user_id`, when set,
    /// passes the same rule (it keys the audit log of purges) and is
    /// otherwise stored as given; and `memberships` contains `stream_id`.
    /// The accepted alphabet is ASCII letters and digits plus `_ - . @`, 1 to
    /// 128 bytes, so a host maps or hashes subjects that contain other
    /// characters (such as `|` or `:`) before attaching them.
    /// Consistent means: no stream id appears in `memberships` more than
    /// once, and the membership on `stream_id` has the context's `role` and
    /// has its `scope` as `source`. The admin flag is not compared with the
    /// role (a role on a stream is not instance administration), and
    /// memberships on other streams may carry any role and source.
    /// [`AuthContext::single_stream`](crate::auth::AuthContext::single_stream)
    /// always builds a consistent context.
    /// A malformed or inconsistent context is a bug in the host and is
    /// refused with 500 and an ERROR line on the `audit` target, whose
    /// `check` field names the first failed check. Refusals of requests without a
    /// context are not logged above DEBUG by the router; the host logs its
    /// own authentication failures.
    External,
}

/// Build the HTTP router of the stock server: the API routes in
/// [`AuthMode::BearerToken`], the SPA fallback and request tracing, bound to
/// `state`.
///
/// Resolves the admin token from the environment and applies the network
/// auth policy (a non-loopback host without a token refuses to start unless
/// `LOOMEM_ALLOW_UNAUTH=1`). Spawns the OAuth cleanup task, so it must run
/// inside a Tokio runtime. Reads the configuration from `state.config`.
pub(crate) fn build_router(state: Arc<AppState>) -> Result<Router> {
    let params = route_params(&state, AuthMode::BearerToken)?;
    // The SPA fallback is added before TraceLayer, so SPA requests are traced.
    Ok(routes::build_routes(params)
        .layer(TraceLayer::new_for_http())
        .with_state(state))
}

/// Build the API router: every API and MCP route with its rate-limit and
/// auth layers and request tracing, bound to `state`, **without** the SPA
/// fallback. Use it as a `fallback_service` of the host's router or add a
/// fallback of your own.
///
/// In [`AuthMode::BearerToken`] it behaves like the stock server: it
/// resolves the admin token, applies the network auth policy and spawns the
/// OAuth cleanup task, so it must run inside a Tokio runtime. In
/// [`AuthMode::External`] it reads no token and no auth environment variable
/// and never fails.
pub fn api_router(state: Arc<AppState>, auth: AuthMode) -> Result<Router> {
    let params = route_params(&state, auth)?;
    Ok(routes::api_routes(params)
        .layer(TraceLayer::new_for_http())
        .with_state(state))
}

/// Route dependencies for `mode`; Bearer resolves and checks its token.
fn route_params(state: &AppState, mode: AuthMode) -> Result<routes::RouteParams> {
    let auth = match mode {
        AuthMode::BearerToken => bearer_route_auth(&state.config)?,
        AuthMode::External => routes::RouteAuth::External,
    };
    // Audit 2026-07-01 item 3: one shared limiter — the /v1 middleware gets
    // it via RouteParams, the MCP dispatcher via AppState.
    Ok(routes::RouteParams {
        auth,
        rate_limiter: state.rate_limiter.clone(),
    })
}

/// The Bearer mode: resolve the admin token, apply the network auth policy
/// and start the OAuth state.
fn bearer_route_auth(config: &Config) -> Result<routes::RouteAuth> {
    let admin_token = policy::resolve_admin_token(config);

    // Audit 2026-07-01 item 1: refuse an unauthenticated non-loopback bind
    // (the Docker image binds 0.0.0.0 — see Dockerfile) unless the operator
    // opted in via LOOMEM_ALLOW_UNAUTH=1.
    policy::enforce_network_auth_policy(
        &config.server.host,
        admin_token.is_some(),
        policy::allow_unauth_env(),
        &config.server.auth_token_env,
    )?;

    let auth_config = auth::AuthConfig { admin_token };

    // OAuth layer for MCP Remote Connector support
    let server_origin = std::env::var("SERVER_ORIGIN").unwrap_or_else(|_| {
        let p = std::env::var("PORT")
            .ok()
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(config.server.port);
        format!("http://{}:{}", config.server.host, p)
    });
    let oauth_state = Arc::new(
        oauth::OAuthState::new(server_origin)
            .with_trust_forwarded_for(policy::trust_forwarded_for_env()),
    );
    oauth_state.spawn_cleanup();

    Ok(routes::RouteAuth::BearerToken {
        auth_config,
        oauth_state,
    })
}

/// Run the server until a shutdown signal: build the state and the router,
/// serve, then stop the scheduler and flush the intent log.
pub async fn run(config: Config) -> Result<()> {
    let built: BuiltState = build_state(&config).await?;
    let app = build_router(built.state.clone())?;
    serve(app, &config).await?;
    built.shutdown().await;

    info!("Loomem shutdown complete");

    Ok(())
}

/// Offline re-embedding maintenance mode (`--reembed`): run the startup
/// checks, open the store and recompute every vector with the configured
/// provider, then return. No listener and no workers start; run it with the
/// server stopped.
pub async fn reembed(config: Config) -> Result<()> {
    let store = state::open_store(&config).await?;
    maintenance::run_reembed(&config, &store).await
}
