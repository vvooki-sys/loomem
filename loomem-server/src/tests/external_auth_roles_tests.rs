//! The shared-scope role table of `route_authority::roles`, end to end in
//! `AuthMode::External`: for each of its seven callers, the real
//! `api_router` (auth and rate-limit layers, tracing) serves the roles
//! fixture, with the caller's context attached by an outer layer as a host
//! would. Every protected route and every MCP tool must give the answer the
//! table expects for that caller, and a refused request must leave every
//! stored row as it was; the mixed-membership table runs the same way. The
//! tables and their checks are reused, not copied.
//!
//! Included from `external_auth_tests.rs` via `#[path]`, so `super::*` is
//! that module (`host_app`, `request`, `api_router`, the http imports).

use super::*;
use crate::tests::route_authority::{roles, OWN, OWN_ID};

/// Caller `i` of the roles table over the roles fixture, through the
/// External router with the caller's context attached by an outer layer.
async fn external_roles_app(i: usize) -> (axum::Router, Arc<AppState>) {
    let (_, state) = roles::roles_app(i).await;
    let external = api_router(state.clone(), AuthMode::External).expect("external router");
    (host_app(external, roles::caller(i)), state)
}

#[tokio::test]
async fn external_mode_holds_shared_scope_roles_on_every_route() {
    let mut failures = Vec::new();
    for (i, who) in roles::CALLERS.iter().enumerate() {
        let (app, state) = external_roles_app(i).await;
        for c in roles::role_cases() {
            let expect = c.expect[i];
            failures.extend(roles::check_role_case(&app, &state, &c, who, expect).await);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Every MCP tool for every caller, judged by the roles table's
/// `check_tool`: an allowed cell needs a JSON-RPC result that is not an
/// error, a denial needs its exact text, and a refusal or denial changes
/// no stored row.
#[tokio::test]
async fn external_mode_holds_shared_scope_roles_on_every_mcp_tool() {
    use roles::tools::{role_tool_args, TOOL_ROLES};
    let mut failures = Vec::new();
    for (i, who) in roles::CALLERS.iter().enumerate() {
        let (app, state) = external_roles_app(i).await;
        let sid = roles::memberships::mcp_session(&app).await;
        for (n, (name, expect)) in TOOL_ROLES.iter().enumerate() {
            let before = roles::stored_rows(&state);
            let call = json!({"jsonrpc": "2.0", "id": 10 + n, "method": "tools/call",
                "params": {"name": name, "arguments": role_tool_args(name)}});
            let (body, _) = roles::mcp_post(&app, call, Some(&sid)).await;
            let want = expect[i];
            let refused = matches!(want, roles::T::Refused | roles::T::Denied(_));
            if let Err(why) = roles::check_tool(&body, want) {
                failures.push(format!("{name} [{who}]: {why}"));
            } else if refused && before != roles::stored_rows(&state) {
                failures.push(format!("{name} [{who}]: refused but stored rows changed"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The mixed-membership table (callers whose memberships differ from their
/// key in scope or role) through the External router. Cases (a) and (b)
/// differ only on a second stream, which the boundary does not compare:
/// the same answer per case, and the same effect on the store. Case (c)
/// holds a Reader membership on its own stream under a global Admin role,
/// which External refuses as inconsistent: 500 for each of its operations,
/// before any session exists, with no stored row changed.
#[tokio::test]
async fn external_mode_holds_mixed_membership_decisions() {
    use roles::memberships::{effect_holds, mcp_session, mix_app, mix_cases, run_mix, Op};
    let (mut admitted, mut refused) = (0, 0);
    let mut failures = Vec::new();
    for c in mix_cases() {
        let (_, state) = mix_app((c.caller)()).await;
        let external = api_router(state.clone(), AuthMode::External).expect("external router");
        let app = host_app(external, (c.caller)());
        let before = roles::stored_rows(&state);
        if c.label.starts_with("c:") {
            refused += 1;
            assert_eq!(
                crate::auth::context_is_well_formed(&(c.caller)()),
                Err("own_membership_role"),
                "{}",
                c.label
            );
            let req = match &c.op {
                Op::Rest(route, uri, body) => {
                    let method = route.split_once(' ').expect("METHOD /path").0;
                    let method = Method::from_bytes(method.as_bytes()).expect("method");
                    request(method, uri, None, body)
                }
                Op::Mcp(tool, args) => request(
                    Method::POST,
                    "/mcp",
                    None,
                    &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                            "params": {"name": tool, "arguments": args}}),
                ),
            };
            let (status, body) = send(app, req).await;
            if status != StatusCode::INTERNAL_SERVER_ERROR {
                failures.push(format!(
                    "{}: expected 500, got {status} {}",
                    c.label,
                    String::from_utf8_lossy(&body)
                ));
            } else if before != roles::stored_rows(&state) {
                failures.push(format!("{}: refused but stored rows changed", c.label));
            }
            continue;
        }
        admitted += 1;
        let sid = mcp_session(&app).await;
        if let Err(why) = run_mix(&app, &sid, &c.op, c.want).await {
            failures.push(format!("{}: {why}", c.label));
        } else if !effect_holds(&state, c.effect, &before) {
            failures.push(format!("{}: store does not show {:?}", c.label, c.effect));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!((admitted, refused), (6, 5), "cases (a)+(b) and (c)");
}

/// An inconsistent context is refused before MCP opens a session: the
/// `initialize` call itself gets 500.
#[tokio::test]
async fn external_mode_refuses_mcp_initialize_for_inconsistent_context() {
    // Caller 0 is a private-scope Writer with one membership, on its own
    // stream; give that membership the other source.
    let mut ctx = roles::caller(0);
    assert_eq!(ctx.scope, KeyScope::Private);
    ctx.memberships[0].source = KeyScope::Shared;
    assert_eq!(
        crate::auth::context_is_well_formed(&ctx),
        Err("own_membership_source")
    );
    let (_, state) = roles::roles_app(0).await;
    let external = api_router(state.clone(), AuthMode::External).expect("external router");
    let app = host_app(external, ctx);
    let before = roles::stored_rows(&state);
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "external-consistency-test", "version": "0"}}});
    let (status, body) = send(app, request(Method::POST, "/mcp", None, &init)).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body:?}");
    assert_eq!(before, roles::stored_rows(&state));
}

/// The two cases a review of this mode found, spelled out: a shared-scope
/// Reader may not overwrite a memory, and a shared-scope Reader or Writer
/// may not purge a namespace. Each is refused with 403 and changes no row.
#[tokio::test]
async fn external_mode_shared_reader_and_writer_cannot_overwrite_or_purge() {
    const SHARED_READER: usize = 1;
    const SHARED_WRITER: usize = 2;
    assert_eq!(roles::CALLERS[SHARED_READER], "shared Reader");
    assert_eq!(roles::CALLERS[SHARED_WRITER], "shared Writer");

    let (app, state) = external_roles_app(SHARED_READER).await;
    let before = roles::stored_rows(&state);
    let overwrite = request(
        Method::PUT,
        &format!("/api/memories/{OWN_ID}"),
        None,
        &json!({"content": "overwritten by a shared-scope Reader"}),
    );
    let (status, body) = send(app, overwrite).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body:?}");
    assert_eq!(before, roles::stored_rows(&state), "memory changed");

    for who in [SHARED_READER, SHARED_WRITER] {
        let (app, state) = external_roles_app(who).await;
        let before = roles::stored_rows(&state);
        let purges = [
            (
                "/v1/purge-namespace",
                json!({"stream": OWN, "confirmed": true}),
            ),
            ("/api/namespace/own/purge", json!({"confirm": true})),
        ];
        for (path, purge) in purges {
            let (status, body) = send(app.clone(), request(Method::POST, path, None, &purge)).await;
            let caller = roles::CALLERS[who];
            assert_eq!(status, StatusCode::FORBIDDEN, "{caller} {path}: {body:?}");
            assert_eq!(before, roles::stored_rows(&state), "{caller} {path}");
        }
        let own = state
            .store
            .get_chunk_scoped(OWN_ID, OWN)
            .expect("read chunk");
        assert!(own.is_some(), "the stream's rows must survive");
    }
}
