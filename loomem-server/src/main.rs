//! The `loomem-server` binary: logging, configuration and the choice
//! between serving and the offline `--reembed` mode. Everything else lives in
//! the library ([`loomem_server::server`]).

use anyhow::{Context, Result};
use loomem_core::Config;
use loomem_server::server;
use tracing::info;
use tracing_subscriber::{fmt, prelude::*, EnvFilter};

#[tokio::main]
async fn main() -> Result<()> {
    // Initialize logging
    init_logging();

    info!("🧠 Loomem starting...");

    // Load configuration
    let config_path = std::env::var("LOOMEM_CONFIG").unwrap_or_else(|_| "config.toml".to_string());
    let config = Config::load(&config_path)
        .with_context(|| format!("Failed to load config from {}", config_path))?;

    // Cycle /010 S5: offline re-embedding maintenance mode. Recomputes all
    // vectors with the configured provider and records the new dimension,
    // then exits — no listener, no workers. Run with the server stopped.
    // The startup checks and the store open are the server's own.
    if std::env::args().any(|a| a == "--reembed") {
        return server::reembed(server::ServerOptions::new(config)).await;
    }

    server::run(server::ServerOptions::new(config)).await
}

/// Initialize tracing. Sink is **stdout** (12-factor); centralization (shipping
/// to a SIEM/sink, retention, alerting) is an ops responsibility — see
/// `docs/SECURITY.md` § "Log centralization — ops handoff" (/150f).
///
/// **Production should set `LOOMEM_LOG_FORMAT=json`** so a downstream shipper can
/// parse structured fields. Security-relevant events are emitted with
/// `target: "audit"` (auth failures, deletes, admin actions, audit/access-audit
/// write failures) — a log shipper filters on that target to route the security
/// stream. Default (no env) is the compact human format for local dev.
fn init_logging() {
    let env_filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    let json_format = std::env::var("LOOMEM_LOG_FORMAT")
        .map(|v| v == "json")
        .unwrap_or(false);

    if json_format {
        tracing_subscriber::registry()
            .with(env_filter)
            .with(fmt::layer().json())
            .init();
    } else {
        tracing_subscriber::registry()
            .with(env_filter)
            .with(fmt::layer().compact())
            .init();
    }
}
