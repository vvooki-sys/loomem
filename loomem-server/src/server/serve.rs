//! Listener, request plumbing and graceful shutdown of the HTTP server.

use anyhow::{Context, Result};
use axum::Router;
use loomem_core::Config;
use tokio::net::TcpListener;
use tracing::info;

/// Bind the configured address (`PORT` env var overrides `server.port`) and
/// serve `app` until Ctrl+C / SIGTERM (console close on Windows).
///
/// Wraps the router so `POST /` is served as `POST /mcp` and every request
/// carries `ConnectInfo<SocketAddr>`. This is the only place both are
/// applied: a host that serves the router some other way does not get them.
/// Installs its own Ctrl+C / SIGTERM handling and returns once the server
/// has shut down gracefully.
pub async fn serve(app: Router, config: &Config) -> Result<()> {
    // Setup graceful shutdown
    let signals_task = tokio::spawn(shutdown_signal());

    // Start server — respect PORT env var (Railway, Render, etc.)
    let port = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(config.server.port);
    let addr = format!("{}:{}", config.server.host, port);
    let listener = TcpListener::bind(&addr)
        .await
        .with_context(|| format!("Failed to bind to {}", addr))?;

    info!("🚀 Loomem listening on http://{}", addr);
    info!("   Endpoints:");
    info!("     POST /v1/store                    - Store events");
    info!("     POST /v1/search                   - Search memories (BM25)");
    info!("     GET  /v1/status                   - Status and config summary");
    info!("     POST /v1/retag-all                - Retag all chunks with entities");
    info!("     GET  /v1/namespaces               - List namespace→stream mappings");
    info!("     GET  /v1/generate-memory-md       - Generate MEMORY.md proposal");
    info!("     DELETE /api/memories/:id          - Delete memory by ID (brief-compliant)");
    info!("     PUT    /api/memories/:id          - Update memory content/confidence/category");
    info!("     POST /api/namespace/:ns/purge     - Purge namespace (brief-compliant)");
    info!("     GET  /health                      - Health check");

    // Rewrite POST / → POST /mcp before axum's router matches. Claude MCP clients
    // post to / after OAuth redirect, and we can't register POST / as a route
    // (axum's method matcher would then return 405 for GET /). Router::layer
    // applies middleware per-endpoint AFTER routing, so URI rewrites there have
    // no effect — wrapping the Router in an outer tower Service is the only way
    // to modify the URI before routing.
    use tower::ServiceExt;
    let rewriting = app.map_request(|mut req: axum::extract::Request| {
        if req.method() == axum::http::Method::POST && req.uri().path() == "/" {
            let new_uri = req.uri().to_string().replacen('/', "/mcp", 1);
            if let Ok(parsed) = new_uri.parse() {
                *req.uri_mut() = parsed;
            }
        }
        req
    });

    // Inject `ConnectInfo<SocketAddr>` per connection so handlers can extract
    // the remote IP.
    // `tower::make::Shared` does not propagate ConnectInfo; the standard
    // `Router::into_make_service_with_connect_info` is unavailable because
    // we need to keep the outer URI-rewrite wrap above. Custom make-service
    // clones `rewriting` per connection and wraps with a `map_request` that
    // inserts the ConnectInfo extension.
    let make_svc = MakeWithConnectInfo { inner: rewriting };

    axum::serve(listener, make_svc)
        .with_graceful_shutdown(async move {
            signals_task.await.ok();
        })
        .await
        .context("Server error")?;

    Ok(())
}

/// Resolves when the process is asked to stop: Ctrl+C on every platform,
/// plus SIGTERM on Unix and console close on Windows.
async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(e) = tokio::signal::ctrl_c().await {
            tracing::warn!("Failed to listen for Ctrl+C: {}", e);
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(e) => {
                tracing::warn!("Failed to listen for SIGTERM: {}", e);
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(windows)]
    let terminate = async {
        match tokio::signal::windows::ctrl_close() {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(e) => {
                tracing::warn!("Failed to listen for console close: {}", e);
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(any(unix, windows)))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    info!("Received shutdown signal, starting graceful shutdown...");
}

/// Per-connection make-service that injects `ConnectInfo<SocketAddr>` into
/// request extensions so handlers can read the remote IP. The standard
/// `Router::into_make_service_with_connect_info` helper is unavailable here
/// because we wrap the `Router` in an outer URI-rewrite layer
/// (POST / → /mcp) above the make-service boundary.
#[derive(Clone)]
pub(crate) struct MakeWithConnectInfo<S> {
    pub(crate) inner: S,
}

impl<S> tower::Service<axum::serve::IncomingStream<'_, tokio::net::TcpListener>>
    for MakeWithConnectInfo<S>
where
    S: Clone,
{
    type Response = ConnectInfoService<S>;
    type Error = std::convert::Infallible;
    type Future = std::future::Ready<Result<Self::Response, Self::Error>>;

    fn poll_ready(
        &mut self,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(
        &mut self,
        stream: axum::serve::IncomingStream<'_, tokio::net::TcpListener>,
    ) -> Self::Future {
        let addr = *stream.remote_addr();
        std::future::ready(Ok(ConnectInfoService {
            inner: self.inner.clone(),
            addr,
        }))
    }
}

/// Per-connection wrapper that inserts `ConnectInfo<SocketAddr>` extension
/// into every request before delegating to the inner service.
#[derive(Clone)]
pub(crate) struct ConnectInfoService<S> {
    inner: S,
    addr: std::net::SocketAddr,
}

impl<S, B> tower::Service<axum::http::Request<B>> for ConnectInfoService<S>
where
    S: tower::Service<axum::http::Request<B>>,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = S::Future;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut req: axum::http::Request<B>) -> Self::Future {
        req.extensions_mut()
            .insert(axum::extract::ConnectInfo::<std::net::SocketAddr>(
                self.addr,
            ));
        self.inner.call(req)
    }
}
