use axum::{
    extract::Request,
    http::{header, StatusCode},
    middleware::Next,
    response::Response,
};
pub use loomem_core::storage::UserRole;
use loomem_core::storage::DEFAULT_STREAM_ID;
use subtle::ConstantTimeEq;

/// Which API-key scope resolved the caller. Single-user deployments always
/// authenticate as `Shared` (the one API key); `Private` is kept for the
/// dispatcher's per-stream bookkeeping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyScope {
    Shared,
    Private,
}

/// One stream the caller has access to within the current request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamMembership {
    /// Storage stream id (e.g. `__user_default__`).
    pub stream_id: String,

    /// Effective role ON THIS STREAM. Single user = `UserRole::Admin`.
    pub role: UserRole,

    /// Which auth vector exposed this membership.
    pub source: KeyScope,
}

/// Auth context injected into every request after middleware.
#[derive(Clone, Debug)]
pub struct AuthContext {
    pub stream_id: String,
    pub user_id: Option<String>,
    /// Instance administration granted independently of stream role.
    pub is_admin: bool,
    pub role: UserRole,
    pub scope: KeyScope,
    /// All streams the caller currently has access to. In External mode this
    /// contains exactly one entry whose `stream_id` matches `self.stream_id`,
    /// and that entry's `role` and `source` equal `self.role` and
    /// `self.scope`; no stream id appears twice. [`Self::single_stream`]
    /// builds a context that satisfies these requirements.
    pub memberships: Vec<StreamMembership>,
}

impl AuthContext {
    /// Build an AuthContext for a caller with a single stream membership —
    /// the default/active one. Keeps the `memberships contains stream_id`
    /// invariant trivially.
    ///
    /// Param order: `stream_id`, `role` (effective on that stream), `scope`
    /// (source of access), `user_id`, `is_admin`.
    #[must_use]
    pub fn single_stream(
        stream_id: impl Into<String>,
        role: UserRole,
        scope: KeyScope,
        user_id: Option<String>,
        is_admin: bool,
    ) -> Self {
        let stream_id = stream_id.into();
        let memberships = vec![StreamMembership {
            stream_id: stream_id.clone(),
            role,
            source: scope,
        }];
        Self {
            stream_id,
            user_id,
            is_admin,
            role,
            scope,
            memberships,
        }
    }
}

/// Config passed to middleware via extensions.
#[derive(Clone)]
pub struct AuthConfig {
    /// The single API key. `None` disables auth (local passthrough mode).
    pub admin_token: Option<String>,
}

/// Bearer token auth middleware.
///
/// Single-user model: one API key, passed as `Authorization: Bearer <key>`.
/// When no key is configured, every request passes through as admin
/// (local development mode).
pub async fn auth_middleware(mut request: Request, next: Next) -> Result<Response, StatusCode> {
    let config = request.extensions().get::<AuthConfig>().cloned();

    let bearer = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|s| s.to_string());

    let admin_ctx = || {
        AuthContext::single_stream(
            DEFAULT_STREAM_ID,
            UserRole::Admin,
            KeyScope::Shared,
            None,
            true,
        )
    };

    let Some(config) = config else {
        // No auth config — passthrough (local mode)
        request.extensions_mut().insert(admin_ctx());
        return Ok(next.run(request).await);
    };

    // No token configured → auth disabled
    let Some(ref admin_token) = config.admin_token else {
        request.extensions_mut().insert(admin_ctx());
        return Ok(next.run(request).await);
    };

    match bearer {
        // Audit 2026-07-01 item 4: constant-time comparison so the token
        // cannot be probed byte-by-byte via response timing. `ct_eq` on
        // slices short-circuits only on length, which is not secret here.
        Some(token) if bool::from(token.as_bytes().ct_eq(admin_token.as_bytes())) => {
            request.extensions_mut().insert(admin_ctx());
            Ok(next.run(request).await)
        }
        _ => Err(StatusCode::UNAUTHORIZED),
    }
}

/// Auth middleware of the External mode (`server::AuthMode::External`).
///
/// The host application authenticates the request before it reaches the
/// router and attaches an [`AuthContext`] to its extensions. This layer
/// never reads the `Authorization` header and never creates a context of
/// its own. A request without a context is refused with 401 and logged only
/// at DEBUG (the host logs its own authentication failures). An attached
/// context that is malformed or inconsistent (see [`context_is_well_formed`];
/// the ERROR line's `check` field names the failed check) is a bug in
/// the host, not an unauthenticated caller: it is refused with 500 and
/// logged at ERROR.
pub(crate) async fn require_auth_context_middleware(
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let Some(ctx) = request.extensions().get::<AuthContext>() else {
        tracing::debug!(
            method = %request.method(),
            path = request.uri().path(),
            "refused request without an attached auth context"
        );
        return Err(StatusCode::UNAUTHORIZED);
    };
    if let Err(check) = context_is_well_formed(ctx) {
        tracing::error!(
            target: "audit",
            check,
            "host attached a malformed auth context; request refused"
        );
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }
    Ok(next.run(request).await)
}

/// Check an [`AuthContext`] that came from outside the server. On failure
/// returns the name of the first failed check, in this order:
///
/// 1. `stream_id` — the primary stream id passes [`is_valid_stream_id`]
///    (ids become storage key components);
/// 2. `user_id` — a `user_id`, when set, passes the same key-component rule
///    (it keys the audit log written on purge, `audit:{user_id}:…`);
/// 3. `membership_stream_id` — every membership's stream id passes it too;
/// 4. `memberships_missing_stream_id` — `memberships` contains `stream_id`
///    (the documented invariant);
/// 5. `duplicate_membership_stream_id` — no stream id appears in
///    `memberships` more than once, for any stream (a per-stream decision
///    takes the first matching entry, so a duplicate would make it depend on
///    the order of the list);
/// 6. `own_membership_role` — the membership on the primary stream carries
///    the context's global `role`;
/// 7. `own_membership_source` — the membership on the primary stream carries
///    the context's global `scope` as its `source`.
///
/// Checks 6 and 7 give REST and MCP the same role and scope inputs for
/// primary-stream decisions. The host chooses `is_admin` independently
/// and assigns any role and source to memberships on other streams.
pub(crate) fn context_is_well_formed(ctx: &AuthContext) -> Result<(), &'static str> {
    if !is_valid_stream_id(&ctx.stream_id) {
        return Err("stream_id");
    }
    if ctx
        .user_id
        .as_deref()
        .is_some_and(|u| !is_valid_stream_id(u))
    {
        return Err("user_id");
    }
    if !ctx
        .memberships
        .iter()
        .all(|m| is_valid_stream_id(&m.stream_id))
    {
        return Err("membership_stream_id");
    }
    let Some(own) = ctx
        .memberships
        .iter()
        .find(|m| m.stream_id == ctx.stream_id)
    else {
        return Err("memberships_missing_stream_id");
    };
    if ctx.memberships.len() > 1 && has_duplicate_memberships(&ctx.memberships) {
        return Err("duplicate_membership_stream_id");
    }
    // With duplicates refused, `own` is the only entry for the primary stream.
    if own.role != ctx.role {
        return Err("own_membership_role");
    }
    if own.source != ctx.scope {
        return Err("own_membership_source");
    }
    Ok(())
}

fn has_duplicate_memberships(memberships: &[StreamMembership]) -> bool {
    let mut seen = std::collections::HashSet::with_capacity(memberships.len());
    memberships
        .iter()
        .any(|m| !seen.insert(m.stream_id.as_str()))
}

/// Stream ids become RocksDB key components (e.g. `access:{stream}:…`) matched
/// by byte prefix, so a value containing the `:` separator, whitespace, or
/// control characters could collide across namespaces or escape a prefix
/// (audit F5). Allow the characters real stream ids use — alphanumerics plus
/// `_ - . @` (the last two cover email-shaped `__user_<email>` ids used by
/// multi-user deployments) — and reject everything else, including `:`.
#[must_use]
pub fn is_valid_stream_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'@'))
}

/// Validate that the requested stream belongs to the authenticated user's scope.
/// Admins can access any stream. Regular users can only access their own stream_id.
/// Returns the validated stream, defaulting to auth.stream_id if none requested.
pub fn validate_stream(auth: &AuthContext, requested: Option<&str>) -> Result<String, StatusCode> {
    let stream = requested.unwrap_or(&auth.stream_id);
    if !is_valid_stream_id(stream) {
        tracing::warn!(
            target: "audit",
            "Rejected malformed stream id: user={:?} requested={:?}",
            auth.user_id, stream
        );
        return Err(StatusCode::BAD_REQUEST);
    }
    if auth.is_admin {
        return Ok(stream.to_string());
    }
    if stream == auth.stream_id {
        Ok(stream.to_string())
    } else {
        tracing::warn!(
            target: "audit",
            "Cross-stream access denied: user={:?} requested={} owned={}",
            auth.user_id, stream, auth.stream_id
        );
        Err(StatusCode::FORBIDDEN)
    }
}

/// Validate multiple streams against auth scope. Each must belong to the user.
pub fn validate_streams(
    auth: &AuthContext,
    requested: Option<&[String]>,
) -> Result<Option<Vec<String>>, StatusCode> {
    match requested {
        None => Ok(Some(vec![auth.stream_id.clone()])),
        Some(streams) => {
            for s in streams {
                validate_stream(auth, Some(s))?;
            }
            Ok(Some(streams.to_vec()))
        }
    }
}

// Legacy wrapper type — kept for backward compat with existing code
#[allow(dead_code)] // backward-compat wrapper; referenced by future token-based auth paths
#[derive(Clone)]
pub struct AuthToken(pub String);

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use axum::routing::get;
    use axum::Router;
    use tower::ServiceExt;

    async fn echo_ctx(ctx: Option<axum::Extension<AuthContext>>) -> String {
        match ctx {
            Some(axum::Extension(c)) => format!(
                "stream={} admin={} role={:?}",
                c.stream_id, c.is_admin, c.role
            ),
            None => "no-ctx".to_string(),
        }
    }

    fn app(cfg: AuthConfig) -> Router {
        Router::new().route("/probe", get(echo_ctx)).route_layer({
            let ac = cfg;
            axum::middleware::from_fn(
                move |mut req: axum::extract::Request, next: axum::middleware::Next| {
                    req.extensions_mut().insert(ac.clone());
                    auth_middleware(req, next)
                },
            )
        })
    }

    fn req(path: &str, token: Option<&str>) -> Request<Body> {
        let mut b = Request::builder().uri(path);
        if let Some(t) = token {
            b = b.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        b.body(Body::empty()).unwrap()
    }

    #[tokio::test]
    async fn valid_token_passes_as_admin() {
        let app = app(AuthConfig {
            admin_token: Some("secret".into()),
        });
        let resp = app.oneshot(req("/probe", Some("secret"))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn invalid_token_rejected() {
        let app = app(AuthConfig {
            admin_token: Some("secret".into()),
        });
        let resp = app.oneshot(req("/probe", Some("wrong"))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    // Audit 2026-07-01 item 4: comparison is constant-time; a same-length
    // wrong token must still be rejected (401), same as before.
    #[tokio::test]
    async fn same_length_wrong_token_rejected() {
        let app = app(AuthConfig {
            admin_token: Some("secret".into()),
        });
        let resp = app.oneshot(req("/probe", Some("secreX"))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn missing_token_rejected_when_configured() {
        let app = app(AuthConfig {
            admin_token: Some("secret".into()),
        });
        let resp = app.oneshot(req("/probe", None)).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn passthrough_when_no_token_configured() {
        let app = app(AuthConfig { admin_token: None });
        let resp = app.oneshot(req("/probe", None)).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    fn external_app() -> Router {
        Router::new()
            .route("/probe", get(echo_ctx))
            .route_layer(axum::middleware::from_fn(require_auth_context_middleware))
    }

    #[tokio::test]
    async fn external_layer_refuses_request_without_context() {
        let resp = external_app().oneshot(req("/probe", None)).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn external_layer_ignores_authorization_header() {
        let resp = external_app()
            .oneshot(req("/probe", Some("any-token")))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn external_layer_passes_attached_context_through_unchanged() {
        let mut request = req("/probe", None);
        request.extensions_mut().insert(AuthContext::single_stream(
            "host_stream",
            UserRole::Admin,
            KeyScope::Shared,
            None,
            true,
        ));
        let resp = external_app().oneshot(request).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"stream=host_stream admin=true role=Admin");
    }

    fn host_ctx(stream: &str) -> AuthContext {
        AuthContext::single_stream(stream, UserRole::Admin, KeyScope::Shared, None, true)
    }

    #[tokio::test]
    async fn external_layer_refuses_malformed_context_with_500() {
        let mut request = req("/probe", None);
        request.extensions_mut().insert(host_ctx("access:evil"));
        let resp = external_app().oneshot(request).await.unwrap();
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn well_formed_context_passes() {
        assert_eq!(context_is_well_formed(&host_ctx("host_stream")), Ok(()));
    }

    #[test]
    fn context_with_malformed_stream_id_is_refused() {
        // Built by hand: `single_stream` would copy the id into memberships.
        let mut ctx = host_ctx("host_stream");
        ctx.stream_id = "access:evil".into();
        assert_eq!(context_is_well_formed(&ctx), Err("stream_id"));
        assert_eq!(context_is_well_formed(&host_ctx("")), Err("stream_id"));
    }

    #[test]
    fn context_with_malformed_user_id_is_refused() {
        let mut ctx = host_ctx("host_stream");
        for bad in ["", "a:b", "has space", &"u".repeat(129)] {
            ctx.user_id = Some(bad.to_string());
            assert_eq!(context_is_well_formed(&ctx), Err("user_id"), "{bad:?}");
        }
        ctx.user_id = Some("host-caller.1@example.com".into());
        assert_eq!(context_is_well_formed(&ctx), Ok(()));
    }

    #[test]
    fn context_with_malformed_membership_is_refused() {
        let mut ctx = host_ctx("host_stream");
        ctx.memberships.push(StreamMembership {
            stream_id: "bad id".into(),
            role: UserRole::Admin,
            source: KeyScope::Shared,
        });
        assert_eq!(context_is_well_formed(&ctx), Err("membership_stream_id"));
    }

    #[test]
    fn context_whose_memberships_miss_stream_id_is_refused() {
        let mut ctx = host_ctx("host_stream");
        ctx.memberships[0].stream_id = "other_stream".into();
        assert_eq!(
            context_is_well_formed(&ctx),
            Err("memberships_missing_stream_id")
        );
        ctx.memberships.clear();
        assert_eq!(
            context_is_well_formed(&ctx),
            Err("memberships_missing_stream_id")
        );
    }

    const ROLES: [UserRole; 3] = [UserRole::Reader, UserRole::Writer, UserRole::Admin];
    const SCOPES: [KeyScope; 2] = [KeyScope::Shared, KeyScope::Private];

    /// Global `role`/`scope` from the arguments, own membership role `own`
    /// with source equal to the scope.
    fn ctx_with_own_role(
        global: UserRole,
        own: UserRole,
        scope: KeyScope,
        admin: bool,
    ) -> AuthContext {
        let mut ctx = AuthContext::single_stream("host_stream", global, scope, None, admin);
        ctx.memberships[0].role = own;
        ctx
    }

    /// The 18-row matrix (3 global roles × 3 own-membership roles × 2
    /// scopes): the 12 off-diagonal rows are refused, the 6 diagonal rows are
    /// accepted, and `is_admin` changes neither outcome.
    #[test]
    fn own_membership_role_matrix_refuses_12_and_accepts_6() {
        let (mut refused, mut accepted) = (0, 0);
        for global in ROLES {
            for own in ROLES {
                for scope in SCOPES {
                    let expected = if global == own {
                        accepted += 1;
                        Ok(())
                    } else {
                        refused += 1;
                        Err("own_membership_role")
                    };
                    for admin in [false, true] {
                        let ctx = ctx_with_own_role(global, own, scope, admin);
                        assert_eq!(
                            context_is_well_formed(&ctx),
                            expected,
                            "global={global:?} own={own:?} scope={scope:?} is_admin={admin}"
                        );
                    }
                }
            }
        }
        assert_eq!((refused, accepted), (12, 6));
    }

    #[test]
    fn own_membership_source_mismatch_is_refused_both_ways() {
        for role in ROLES {
            for (scope, source) in [
                (KeyScope::Shared, KeyScope::Private),
                (KeyScope::Private, KeyScope::Shared),
            ] {
                for admin in [false, true] {
                    let mut ctx =
                        AuthContext::single_stream("host_stream", role, scope, None, admin);
                    ctx.memberships[0].source = source;
                    assert_eq!(
                        context_is_well_formed(&ctx),
                        Err("own_membership_source"),
                        "role={role:?} scope={scope:?} source={source:?} is_admin={admin}"
                    );
                }
            }
        }
    }

    #[test]
    fn own_membership_role_is_reported_before_source() {
        let mut ctx = ctx_with_own_role(UserRole::Admin, UserRole::Reader, KeyScope::Shared, true);
        ctx.memberships[0].source = KeyScope::Private;
        assert_eq!(context_is_well_formed(&ctx), Err("own_membership_role"));
    }

    #[test]
    fn earlier_checks_win_over_own_membership_checks() {
        // Inconsistent own membership in every case below; the earlier
        // structural failure is still the one reported.
        let base = || ctx_with_own_role(UserRole::Admin, UserRole::Reader, KeyScope::Shared, true);

        let mut ctx = base();
        ctx.stream_id = "access:evil".into();
        assert_eq!(context_is_well_formed(&ctx), Err("stream_id"));

        let mut ctx = base();
        ctx.user_id = Some("a:b".into());
        assert_eq!(context_is_well_formed(&ctx), Err("user_id"));

        let mut ctx = base();
        ctx.memberships.push(StreamMembership {
            stream_id: "bad id".into(),
            role: UserRole::Admin,
            source: KeyScope::Shared,
        });
        assert_eq!(context_is_well_formed(&ctx), Err("membership_stream_id"));

        let mut ctx = base();
        ctx.memberships[0].stream_id = "other_stream".into();
        assert_eq!(
            context_is_well_formed(&ctx),
            Err("memberships_missing_stream_id")
        );

        let mut ctx = base();
        let dup = ctx.memberships[0].clone();
        ctx.memberships.push(dup);
        assert_eq!(
            context_is_well_formed(&ctx),
            Err("duplicate_membership_stream_id")
        );
    }

    #[test]
    fn duplicate_membership_stream_ids_are_refused_for_any_stream() {
        let other = |role| StreamMembership {
            stream_id: "other_stream".into(),
            role,
            source: KeyScope::Shared,
        };

        // Own stream listed twice: an identical copy, a disagreeing later copy
        // (the first entry alone is consistent), and a disagreeing first copy.
        let mut ctx = host_ctx("host_stream");
        let same = ctx.memberships[0].clone();
        ctx.memberships.push(same);
        assert_eq!(
            context_is_well_formed(&ctx),
            Err("duplicate_membership_stream_id")
        );

        let mut ctx = host_ctx("host_stream");
        let mut later = ctx.memberships[0].clone();
        later.role = UserRole::Reader;
        ctx.memberships.push(later);
        assert_eq!(
            context_is_well_formed(&ctx),
            Err("duplicate_membership_stream_id")
        );

        let mut ctx = host_ctx("host_stream");
        let mut first = ctx.memberships[0].clone();
        first.role = UserRole::Reader;
        ctx.memberships.insert(0, first);
        assert_eq!(
            context_is_well_formed(&ctx),
            Err("duplicate_membership_stream_id")
        );

        // Another stream listed twice, identical or not.
        for second in [UserRole::Writer, UserRole::Reader] {
            let mut ctx = host_ctx("host_stream");
            ctx.memberships.push(other(UserRole::Writer));
            ctx.memberships.push(other(second));
            assert_eq!(
                context_is_well_formed(&ctx),
                Err("duplicate_membership_stream_id"),
                "second={second:?}"
            );
        }
    }

    #[test]
    fn memberships_on_other_streams_take_any_role_and_source() {
        for global in ROLES {
            for scope in SCOPES {
                let mut ctx = AuthContext::single_stream("host_stream", global, scope, None, false);
                let mut n = 0;
                for role in ROLES {
                    for source in SCOPES {
                        n += 1;
                        ctx.memberships.push(StreamMembership {
                            stream_id: format!("other_stream_{n}"),
                            role,
                            source,
                        });
                    }
                }
                assert_eq!(
                    context_is_well_formed(&ctx),
                    Ok(()),
                    "global={global:?} scope={scope:?}"
                );
            }
        }
    }

    #[test]
    fn role_admin_without_admin_flag_is_accepted() {
        for scope in SCOPES {
            let ctx =
                AuthContext::single_stream("host_stream", UserRole::Admin, scope, None, false);
            assert_eq!(context_is_well_formed(&ctx), Ok(()), "scope={scope:?}");
        }
    }

    #[tokio::test]
    async fn stock_auth_middleware_builds_one_consistent_membership() {
        async fn probe(axum::Extension(ctx): axum::Extension<AuthContext>) {
            assert_eq!(ctx.memberships.len(), 1);
            assert_eq!(context_is_well_formed(&ctx), Ok(()));
        }

        let stock = Router::new()
            .route("/probe", get(probe))
            .route_layer(axum::middleware::from_fn(auth_middleware));
        for config in [None, Some(None), Some(Some("test-key"))] {
            let mut request = req("/probe", config.flatten());
            if let Some(admin_token) = config {
                request.extensions_mut().insert(AuthConfig {
                    admin_token: admin_token.map(str::to_owned),
                });
            }
            let response = stock.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
        }
    }

    #[test]
    fn single_stream_contexts_pass_every_check() {
        for role in ROLES {
            for scope in SCOPES {
                for admin in [false, true] {
                    let ctx = AuthContext::single_stream("host_stream", role, scope, None, admin);
                    assert_eq!(ctx.memberships.len(), 1);
                    assert_eq!(context_is_well_formed(&ctx), Ok(()));
                }
            }
        }
    }

    #[tokio::test]
    async fn external_layer_refuses_inconsistent_context_with_500() {
        let mut request = req("/probe", None);
        request.extensions_mut().insert(ctx_with_own_role(
            UserRole::Admin,
            UserRole::Reader,
            KeyScope::Shared,
            true,
        ));
        let resp = external_app().oneshot(request).await.unwrap();
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn validate_stream_admin_any() {
        let ctx = AuthContext::single_stream(
            DEFAULT_STREAM_ID,
            UserRole::Admin,
            KeyScope::Shared,
            None,
            true,
        );
        assert_eq!(
            validate_stream(&ctx, Some("other_stream")).unwrap(),
            "other_stream"
        );
    }

    #[test]
    fn validate_stream_non_admin_own_only() {
        let ctx = AuthContext::single_stream(
            "my_stream",
            UserRole::Writer,
            KeyScope::Shared,
            Some("u1".into()),
            false,
        );
        assert_eq!(validate_stream(&ctx, None).unwrap(), "my_stream");
        assert_eq!(
            validate_stream(&ctx, Some("my_stream")).unwrap(),
            "my_stream"
        );
        assert_eq!(
            validate_stream(&ctx, Some("other")).unwrap_err(),
            StatusCode::FORBIDDEN
        );
    }

    #[test]
    fn single_stream_invariant_holds() {
        let ctx = AuthContext::single_stream(
            DEFAULT_STREAM_ID,
            UserRole::Admin,
            KeyScope::Shared,
            None,
            true,
        );
        assert!(ctx.memberships.iter().any(|m| m.stream_id == ctx.stream_id));
    }

    #[test]
    fn stream_id_charset_accepts_real_and_rejects_malformed() {
        // Every stream-id shape actually used by the system/clients passes.
        assert!(is_valid_stream_id("__user_default__"));
        assert!(is_valid_stream_id("__shared_team__"));
        assert!(is_valid_stream_id("__project_alpha__"));
        assert!(is_valid_stream_id("acme-jane-doe"));
        assert!(is_valid_stream_id("001"));
        assert!(is_valid_stream_id("550e8400-e29b-41d4-a716-446655440000"));
        assert!(is_valid_stream_id("__user_jane.doe@example.com"));
        // Malformed: empty, colon (prefix escape), whitespace, control, overlong.
        assert!(!is_valid_stream_id(""));
        assert!(!is_valid_stream_id("access:evil"));
        assert!(!is_valid_stream_id("has space"));
        assert!(!is_valid_stream_id("bad\nnewline"));
        assert!(!is_valid_stream_id(&"x".repeat(129)));
    }

    #[test]
    fn validate_stream_rejects_malformed_id() {
        let ctx = AuthContext::single_stream(
            DEFAULT_STREAM_ID,
            UserRole::Admin,
            KeyScope::Shared,
            None,
            true,
        );
        // Even an admin (who may target any stream) cannot pass a colon-bearing id.
        assert_eq!(
            validate_stream(&ctx, Some("access:evil")).unwrap_err(),
            StatusCode::BAD_REQUEST
        );
    }
}
