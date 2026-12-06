//! Startup policy read from the environment: the encryption fail-fast gate,
//! the network auth fail-safe, the trusted-proxy switch and the admin token.

use anyhow::Result;
use loomem_core::Config;
use std::sync::Arc;
use tracing::{info, warn};

/// Env var gating encryption fail-fast (cycle /144). When `true`, a missing
/// master key is a startup error instead of a silent plaintext fallback.
pub(crate) const EXPECT_ENABLED_ENV: &str = "LOOMEM_AT_REST_EXPECT_ENABLED";

/// Parse `LOOMEM_AT_REST_EXPECT_ENABLED` (default `false`). Truthiness:
/// `true|1` → on, `false|0` → off, anything else → `warn!` and keep the
/// default (avoids silent regression on a typo'd value).
pub(crate) fn at_rest_expect_enabled() -> bool {
    match std::env::var(EXPECT_ENABLED_ENV) {
        Ok(v) => match v.as_str() {
            "true" | "1" => true,
            "false" | "0" => false,
            other => {
                warn!(
                    "{EXPECT_ENABLED_ENV}={other:?} not recognized (expected true/false/1/0), defaulting to false"
                );
                false
            }
        },
        Err(_) => false,
    }
}

/// Env var that lets an operator deliberately run an unauthenticated,
/// non-loopback instance (e.g. behind an authenticating reverse proxy).
const ALLOW_UNAUTH_ENV: &str = "LOOMEM_ALLOW_UNAUTH";

/// Parse `LOOMEM_ALLOW_UNAUTH` with the same truthiness rules as
/// [`at_rest_expect_enabled`]: `true|1` → on, `false|0` → off, anything else
/// → `warn!` and keep the default `false`.
pub(crate) fn allow_unauth_env() -> bool {
    match std::env::var(ALLOW_UNAUTH_ENV) {
        Ok(v) => match v.as_str() {
            "true" | "1" => true,
            "false" | "0" => false,
            other => {
                warn!(
                    "{ALLOW_UNAUTH_ENV}={other:?} not recognized (expected true/false/1/0), defaulting to false"
                );
                false
            }
        },
        Err(_) => false,
    }
}

/// Env var declaring a trusted reverse proxy in front of the server. When
/// `true`, the `/oauth/register` rate limit keys on the last
/// `X-Forwarded-For` entry (appended by that proxy) instead of the TCP peer
/// address — behind a proxy the peer is the proxy itself, which would
/// collapse every client into one shared bucket. Leave unset on a
/// directly-exposed listener: the header is caller-controlled there.
const TRUST_FORWARDED_FOR_ENV: &str = "LOOMEM_TRUST_FORWARDED_FOR";

/// Parse `LOOMEM_TRUST_FORWARDED_FOR` with the same truthiness rules as
/// [`at_rest_expect_enabled`]: `true|1` → on, `false|0` → off, anything else
/// → `warn!` and keep the default `false`.
pub(crate) fn trust_forwarded_for_env() -> bool {
    match std::env::var(TRUST_FORWARDED_FOR_ENV) {
        Ok(v) => match v.as_str() {
            "true" | "1" => true,
            "false" | "0" => false,
            other => {
                warn!(
                    "{TRUST_FORWARDED_FOR_ENV}={other:?} not recognized (expected true/false/1/0), defaulting to false"
                );
                false
            }
        },
        Err(_) => false,
    }
}

/// True when `host` can only be reached from the local machine: `localhost`
/// or any loopback IP (127.0.0.0/8, `::1`).
pub(crate) fn is_loopback_host(host: &str) -> bool {
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false)
}

/// Startup fail-safe (audit 2026-07-01 item 1): a non-loopback bind with
/// auth disabled exposes the full admin API (search/purge/delete/backfill)
/// to the network — the Docker image binds `0.0.0.0`, so a container started
/// without a token used to do exactly that, guarded only by an `info!` line.
/// Refuse to start unless the operator explicitly opts in via
/// `LOOMEM_ALLOW_UNAUTH=1`.
///
/// Pure (no env reads) so the policy is unit-tested without env-var races —
/// same pattern as [`select_encryption_provider`].
pub(crate) fn enforce_network_auth_policy(
    host: &str,
    token_configured: bool,
    allow_unauth: bool,
    token_env: &str,
) -> Result<()> {
    if token_configured || is_loopback_host(host) {
        return Ok(());
    }
    if allow_unauth {
        warn!(
            "{ALLOW_UNAUTH_ENV} set — serving an UNAUTHENTICATED admin API on non-loopback host {host}"
        );
        return Ok(());
    }
    let token_hint = if token_env.is_empty() {
        "set server.auth_token_env in config.toml and export that variable".to_string()
    } else {
        format!("set ${token_env}")
    };
    Err(anyhow::anyhow!(
        "refusing to start: server.host = {host} is not loopback and no auth token is configured — \
         the full admin API would be exposed unauthenticated. Either {token_hint}, \
         or set {ALLOW_UNAUTH_ENV}=1 to opt in deliberately (e.g. behind an authenticating reverse proxy)."
    ))
}

/// Choose the encryption provider, applying the cycle /144 fail-fast gate.
/// Pure (no env read) so the gate is unit-tested without env-var races: the
/// caller resolves `LOOMEM_AT_REST_MASTER_KEY` via `from_env` and passes the
/// result here with the `expect_enabled` flag.
///
/// - `Some(provider)` → enabled; logs the non-secret key fingerprint.
/// - `None` + `expect_enabled` → hard error (refuse to start).
/// - `None` → disabled (`NoopProvider`), unchanged MVP behaviour.
pub(crate) fn select_encryption_provider(
    provider: Option<loomem_core::MasterKeyEnvProvider>,
    expect_enabled: bool,
) -> Result<Arc<dyn loomem_core::EncryptionProvider>> {
    match provider {
        Some(p) => {
            info!(
                "Encryption at-rest: enabled (key fingerprint {})",
                p.fingerprint()
            );
            Ok(Arc::new(p))
        }
        None if expect_enabled => Err(anyhow::anyhow!(
            "{EXPECT_ENABLED_ENV}=true but {} is not set — refusing to start with encryption disabled",
            loomem_core::MASTER_KEY_ENV
        )),
        None => {
            // Audit 2026-07-01 item 2: this used to be a quiet `info!` — an
            // operator who forgot the key got a silently-plaintext database.
            warn!(
                "Encryption at-rest: DISABLED — memory content is persisted in PLAINTEXT. \
                 Set {} to enable envelope encryption, or {EXPECT_ENABLED_ENV}=true to make this fatal.",
                loomem_core::MASTER_KEY_ENV
            );
            Ok(Arc::new(loomem_core::NoopProvider))
        }
    }
}

/// Resolve the admin token from the env var named by
/// `server.auth_token_env`. `None` (auth disabled) when the name is empty or
/// the variable is unset or empty.
pub(crate) fn resolve_admin_token(config: &Config) -> Option<String> {
    if !config.server.auth_token_env.is_empty() {
        match std::env::var(&config.server.auth_token_env) {
            Ok(token) if !token.is_empty() => {
                info!("Auth enabled via ${}", config.server.auth_token_env);
                Some(token)
            }
            _ => {
                warn!(
                    "Auth disabled (${} not set) — every request is accepted with admin privileges",
                    config.server.auth_token_env
                );
                None
            }
        }
    } else {
        warn!("Auth disabled (no auth_token_env configured) — every request is accepted with admin privileges");
        None
    }
}
