//! Server wiring: engine state, HTTP router, bind policy and graceful
//! shutdown. The `loomem-server` binary is a thin wrapper around [`run`]
//! (and [`reembed`] for the offline `--reembed` mode).
//!
//! The order matters: state first (storage, workers, scheduler), then the
//! router (auth token, network policy, OAuth), then the listener, then the
//! scheduler and intent-log shutdown.

pub(crate) mod policy;
pub(crate) mod routes;
mod serve;
pub(crate) mod state;

pub(crate) use serve::serve;
pub(crate) use state::{build_state, BuiltState};

use crate::{auth, maintenance, oauth, AppState};
use anyhow::Result;
use axum::Router;
use loomem_core::Config;
use std::sync::Arc;
use tower_http::trace::TraceLayer;
use tracing::info;

/// Everything the server needs to start. Construct with
/// [`ServerOptions::new`]; the struct is `#[non_exhaustive]` so later options
/// are not a breaking change.
#[non_exhaustive]
pub struct ServerOptions {
    /// Loaded configuration (`config.toml`).
    pub config: Config,
}

impl ServerOptions {
    /// Options with the given configuration and every other option at its
    /// default.
    pub fn new(config: Config) -> Self {
        Self { config }
    }
}

/// Build the HTTP router of the server: every route, the auth and
/// rate-limit layers, the OAuth endpoints, the SPA fallback and request
/// tracing, bound to `state`.
///
/// Resolves the admin token from the environment and applies the network
/// auth policy (a non-loopback host without a token refuses to start unless
/// `LOOMEM_ALLOW_UNAUTH=1`). Spawns the OAuth cleanup task, so it must run
/// inside a Tokio runtime. `opts` must be the options `state` was built from.
pub(crate) fn build_router(state: Arc<AppState>, opts: &ServerOptions) -> Result<Router> {
    let config = &opts.config;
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

    // Audit 2026-07-01 item 3: one shared limiter — the /v1 middleware gets
    // it via RouteParams, the MCP dispatcher via AppState.
    let rate_limiter = state.rate_limiter.clone();
    Ok(routes::build_routes(routes::RouteParams {
        auth_config,
        oauth_state,
        rate_limiter,
    })
    .layer(TraceLayer::new_for_http())
    .with_state(state))
}

/// Run the server until a shutdown signal: build the state and the router,
/// serve, then stop the scheduler and flush the intent log.
pub async fn run(opts: ServerOptions) -> Result<()> {
    let built: BuiltState = build_state(&opts).await?;
    let app = build_router(built.state.clone(), &opts)?;
    serve(app, &opts).await?;
    built.shutdown().await;

    info!("Loomem shutdown complete");

    Ok(())
}

/// Offline re-embedding maintenance mode (`--reembed`): run the startup
/// checks, open the store and recompute every vector with the configured
/// provider, then return. No listener and no workers start; run it with the
/// server stopped.
pub async fn reembed(opts: ServerOptions) -> Result<()> {
    let store = state::open_store(&opts.config).await?;
    maintenance::run_reembed(&opts.config, &store).await
}
