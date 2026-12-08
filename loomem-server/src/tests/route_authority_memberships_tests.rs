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
//! `check_tool`) and, through it, the route-authority fixture.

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
/// stream. The External router refuses this context with 500
/// (`own_membership_role`), so only the in-process router, which takes a
/// context without the boundary check, still reaches the decisions pinned
/// below.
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

pub(in crate::tests) enum Op {
    Rest(&'static str, &'static str, Value),
    Mcp(&'static str, Value),
}

/// Expected answer: an exact REST status, or an MCP outcome.
#[derive(Clone, Copy, Debug)]
pub(in crate::tests) enum Want {
    Rest(u16),
    Mcp(T),
}

/// What an allowed call must have done to the store.
#[derive(Clone, Copy, Debug)]
pub(in crate::tests) enum Effect {
    /// A chunk with this content now exists in this stream.
    Stored(&'static str, &'static str),
    /// This chunk is gone or marked deleted.
    Deleted(&'static str),
    /// A refusal: the default column family is unchanged.
    Unchanged,
}

pub(in crate::tests) struct MixCase {
    pub(in crate::tests) label: &'static str,
    pub(in crate::tests) caller: fn() -> AuthContext,
    pub(in crate::tests) op: Op,
    pub(in crate::tests) want: Want,
    pub(in crate::tests) effect: Effect,
}

fn mix(
    label: &'static str,
    caller: fn() -> AuthContext,
    op: Op,
    want: Want,
    effect: Effect,
) -> MixCase {
    MixCase {
        label,
        caller,
        op,
        want,
        effect,
    }
}

fn store_op(content: &'static str, stream: Option<&'static str>) -> Op {
    let mut args = json!({ "content": content });
    if let Some(s) = stream {
        args["stream"] = json!(s);
    }
    Op::Mcp("memory_store", args)
}

fn delete_op(id: &'static str, stream: Option<&'static str>) -> Op {
    let mut args = json!({ "chunk_id": id });
    if let Some(s) = stream {
        args["stream"] = json!(s);
    }
    Op::Mcp("memory_delete", args)
}

// §complexity carve-out: declarative table, CC=1
pub(in crate::tests) fn mix_cases() -> Vec<MixCase> {
    use Effect::{Deleted, Stored, Unchanged};
    let (a, b, c) = (
        shared_reader_private_writer as fn() -> AuthContext,
        shared_writer_shared_reader as fn() -> AuthContext,
        admin_role_reader_membership as fn() -> AuthContext,
    );
    let mcp_ok = Want::Mcp(T::Allowed);
    let mcp_no = Want::Mcp(T::Refused);
    vec![
        // (a) The private Writer membership decides over MCP; REST uses the
        // global shared-scope Reader role and refuses.
        mix(
            "a: MCP store on the second stream",
            a,
            store_op("mm-a-store", Some(SECOND)),
            mcp_ok,
            Stored("mm-a-store", SECOND),
        ),
        mix(
            "a: MCP delete on the second stream",
            a,
            delete_op("mm-second", Some(SECOND)),
            mcp_ok,
            Deleted("mm-second"),
        ),
        mix(
            "a: REST store on the second stream",
            a,
            Op::Rest(
                "POST /v1/store",
                "/v1/store",
                json!({"content": "mm-a-rest", "stream": SECOND}),
            ),
            Want::Rest(403),
            Unchanged,
        ),
        mix(
            "a: REST delete of a second-stream chunk",
            a,
            Op::Rest("POST /v1/delete", "/v1/delete", json!({"id": "mm-second"})),
            Want::Rest(403),
            Unchanged,
        ),
        // (b) The shared Reader membership decides over MCP.
        mix(
            "b: MCP store on the second stream",
            b,
            store_op("mm-b-store", Some(SECOND)),
            mcp_no,
            Unchanged,
        ),
        mix(
            "b: MCP delete on the second stream",
            b,
            delete_op("mm-second", Some(SECOND)),
            mcp_no,
            Unchanged,
        ),
        // (c) REST and MCP disagree here; this pins current behaviour, not a
        // design: the global role decides without `stream`, the membership
        // role with it. External refuses the context at the boundary.
        mix(
            "c: REST delete of an own chunk",
            c,
            Op::Rest("POST /v1/delete", "/v1/delete", json!({"id": "mm-own-1"})),
            Want::Rest(200),
            Deleted("mm-own-1"),
        ),
        mix(
            "c: MCP delete without stream",
            c,
            delete_op("mm-own-2", None),
            mcp_ok,
            Deleted("mm-own-2"),
        ),
        mix(
            "c: MCP delete naming its own stream",
            c,
            delete_op("mm-own-3", Some(OWN)),
            mcp_no,
            Unchanged,
        ),
        mix(
            "c: MCP store without stream",
            c,
            store_op("mm-c-store", None),
            mcp_ok,
            Stored("mm-c-store", OWN),
        ),
        mix(
            "c: MCP store naming its own stream",
            c,
            store_op("mm-c-store-own", Some(OWN)),
            mcp_no,
            Unchanged,
        ),
    ]
}

/// The parent fixture for `auth`, plus the chunks the mixed cases target.
pub(in crate::tests) async fn mix_app(auth: AuthContext) -> (axum::Router, Arc<AppState>) {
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

pub(in crate::tests) async fn mcp_session(app: &axum::Router) -> String {
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "memberships-test", "version": "0"}}});
    mcp_post(app, init, None).await.1.expect("session id")
}

/// Runs one case; `Err` says how the answer differs from `want`.
pub(in crate::tests) async fn run_mix(
    app: &axum::Router,
    sid: &str,
    op: &Op,
    want: Want,
) -> Result<(), String> {
    match (op, want) {
        (Op::Rest(route, uri, body), Want::Rest(code)) => {
            let (status, text) = send(app.clone(), request(route, uri, Some(body), None)).await;
            if status.as_u16() == code {
                Ok(())
            } else {
                Err(format!(
                    "expected {code}, got {status} {}",
                    String::from_utf8_lossy(&text)
                ))
            }
        }
        (Op::Mcp(tool, args), Want::Mcp(t)) => {
            let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": {"name": tool, "arguments": args}});
            check_tool(&mcp_post(app, call, Some(sid)).await.0, t)
        }
        _ => Err("transport of the expectation does not match the operation".into()),
    }
}

/// Whether the store shows `effect`; `before` is the default column family
/// before the call.
pub(in crate::tests) fn effect_holds(
    state: &AppState,
    effect: Effect,
    before: &[(Vec<u8>, Vec<u8>)],
) -> bool {
    match effect {
        Effect::Unchanged => before == stored_rows(state).as_slice(),
        Effect::Deleted(id) => state
            .store
            .get_chunk(id)
            .expect("get chunk")
            .is_none_or(|c| c.deleted_at.is_some()),
        Effect::Stored(content, stream) => state
            .store
            .get_all_chunks()
            .expect("all chunks")
            .iter()
            .any(|c| c.stream == stream && c.content == content),
    }
}

#[tokio::test]
async fn mixed_memberships_are_decided_as_today() {
    let mut failures = Vec::new();
    for c in mix_cases() {
        let (app, state) = mix_app((c.caller)()).await;
        let sid = mcp_session(&app).await;
        let before = stored_rows(&state);
        if let Err(why) = run_mix(&app, &sid, &c.op, c.want).await {
            failures.push(format!("{}: {why}", c.label));
        } else if !effect_holds(&state, c.effect, &before) {
            failures.push(format!("{}: store does not show {:?}", c.label, c.effect));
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
    assert!(chunks >= 4, "chunk rows missing from the scan");
    assert!(rows.len() > chunks, "only chunk rows were scanned");
}

/// MCP `memory_profile` with `refresh` for every caller of the parent
/// tables: no role gate refuses it today, and every caller reaches the
/// regeneration, which fails here because the fixture has no model key.
const PROFILE_REFRESH: [T; N] = [T::AllowedButFails(NO_MODEL); N];

/// The profile build's error when no model key is configured.
const NO_MODEL: &str = "Profile generation failed: LLM provider not available";

#[tokio::test]
async fn memory_profile_refresh_is_not_role_gated_today() {
    let mut failures = Vec::new();
    for (i, who) in CALLERS.iter().enumerate() {
        let (app, _, _) = app_for(caller(i)).await;
        let sid = mcp_session(&app).await;
        let call = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "memory_profile", "arguments": {"refresh": true}}});
        let (body, _) = mcp_post(&app, call, Some(&sid)).await;
        if let Err(why) = check_tool(&body, PROFILE_REFRESH[i]) {
            failures.push(format!("[{who}]: {why}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
