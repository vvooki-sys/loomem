//! The shared server fixture writes only under its own temporary directory.
//!
//! Handlers keep files under `storage.data_dir` (profile and manifest caches,
//! the store audit log) and, with `process_diagnostics`, in `memory/audit`
//! relative to the working directory. A fixture that left either alone put
//! files into whichever directory the test binary started from.

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};

use crate::tests::{make_test_app, send};

#[tokio::test]
async fn store_through_the_test_app_writes_its_audit_log_under_the_fixture_directory() {
    let (app, state) = make_test_app();
    let data_dir = state.config.storage.data_dir.clone();
    assert!(
        data_dir.starts_with(std::env::temp_dir()),
        "data_dir must be inside the temporary directory: {data_dir:?}"
    );
    assert!(!state.process_diagnostics);

    let request = Request::builder()
        .method(Method::POST)
        .uri("/v1/store")
        .header(header::AUTHORIZATION, "Bearer admin-token")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            r#"{"content":"fixture files stay in the fixture"}"#,
        ))
        .expect("request");
    let (status, _) = send(app, request).await;
    assert_eq!(status, StatusCode::OK);

    let audit = data_dir.join("audit");
    let files = std::fs::read_dir(&audit).expect("audit directory under data_dir");
    assert_eq!(files.count(), 1, "one audit file in {audit:?}");
}
