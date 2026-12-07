//! Layer order of the stock (Bearer token) router: auth runs outside the
//! per-stream rate limiter, so a request auth refuses never spends the
//! stream's rate-limit budget.
//!
//! Included from `src/tests/mod.rs` via `#[path]`, so `super::*` is that
//! module (`make_test_app`, `send`, the axum/http imports).

use super::*;
use loomem_core::config::RateLimitConfig;

/// The stock router with the limiter switched on at a budget of one search
/// per minute. The state comes from `make_test_app`; only the route table
/// is rebuilt, because the limiter lives in `RouteParams`.
fn app_with_one_search_per_minute() -> axum::Router {
    let (_, state) = make_test_app();
    let params = RouteParams {
        auth: RouteAuth::BearerToken {
            auth_config: auth::AuthConfig {
                admin_token: Some("admin-token".to_string()),
            },
            oauth_state: Arc::new(oauth::OAuthState::new("http://localhost".to_string())),
        },
        rate_limiter: Arc::new(rate_limiter::RateLimiter::new(RateLimitConfig {
            enabled: true,
            search_rpm: 1,
            store_rpm: 1,
            delete_rpm: 1,
        })),
    };
    build_routes(params)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

fn search(authorization: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri("/v1/search")
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(value) = authorization {
        builder = builder.header(header::AUTHORIZATION, value);
    }
    builder
        .body(Body::from(r#"{"query":"layer order"}"#))
        .expect("request")
}

#[tokio::test]
async fn refused_requests_do_not_spend_rate_limit_budget() {
    let app = app_with_one_search_per_minute();
    for authorization in [None, Some("Bearer wrong"), None, Some("Bearer wrong")] {
        let (status, _) = send(app.clone(), search(authorization)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{authorization:?}");
    }
    let (status, _) = send(app.clone(), search(Some("Bearer admin-token"))).await;
    assert_eq!(status, StatusCode::OK, "the one budgeted search must pass");
    // The budget is real: the second authorised search is limited.
    let (status, _) = send(app, search(Some("Bearer admin-token"))).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}
