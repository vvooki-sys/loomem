//! Callers whose memberships differ from their key in scope or role, and MCP
//! `memory_profile` with `refresh`, for every caller of the parent tables.
//! These pin what happens today; they do not state a design.
//!
//! REST decides by the caller's global role and scope and serves only the
//! caller's primary stream. MCP decides by the global role and scope for the
//! default stream and by the membership's role and source when a call names
//! a `stream` (`resolve_stream_for_call`).
//!
//! Included from `route_authority_roles_tests.rs` via `#[path]`, so
//! `super::*` is that module (the callers, `stored_rows`, `mcp_post`,
//! `gate_refused`) and, through it, the route-authority fixture.

use super::*;

/// A second stream of the caller, held through an extra membership.
const SECOND: &str = "__user_second_c__";

fn with_membership(
    mut auth: AuthContext,
    stream: &str,
    role: UserRole,
    source: KeyScope,
) -> AuthContext {
    auth.memberships.push(StreamMembership {
        stream_id: stream.to_string(),
        role,
        source,
    });
    auth
}

/// (a) Shared-scope Reader that also holds a private Writer membership on a
/// second stream.
fn shared_reader_private_writer() -> AuthContext {
    let base = ctx(OWN, UserRole::Reader, KeyScope::Shared, &[]);
    with_membership(base, SECOND, UserRole::Writer, KeyScope::Private)
}

/// (b) Shared-scope Writer with a shared Reader membership on a second
/// stream.
fn shared_writer_shared_reader() -> AuthContext {
    let base = ctx(OWN, UserRole::Writer, KeyScope::Shared, &[]);
    with_membership(base, SECOND, UserRole::Reader, KeyScope::Shared)
}

/// (c) No admin flag, global role Admin, but a Reader membership on its own
/// stream.
fn admin_role_reader_membership() -> AuthContext {
    AuthContext {
        stream_id: OWN.to_string(),
        user_id: Some("user-a".to_string()),
        is_admin: false,
        role: UserRole::Admin,
        scope: KeyScope::Shared,
        memberships: vec![StreamMembership {
            stream_id: OWN.to_string(),
            role: UserRole::Reader,
            source: KeyScope::Shared,
        }],
    }
}

enum Op {
    Rest(&'static str, &'static str, Value),
    Mcp(&'static str, Value),
}

struct MixCase {
    label: &'static str,
    caller: fn() -> AuthContext,
    op: Op,
    allowed: bool,
}

fn mix(label: &'static str, caller: fn() -> AuthContext, op: Op, allowed: bool) -> MixCase {
    MixCase {
        label,
        caller,
        op,
        allowed,
    }
}

fn mix_cases() -> Vec<MixCase> {
    let (a, b, c) = (
        shared_reader_private_writer as fn() -> AuthContext,
        shared_writer_shared_reader as fn() -> AuthContext,
        admin_role_reader_membership as fn() -> AuthContext,
    );
    vec![
        // (a) The private Writer membership decides over MCP; REST uses the
        // global shared-scope Reader role and refuses.
        mix(
            "a: MCP store on the second stream",
            a,
            Op::Mcp("memory_store", json!({"content": "mm", "stream": SECOND})),
            true,
        ),
        mix(
            "a: MCP delete on the second stream",
            a,
            Op::Mcp(
                "memory_delete",
                json!({"chunk_id": "mm-second", "stream": SECOND}),
            ),
            true,
        ),
        mix(
            "a: REST store on the second stream",
            a,
            Op::Rest(
                "POST /v1/store",
                "/v1/store",
                json!({"content": "mm", "stream": SECOND}),
            ),
            false,
        ),
        mix(
            "a: REST delete of a second-stream chunk",
            a,
            Op::Rest("POST /v1/delete", "/v1/delete", json!({"id": "mm-second"})),
            false,
        ),
        // (b) The shared Reader membership decides over MCP.
        mix(
            "b: MCP store on the second stream",
            b,
            Op::Mcp("memory_store", json!({"content": "mm", "stream": SECOND})),
            false,
        ),
        mix(
            "b: MCP delete on the second stream",
            b,
            Op::Mcp(
                "memory_delete",
                json!({"chunk_id": "mm-second", "stream": SECOND}),
            ),
            false,
        ),
        // (c) REST and MCP disagree here; this pins current behaviour, not a
        // design: the global role decides without `stream`, the membership
        // role with it.
        mix(
            "c: REST delete of an own chunk",
            c,
            Op::Rest("POST /v1/delete", "/v1/delete", json!({"id": "mm-own-1"})),
            true,
        ),
        mix(
            "c: MCP delete without stream",
            c,
            Op::Mcp("memory_delete", json!({"chunk_id": "mm-own-2"})),
            true,
        ),
        mix(
            "c: MCP delete naming its own stream",
            c,
            Op::Mcp(
                "memory_delete",
                json!({"chunk_id": "mm-own-3", "stream": OWN}),
            ),
            false,
        ),
        mix(
            "c: MCP store without stream",
            c,
            Op::Mcp("memory_store", json!({"content": "mm"})),
            true,
        ),
        mix(
            "c: MCP store naming its own stream",
            c,
            Op::Mcp("memory_store", json!({"content": "mm", "stream": OWN})),
            false,
        ),
    ]
}

/// The parent fixture for `auth`, plus the chunks the mixed cases target.
async fn mix_app(auth: AuthContext) -> (axum::Router, Arc<AppState>) {
    let (app, _, state) = app_for(auth).await;
    for (id, stream) in [
        ("mm-second", SECOND),
        ("mm-own-1", OWN),
        ("mm-own-2", OWN),
        ("mm-own-3", OWN),
    ] {
        state
            .store
            .store_chunk(&bf_chunk(id, stream, "mixed target"))
            .expect("seed mixed target");
    }
    (app, state)
}

async fn mcp_session(app: &axum::Router) -> String {
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "memberships-test", "version": "0"}}});
    mcp_post(app, init, None).await.1.expect("session id")
}

/// Runs one case; returns whether it was allowed and the answer's text.
async fn run_mix(app: &axum::Router, sid: &str, op: &Op) -> (bool, String) {
    match op {
        Op::Rest(route, uri, body) => {
            let (status, text) = send(app.clone(), request(route, uri, Some(body), None)).await;
            let text = String::from_utf8_lossy(&text).to_string();
            let refused = status == StatusCode::FORBIDDEN;
            assert!(refused || status.is_success(), "{route}: {status} {text}");
            (!refused, format!("{status} {text}"))
        }
        Op::Mcp(tool, args) => {
            let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": {"name": tool, "arguments": args}});
            let (body, _) = mcp_post(app, call, Some(sid)).await;
            (!gate_refused(&body["result"]), body.to_string())
        }
    }
}

#[tokio::test]
async fn mixed_memberships_are_decided_as_today() {
    let mut failures = Vec::new();
    for c in mix_cases() {
        let (app, state) = mix_app((c.caller)()).await;
        let sid = mcp_session(&app).await;
        let before = stored_rows(&state);
        let (allowed, text) = run_mix(&app, &sid, &c.op).await;
        if allowed != c.allowed {
            failures.push(format!(
                "{}: expected allowed={}, got {text}",
                c.label, c.allowed
            ));
        } else if !allowed && before != stored_rows(&state) {
            failures.push(format!("{}: refused but stored rows changed", c.label));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The comparison of the default column family really covers the stored
/// chunks.
#[tokio::test]
async fn stored_rows_cover_the_chunk_rows() {
    let (_, state) = mix_app(caller(0)).await;
    let rows = stored_rows(&state);
    let chunks = rows
        .iter()
        .filter(|(k, _)| k.starts_with(b"chunk:"))
        .count();
    assert!(chunks >= 4, "chunk rows missing from the keyspace scan");
    assert!(rows.len() > chunks, "only chunk rows were scanned");
}

/// MCP `memory_profile` with `refresh` for every caller of the parent
/// tables: no role gate refuses it today, and every caller reaches the
/// regeneration, which fails here because the fixture has no model key.
const PROFILE_REFRESH: [bool; N] = [true; N];

#[tokio::test]
async fn memory_profile_refresh_is_not_role_gated_today() {
    let mut failures = Vec::new();
    for (i, who) in CALLERS.iter().enumerate() {
        let (app, _, _) = app_for(caller(i)).await;
        let sid = mcp_session(&app).await;
        let call = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "memory_profile", "arguments": {"refresh": true}}});
        let (body, _) = mcp_post(&app, call, Some(&sid)).await;
        let result = &body["result"];
        let is_error = result["isError"] == json!(true);
        let text = result["content"][0]["text"].as_str().unwrap_or_default();
        let regenerated = text.starts_with("Profile generation failed");
        if gate_refused(result) || is_error != PROFILE_REFRESH[i] || !regenerated {
            failures.push(format!(
                "[{who}]: expected isError={}, got {body}",
                PROFILE_REFRESH[i]
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
