//! Password login, hardened session cookie, CSRF-protected logout, and the
//! authenticated dashboard landing page.

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::Router;

use argon2::{Argon2, PasswordHash, PasswordVerifier};
use axum::extract::{FromRequestParts, Request, State};
use axum::http::header::RETRY_AFTER;
use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use serde::Deserialize;

use crate::config::RuntimeConfig;
use crate::db::SessionStore;
use crate::db::models::{self, SessionRow};
use crate::i18n::{AdminCopy, Locale};

use super::super::AppState;
use super::super::middleware::rate_check;
use super::super::templates::{HtmlTemplate, accent_css};

/// `Secure` cookies are only stored by browsers over HTTPS. Bookie ships
/// plain-HTTP bindings by default, where a hardcoded `Secure` makes admin
/// login silently impossible (the cookie is dropped, no error shown). The
/// flag follows the configured public URL scheme instead.
fn cookie_secure_flag(cfg: &RuntimeConfig) -> &'static str {
    if cfg.server.base_url.starts_with("https://") {
        "Secure; "
    } else {
        ""
    }
}

/// Verify a plaintext password against the configured Argon2 PHC.
#[must_use]
pub fn verify_admin_password(encoded: &str, password: &str) -> bool {
    let Ok(hash) = PasswordHash::new(encoded) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &hash)
        .is_ok()
}

/// Verify BOTH the admin username and password against the configured
/// credentials. Fail-closed and oracle-resistant:
///
/// - A blank configured username DISABLES admin login entirely (old configs
///   that only set `password_hash` must not stay accessible — the operator
///   must intentionally configure a username).
/// - The username comparison runs on SHA-256 digests (fixed 64-char hex) via
///   `constant_time_eq`, so the raw byte-compare length leak cannot reveal
///   the configured username's length through timing.
/// - The Argon2id password verify ALWAYS runs, even when the username is
///   wrong or the config is disabled — skipping it would create a measurable
///   timing difference between "wrong username" and "wrong password".
#[must_use]
pub fn verify_admin_credentials(
    encoded_hash: &str,
    expected_username: &str,
    submitted_username: &str,
    submitted_password: &str,
) -> bool {
    if expected_username.trim().is_empty() {
        // Fail closed: no username configured → admin login disabled.
        // Still run a dummy Argon2 verify so the response time does not
        // reveal that the username gate (not the password) rejected.
        let _ = verify_admin_password(encoded_hash, submitted_password);
        return false;
    }
    let username_ok = constant_time_eq(
        models::sha256_hex(expected_username).as_bytes(),
        models::sha256_hex(submitted_username).as_bytes(),
    );
    let password_ok = verify_admin_password(encoded_hash, submitted_password);
    username_ok && password_ok
}

pub const SESSION_COOKIE: &str = "bookie_admin";
pub const CSRF_COOKIE: &str = "bookie_csrf";
pub const SESSION_TTL_HOURS: i64 = 8;

#[derive(Template)]
#[template(path = "admin/login.html")]
struct LoginView {
    accent_css: String,
    error: bool,
    // Empty on the login page: the shell hides nav + logout without a session.
    csrf_token: String,
    nav_active: &'static str,
    /// Shell + login copy table for the request locale (i18n lot).
    t: &'static AdminCopy,
}

#[derive(Template)]
#[template(path = "admin/dashboard.html")]
struct DashboardView {
    accent_css: String,
    csrf_token: String,
    nav_active: &'static str,
    /// Shell copy table for the request locale (i18n lot).
    t: &'static AdminCopy,
}

#[derive(Deserialize)]
struct LoginForm {
    username: String,
    password: String,
}

#[derive(Deserialize)]
struct CsrfForm {
    csrf: String,
}

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/admin/login",
            get(login_page)
                .post(login)
                .route_layer(axum::middleware::from_fn_with_state(
                    state.clone(),
                    login_rate_limit,
                )),
        )
        .route(
            "/admin/logout",
            post(logout).route_layer(axum::middleware::from_fn_with_state(
                state.clone(),
                authenticate,
            )),
        )
        .route(
            "/admin",
            get(dashboard).route_layer(axum::middleware::from_fn_with_state(
                state.clone(),
                authenticate,
            )),
        )
}

async fn login_page(
    State(state): State<AppState>,
    Extension(locale): Extension<Locale>,
) -> Response {
    HtmlTemplate(LoginView {
        accent_css: accent_css(&state.cfg.server.accent_color),
        error: false,
        csrf_token: String::new(),
        nav_active: "login",
        t: locale.admin_copy(),
    })
    .into_response()
}

async fn login_rate_limit(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    if request.method() != axum::http::Method::POST {
        return next.run(request).await;
    }
    let key = super::super::middleware::hash_ip(&super::super::middleware::client_ip(
        &request,
        &state.cfg.server,
    ));
    request.extensions_mut().insert(LoginClientKey(key.clone()));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    if let Some(retry_after) = rate_check(&state.login_rate.map, &key, now, 5, 60).err() {
        let mut response =
            (StatusCode::TOO_MANY_REQUESTS, "Too many login attempts.").into_response();
        if let Ok(value) = HeaderValue::from_str(&retry_after.to_string()) {
            response.headers_mut().insert(RETRY_AFTER, value);
        }
        return response;
    }
    next.run(request).await
}

#[derive(Clone)]
struct LoginClientKey(String);

impl<S> FromRequestParts<S> for LoginClientKey
where
    S: Send + Sync,
{
    type Rejection = StatusCode;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<Self>()
            .cloned()
            .ok_or(StatusCode::INTERNAL_SERVER_ERROR)
    }
}

async fn login(
    State(state): State<AppState>,
    key: LoginClientKey,
    Extension(locale): Extension<Locale>,
    Form(form): Form<LoginForm>,
) -> Response {
    if !verify_admin_credentials(
        state.cfg.admin.password_hash.expose(),
        &state.cfg.admin.username,
        &form.username,
        &form.password,
    ) {
        return (
            StatusCode::UNAUTHORIZED,
            HtmlTemplate(LoginView {
                accent_css: accent_css(&state.cfg.server.accent_color),
                error: true,
                csrf_token: String::new(),
                nav_active: "login",
                t: locale.admin_copy(),
            }),
        )
            .into_response();
    }

    state
        .login_rate
        .map
        .lock()
        .expect("login rate mutex poisoned")
        .remove(&key.0);
    let issued = match SessionStore::new(state.store.pool().clone())
        .create((state.clock)())
        .await
    {
        Ok(issued) => issued,
        Err(error) => {
            tracing::error!(error = %error, "admin session creation failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let mut response = Redirect::to("/admin").into_response();
    let secure = cookie_secure_flag(&state.cfg);
    for cookie in [
        format!(
            "{SESSION_COOKIE}={}; Max-Age={}; Path=/; HttpOnly; {secure}SameSite=Strict",
            issued.token,
            SESSION_TTL_HOURS * 3600
        ),
        // The CSRF secret is readable by the same-origin page so it can be
        // submitted in forms; it is deliberately NOT HttpOnly. The session
        // cookie remains HttpOnly and only its hash is stored in SQLite.
        format!(
            "{CSRF_COOKIE}={}; Max-Age={}; Path=/; {secure}SameSite=Strict",
            issued.csrf_token,
            SESSION_TTL_HOURS * 3600
        ),
    ] {
        if let Ok(value) = HeaderValue::from_str(&cookie) {
            response.headers_mut().append(SET_COOKIE, value);
        }
    }
    response
}

async fn dashboard(State(state): State<AppState>, session: AdminSession) -> Response {
    HtmlTemplate(DashboardView {
        accent_css: accent_css(&state.cfg.server.accent_color),
        csrf_token: session.csrf_token,
        nav_active: "dashboard",
        t: session.locale.admin_copy(),
    })
    .into_response()
}

async fn logout(
    State(state): State<AppState>,
    session: AdminSession,
    Form(form): Form<CsrfForm>,
) -> Response {
    if !constant_time_eq(
        models::sha256_hex(&form.csrf).as_bytes(),
        session.row.csrf_hash.as_bytes(),
    ) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Err(error) = SessionStore::new(state.store.pool().clone())
        .destroy(&session.token)
        .await
    {
        tracing::error!(error = %error, "admin logout failed");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let mut response = Redirect::to("/admin/login").into_response();
    let secure = cookie_secure_flag(&state.cfg);
    for cookie in [
        format!("{SESSION_COOKIE}=; Max-Age=0; Path=/; HttpOnly; {secure}SameSite=Strict"),
        format!("{CSRF_COOKIE}=; Max-Age=0; Path=/; {secure}SameSite=Strict"),
    ] {
        if let Ok(value) = HeaderValue::from_str(&cookie) {
            response.headers_mut().append(SET_COOKIE, value);
        }
    }
    response
}

/// Authenticated request context inserted by `authenticate`.
#[derive(Clone)]
pub struct AdminSession {
    pub token: String,
    pub csrf_token: String,
    pub row: SessionRow,
    /// Request locale resolved by the outermost `locale` middleware and
    /// copied here so every authenticated admin view renders its shell copy
    /// from `locale.admin_copy()` without re-parsing cookies (i18n lot).
    pub locale: Locale,
}

impl<S> FromRequestParts<S> for AdminSession
where
    S: Send + Sync,
{
    type Rejection = StatusCode;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .remove::<Self>()
            .ok_or(StatusCode::UNAUTHORIZED)
    }
}

pub async fn authenticate(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let token = cookie_value(request.headers(), SESSION_COOKIE).map(str::to_string);
    let csrf_token = cookie_value(request.headers(), CSRF_COOKIE).map(str::to_string);
    let (Some(token), Some(csrf_token)) = (token, csrf_token) else {
        return unauthenticated(request);
    };
    let row = match SessionStore::new(state.store.pool().clone())
        .validate(&token, (state.clock)())
        .await
    {
        Ok(Some(row)) => row,
        Ok(None) => return unauthenticated(request),
        Err(error) => {
            tracing::error!(error = %error, "admin session validation failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    // The outermost `locale` middleware has already resolved the request
    // locale into the extensions; copy it into the session context so every
    // admin view shares the one resolution point (i18n lot).
    let locale = request
        .extensions()
        .get::<Locale>()
        .copied()
        .unwrap_or_default();
    request.extensions_mut().insert(AdminSession {
        token,
        csrf_token,
        row,
        locale,
    });
    next.run(request).await
}

fn unauthenticated(request: Request) -> Response {
    let api = request.headers().get("hx-request").is_some()
        || request
            .headers()
            .get("accept")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.contains("application/json"));
    if api {
        StatusCode::UNAUTHORIZED.into_response()
    } else {
        Redirect::to("/admin/login").into_response()
    }
}

fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let prefix = format!("{name}=");
    headers.get_all(COOKIE).iter().find_map(|header| {
        header
            .to_str()
            .ok()?
            .split(';')
            .map(str::trim)
            .find_map(|cookie| cookie.strip_prefix(prefix.as_str()))
    })
}

pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut difference = u8::from(left.len() != right.len());
    for (a, b) in left.iter().zip(right) {
        difference |= a ^ b;
    }
    difference == 0
}
