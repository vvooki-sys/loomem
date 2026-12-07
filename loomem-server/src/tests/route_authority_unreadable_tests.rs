//! By-id routes over a chunk row the store cannot decode (corruption, an
//! at-rest-encrypted row under a missing key, an incompatible schema). The
//! owner of such a row is unknown, so a non-admin caller is refused and the
//! row is kept; an admin gets exactly the answer it got before the checks
//! (for purge that is the repair path: an admin can still remove the row).
//!
//! The same routes on the caller's own chunk and on a missing id keep the
//! answers they had before the checks, so the ownership rule does not
//! over-refuse.
//!
//! Included from `route_authority_tests.rs` via `#[path]`, so `super::*` is
//! that module (the fixture, the request helper, the http imports).

use super::*;

const BAD_ID: &str = "bad-row";
const BAD_KEY: &[u8] = b"chunk:L0:bad-row";

/// A by-id route, the refusal a non-admin gets for an unreadable target
/// (the status and message of the route's own ownership refusal), and the
/// status an admin gets (unchanged; recorded before the check was added).
struct ByIdCase {
    route: &'static str,
    uri: String,
    body: Option<Value>,
    non_admin: (u16, &'static str),
    admin: u16,
    admin_keeps_row: bool,
}

fn by_id_cases() -> Vec<ByIdCase> {
    let denied = "Access denied: chunk belongs to another stream";
    vec![
        ByIdCase {
            route: "POST /v1/purge/{id}",
            uri: format!("/v1/purge/{BAD_ID}"),
            body: None,
            non_admin: (400, denied),
            admin: 200,
            admin_keeps_row: false,
        },
        ByIdCase {
            route: "POST /v1/delete",
            uri: "/v1/delete".into(),
            body: Some(json!({"id": BAD_ID})),
            non_admin: (400, denied),
            admin: 500,
            admin_keeps_row: true,
        },
        ByIdCase {
            route: "DELETE /api/memories/{id}",
            uri: format!("/api/memories/{BAD_ID}"),
            body: None,
            non_admin: (403, "access denied"),
            admin: 500,
            admin_keeps_row: true,
        },
        ByIdCase {
            route: "GET /v1/memory-chain/{id}",
            uri: format!("/v1/memory-chain/{BAD_ID}"),
            body: None,
            non_admin: (403, "access denied"),
            admin: 500,
            admin_keeps_row: true,
        },
    ]
}

fn plant_unreadable_row(state: &AppState) {
    state
        .store
        .put(BAD_KEY, b"not a chunk row")
        .expect("plant unreadable row");
}

fn row_present(state: &AppState) -> bool {
    state.store.get(BAD_KEY).expect("raw get").is_some()
}

#[tokio::test]
async fn non_admin_is_refused_on_an_unreadable_chunk_and_the_row_is_kept() {
    let (app, _, state) = app_for(non_admin_ctx()).await;
    for c in by_id_cases() {
        plant_unreadable_row(&state);
        let req = request(c.route, &c.uri, c.body.as_ref(), None);
        let (status, text) = send(app.clone(), req).await;
        let text = String::from_utf8_lossy(&text);
        let (code, message) = c.non_admin;
        assert_eq!(status.as_u16(), code, "{}: {text}", c.route);
        assert!(text.contains(message), "{}: {text}", c.route);
        assert!(row_present(&state), "{}: unreadable row removed", c.route);
    }
}

#[tokio::test]
async fn admin_keeps_its_answer_on_an_unreadable_chunk() {
    for c in by_id_cases() {
        let (_, admin, state) = app_for(non_admin_ctx()).await;
        plant_unreadable_row(&state);
        let req = request(c.route, &c.uri, c.body.as_ref(), Some("admin-token"));
        let (status, text) = send(admin, req).await;
        let text = String::from_utf8_lossy(&text);
        assert_eq!(status.as_u16(), c.admin, "{}: {text}", c.route);
        assert_eq!(row_present(&state), c.admin_keeps_row, "{}", c.route);
    }
}

/// A by-id route on the caller's own chunk and on a missing id, with the
/// statuses a non-admin caller got before the ownership checks.
struct OwnCase {
    route: &'static str,
    uri: fn(&str) -> String,
    body: fn(&str) -> Option<Value>,
    own: u16,
    missing: u16,
}

fn own_cases() -> Vec<OwnCase> {
    vec![
        OwnCase {
            route: "GET /v1/memory-chain/{id}",
            uri: |id| format!("/v1/memory-chain/{id}"),
            body: |_| None,
            own: 200,
            missing: 200,
        },
        OwnCase {
            route: "POST /v1/delete",
            uri: |_| "/v1/delete".into(),
            body: |id| Some(json!({"id": id})),
            own: 200,
            missing: 200,
        },
        OwnCase {
            route: "DELETE /api/memories/{id}",
            uri: |id| format!("/api/memories/{id}"),
            body: |_| None,
            own: 200,
            missing: 404,
        },
    ]
}

#[tokio::test]
async fn non_admin_keeps_its_answers_on_own_and_missing_chunks() {
    let mut failures = Vec::new();
    for c in own_cases() {
        for (id, expected) in [(OWN_ID, c.own), ("authz-missing-chunk", c.missing)] {
            let (app, _, _) = app_for(non_admin_ctx()).await;
            let req = request(c.route, &(c.uri)(id), (c.body)(id).as_ref(), None);
            let (status, text) = send(app, req).await;
            if status.as_u16() != expected {
                failures.push(format!(
                    "{} {id}: expected {expected}, got {status} {}",
                    c.route,
                    String::from_utf8_lossy(&text)
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A shared-scope Reader may not purge at all: on an unreadable target it
/// gets the shared-scope refusal (403), as on a readable one, and the row
/// is kept.
#[tokio::test]
async fn shared_reader_purge_of_an_unreadable_chunk_is_the_scope_refusal() {
    let reader = ctx(OWN, UserRole::Reader, KeyScope::Shared, &[]);
    let (app, _, state) = app_for(reader).await;
    plant_unreadable_row(&state);
    let uri = format!("/v1/purge/{BAD_ID}");
    let (status, text) = send(app, request("POST /v1/purge/{id}", &uri, None, None)).await;
    let text = String::from_utf8_lossy(&text);
    assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
    assert!(text.contains("memory_purge requires Admin"), "{text}");
    assert!(row_present(&state), "unreadable row removed");
}
