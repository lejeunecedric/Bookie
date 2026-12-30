//! Authenticated SMTP administration: test before save, then explicit clears.
//!
//! Every read and mutation takes the manager's shared admin mutex. Candidate
//! credentials are prepared (and encrypted when necessary) before the test;
//! only a successful test followed by a successful DB commit activates the
//! exact tested transport. Passwords never enter a view, URL or log field.

use std::time::Duration;

use askama::Template;
use axum::extract::{DefaultBodyLimit, FromRequestParts, Query, Request, State};
use axum::http::header::RETRY_AFTER;
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;

use crate::db::DbError;
use crate::db::models;
use crate::db::smtp as smtp_store;
use crate::email::manager::ManagerSnapshot;
use crate::email::settings::{SettingsError, SmtpAdminView, SmtpSettings};
use crate::email::transport::{
    DEFAULT_SMTP_DEADLINE, FailurePhase, OutboundEmail, TransportError, TransportFailure,
};
use crate::http::AppState;
use crate::http::middleware::{client_ip, hash_ip, rate_check, unix_now};
use crate::http::templates::{HtmlTemplate, accent_css};
use crate::i18n::AdminCopy;
use crate::secrets::SecretString;

use super::auth::{AdminSession, authenticate, constant_time_eq};

const MAX_FORM_BODY_BYTES: usize = 16 * 1024;
const SMTP_TEST_LIMIT: u32 = 5;
const SMTP_TEST_WINDOW_SECS: u64 = 60;
const TEST_SUBJECT: &str = "Bookie SMTP configuration test";
const TEST_TEXT: &str = "This is a Bookie SMTP configuration test.";
const TEST_HTML: &str = "<p>This is a Bookie SMTP configuration test.</p>";

/// Grouped SMTP-admin state. Its limiter is independent from public and login
/// buckets; tests can shorten the whole-candidate-send deadline explicitly.
pub struct SmtpAdminState {
    pub rate: crate::http::middleware::RateState,
    pub test_deadline: Duration,
}

impl Default for SmtpAdminState {
    fn default() -> Self {
        Self {
            rate: crate::http::middleware::RateState::default(),
            test_deadline: DEFAULT_SMTP_DEADLINE,
        }
    }
}

/// Exact public view contract pinned by tests/i18n_admin.rs. There is
/// deliberately no password, ciphertext or candidate-secret field.
#[derive(Template)]
#[template(path = "admin/smtp.html")]
pub struct SmtpView {
    pub accent_css: String,
    pub csrf_token: String,
    pub nav_active: &'static str,
    pub t: &'static AdminCopy,
    pub host: String,
    pub port: String,
    pub sender: String,
    pub username: String,
    pub has_password: bool,
    pub allow_private: bool,
    pub configured: bool,
    pub import_status: String,
    pub runtime_status: String,
    pub updated_at: String,
    pub error: Option<String>,
    pub notice: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct TestSaveForm {
    csrf: String,
    host: String,
    port: String,
    sender: String,
    username: String,
    password: String,
    allow_private: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ClearForm {
    csrf: String,
    confirm: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SmtpQuery {
    notice: Option<String>,
}

/// Non-secret candidate values used only to redisplay a failed test-save.
struct CandidateValues {
    host: String,
    port: String,
    sender: String,
    username: String,
    allow_private: bool,
}

impl From<&TestSaveForm> for CandidateValues {
    fn from(form: &TestSaveForm) -> Self {
        Self {
            host: form.host.clone(),
            port: form.port.clone(),
            sender: form.sender.clone(),
            username: form.username.clone(),
            allow_private: allow_private(form.allow_private.as_deref()),
        }
    }
}

pub fn router(state: AppState) -> Router<AppState> {
    // The client-key layer is inner to authenticate (installed below), so an
    // unauthenticated request never reaches the dedicated test limiter.
    let test_save_router = Router::new()
        .route(
            "/admin/smtp/test-save",
            post(test_save).layer(DefaultBodyLimit::max(MAX_FORM_BODY_BYTES)),
        )
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            smtp_test_client,
        ));

    Router::new()
        .route("/admin/smtp", get(page))
        .route(
            "/admin/smtp/clear-auth",
            post(clear_auth).layer(DefaultBodyLimit::max(MAX_FORM_BODY_BYTES)),
        )
        .route(
            "/admin/smtp/clear",
            post(clear).layer(DefaultBodyLimit::max(MAX_FORM_BODY_BYTES)),
        )
        .merge(test_save_router)
        // Added last: this outer route layer runs before the inner test-client
        // layer and before every handler/limiter on all four routes.
        .route_layer(axum::middleware::from_fn_with_state(state, authenticate))
}

fn authorized(session: &AdminSession, csrf: &str) -> bool {
    constant_time_eq(
        models::sha256_hex(csrf).as_bytes(),
        session.row.csrf_hash.as_bytes(),
    )
}

fn allow_private(value: Option<&str>) -> bool {
    matches!(value.map(str::trim), Some("1" | "on" | "true" | "yes"))
}

fn notice_copy(notice: Option<&str>, t: &AdminCopy) -> Option<&'static str> {
    match notice {
        Some("test-save") => Some(t.smtp_notice_test_save_success),
        Some("clear-auth") => Some(t.smtp_notice_clear_auth_success),
        Some("clear") => Some(t.smtp_notice_clear_success),
        _ => None,
    }
}

#[derive(Clone)]
struct SmtpTestClientKey(String);

impl<S> FromRequestParts<S> for SmtpTestClientKey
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

/// Only computes the same trusted-proxy-aware hashed client key used by the
/// other limiters. The actual 5/60 s check lives in test_save, after auth and
/// CSRF, and uses only SmtpAdminState::rate.
async fn smtp_test_client(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let key = hash_ip(&client_ip(&request, &state.cfg.server));
    request.extensions_mut().insert(SmtpTestClientKey(key));
    next.run(request).await
}

async fn page(
    State(state): State<AppState>,
    session: AdminSession,
    Query(query): Query<SmtpQuery>,
) -> Response {
    let notice = notice_copy(query.notice.as_deref(), session.locale.admin_copy());
    let _guard = state.smtp_manager.admin_lock().await;
    render_locked(&state, &session, StatusCode::OK, None, notice, None).await
}

async fn test_save(
    State(state): State<AppState>,
    session: AdminSession,
    client_key: SmtpTestClientKey,
    Form(form): Form<TestSaveForm>,
) -> Response {
    if !authorized(&session, &form.csrf) {
        return StatusCode::FORBIDDEN.into_response();
    }

    let candidate = CandidateValues::from(&form);
    let t = session.locale.admin_copy();

    // Reject excess tests before waiting for the admin mutex or performing
    // any key, database or network work. As with the login limiter, the 429
    // is a small localized response and carries Retry-After.
    if let Err(retry_after) = rate_check(
        &state.smtp_admin.rate.map,
        &client_key.0,
        unix_now(),
        SMTP_TEST_LIMIT,
        SMTP_TEST_WINDOW_SECS,
    ) {
        let mut response =
            (StatusCode::TOO_MANY_REQUESTS, t.smtp_error_rate_limited).into_response();
        if let Ok(value) = HeaderValue::from_str(&retry_after.to_string()) {
            response.headers_mut().insert(RETRY_AFTER, value);
        }
        return response;
    }

    let _guard = state.smtp_manager.admin_lock().await;
    let port = match form
        .port
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
    {
        Some(port) => port,
        None => {
            return render_locked(
                &state,
                &session,
                StatusCode::UNPROCESSABLE_ENTITY,
                Some(t.smtp_error_invalid_port),
                None,
                Some(&candidate),
            )
            .await;
        }
    };
    let username = (!form.username.trim().is_empty()).then(|| form.username.trim().to_string());
    let allow_private = allow_private(form.allow_private.as_deref());

    let settings_result = if form.password.is_empty() {
        // Blank means server-side preservation, never an implicit clear-auth.
        // A nonblank password below never calls this old-secret load path.
        match smtp_store::load(state.store.pool()).await {
            Ok(existing) => {
                let password = existing
                    .as_ref()
                    .and_then(|settings| settings.password().cloned());
                if password.is_none() && username.is_some() {
                    return render_locked(
                        &state,
                        &session,
                        StatusCode::UNPROCESSABLE_ENTITY,
                        Some(t.smtp_error_password_required),
                        None,
                        Some(&candidate),
                    )
                    .await;
                }
                SmtpSettings::new(
                    form.host.clone(),
                    port,
                    form.sender.clone(),
                    username,
                    password,
                    allow_private,
                    true,
                )
            }
            Err(error) => return render_db_error(&state, &session, &error, Some(&candidate)).await,
        }
    } else {
        // Preserve the exact nonblank secret bytes, including spaces. No old
        // row or old secret is loaded on this replacement path.
        SmtpSettings::new(
            form.host.clone(),
            port,
            form.sender.clone(),
            username,
            Some(SecretString::new(form.password.clone())),
            allow_private,
            true,
        )
    };

    let settings = match settings_result {
        Ok(settings) => settings,
        Err(error) => {
            return render_locked(
                &state,
                &session,
                StatusCode::UNPROCESSABLE_ENTITY,
                Some(settings_error_copy(error, t)),
                None,
                Some(&candidate),
            )
            .await;
        }
    };

    // Critical ordering: key loading/encryption happens before test_candidate.
    // PreparedSmtpSave performs no DB I/O, and no-auth does not load a key.
    let prepared = match smtp_store::PreparedSmtpSave::new(&settings) {
        Ok(prepared) => prepared,
        Err(error) => return render_db_error(&state, &session, &error, Some(&candidate)).await,
    };
    let message = OutboundEmail {
        to: settings.sender().to_string(),
        cc: None,
        subject: TEST_SUBJECT.to_string(),
        text: TEST_TEXT.to_string(),
        html: TEST_HTML.to_string(),
        attachment: None,
    };
    let transport = match state
        .smtp_manager
        .test_candidate(&settings, message, state.smtp_admin.test_deadline)
        .await
    {
        Ok(transport) => transport,
        Err(error) => {
            return render_transport_error(&state, &session, error, &candidate).await;
        }
    };

    // Freeze the exact tested Arc before the commit. After save_prepared
    // returns Ok, activate is the only operation between commit and RAM swap.
    let snapshot = ManagerSnapshot::with_transport(settings, transport);
    if let Err(error) = smtp_store::save_prepared(state.store.pool(), prepared).await {
        return render_db_error(&state, &session, &error, Some(&candidate)).await;
    }
    state.smtp_manager.activate(snapshot);
    Redirect::to("/admin/smtp?notice=test-save").into_response()
}

async fn clear_auth(
    State(state): State<AppState>,
    session: AdminSession,
    Form(form): Form<ClearForm>,
) -> Response {
    if !authorized(&session, &form.csrf) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let t = session.locale.admin_copy();
    let _guard = state.smtp_manager.admin_lock().await;
    if form.confirm != "yes" {
        return render_locked(
            &state,
            &session,
            StatusCode::FORBIDDEN,
            Some(t.smtp_error_confirmation),
            None,
            None,
        )
        .await;
    }

    // Prepare the no-auth, unverified snapshot before the transaction. This
    // reads only the secret-free admin projection: no load/decrypt/key I/O.
    let existing = match smtp_store::admin_view(state.store.pool()).await {
        Ok(existing) => existing,
        Err(error) => return render_db_error(&state, &session, &error, None).await,
    };
    let prepared = match existing {
        Some(view) => {
            let settings = match SmtpSettings::new(
                view.host,
                view.port,
                view.sender,
                None,
                None,
                view.allow_private,
                false,
            ) {
                Ok(settings) => settings,
                Err(error) => {
                    return render_locked(
                        &state,
                        &session,
                        StatusCode::UNPROCESSABLE_ENTITY,
                        Some(settings_error_copy(error, t)),
                        None,
                        None,
                    )
                    .await;
                }
            };
            ManagerSnapshot::from_settings(settings)
        }
        None => ManagerSnapshot::unconfigured(),
    };

    if let Err(error) = smtp_store::clear_auth(state.store.pool()).await {
        return render_db_error(&state, &session, &error, None).await;
    }
    // The configured or unconfigured snapshot was fully prepared above.
    // Commit has succeeded; activation is the only following state operation.
    state.smtp_manager.activate(prepared);
    Redirect::to("/admin/smtp?notice=clear-auth").into_response()
}

async fn clear(
    State(state): State<AppState>,
    session: AdminSession,
    Form(form): Form<ClearForm>,
) -> Response {
    if !authorized(&session, &form.csrf) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let t = session.locale.admin_copy();
    let _guard = state.smtp_manager.admin_lock().await;
    if form.confirm != "yes" {
        return render_locked(
            &state,
            &session,
            StatusCode::FORBIDDEN,
            Some(t.smtp_error_confirmation),
            None,
            None,
        )
        .await;
    }

    let prepared = ManagerSnapshot::unconfigured();
    if let Err(error) = smtp_store::clear(state.store.pool()).await {
        return render_db_error(&state, &session, &error, None).await;
    }
    // No send, key load or fallible operation occurs after this commit.
    state.smtp_manager.activate(prepared);
    Redirect::to("/admin/smtp?notice=clear").into_response()
}

fn settings_error_copy(error: SettingsError, t: &AdminCopy) -> &'static str {
    match error {
        SettingsError::EmptyHost => t.smtp_error_empty_host,
        SettingsError::InvalidPort => t.smtp_error_invalid_port,
        SettingsError::InvalidSender => t.smtp_error_invalid_sender,
        SettingsError::DisplayNameSender => t.smtp_error_display_name_sender,
        SettingsError::NonCanonicalSender => t.smtp_error_noncanonical_sender,
        SettingsError::IncompleteAuth => t.smtp_error_incomplete_auth,
        SettingsError::EmptyUsername => t.smtp_error_empty_username,
        SettingsError::EmptyPassword => t.smtp_error_empty_password,
        SettingsError::InvalidStoredSettings => t.smtp_error_invalid_stored_settings,
    }
}

fn transport_error_copy(
    error: &TransportFailure,
    candidate: &CandidateValues,
    t: &AdminCopy,
) -> &'static str {
    // Timeout has its own warning about an uncertain outcome and must win over
    // the generic outcome_unknown copy. No raw error is formatted here.
    if error.class() == TransportError::Timeout {
        return t.smtp_error_timeout;
    }
    if error.outcome_unknown() {
        return t.smtp_error_outcome_unknown;
    }
    match error.phase() {
        FailurePhase::Dns => t.smtp_error_dns,
        FailurePhase::Policy => {
            // Without opt-in, the actionable copy concerns private ranges. With
            // opt-in, a policy failure concerns an always-blocked/unvalidated range.
            if candidate.allow_private {
                t.smtp_error_policy_blocked
            } else {
                t.smtp_error_policy_private
            }
        }
        FailurePhase::StartTls => t.smtp_error_start_tls,
        FailurePhase::Build => t.smtp_error_build,
        FailurePhase::Unknown => match error.class() {
            TransportError::Connect => t.smtp_error_connect,
            TransportError::Timeout => t.smtp_error_timeout,
            TransportError::Server => t.smtp_error_server,
            TransportError::Build => t.smtp_error_build,
            TransportError::NotConfigured => t.smtp_error_not_configured,
        },
    }
}

fn transport_error_class(error: TransportError) -> &'static str {
    match error {
        TransportError::Connect => "connect",
        TransportError::Timeout => "timeout",
        TransportError::Server => "server",
        TransportError::Build => "build",
        TransportError::NotConfigured => "not_configured",
    }
}

fn transport_phase_class(phase: FailurePhase) -> &'static str {
    match phase {
        FailurePhase::Build => "build",
        FailurePhase::Dns => "dns",
        FailurePhase::Policy => "policy",
        FailurePhase::StartTls => "start_tls",
        FailurePhase::Unknown => "unknown",
    }
}

fn db_error_copy(error: &DbError, t: &AdminCopy) -> &'static str {
    match error {
        DbError::SmtpCrypto(_) | DbError::SmtpKeyLoad(_) => t.smtp_error_key,
        DbError::Settings(error) => settings_error_copy(*error, t),
        _ => t.smtp_error_save,
    }
}

fn db_error_class(error: &DbError) -> &'static str {
    match error {
        DbError::Sqlx(_) => "sqlx",
        DbError::Migrate(_) => "migration",
        DbError::Io { .. } => "io",
        DbError::Crypto(_) => "crypto",
        DbError::SmtpCrypto(_) => "smtp_crypto",
        DbError::SmtpKeyLoad(_) => "smtp_key_load",
        DbError::Settings(_) => "settings",
    }
}

fn log_db_error(operation: &'static str, error: &DbError) {
    // Deliberately do not format the error: SQL, paths and crypto sources stay
    // out of logs. Only this static event and sanitized class are emitted.
    tracing::warn!(
        operation,
        class = db_error_class(error),
        "smtp admin operation failed"
    );
}

async fn render_db_error(
    state: &AppState,
    session: &AdminSession,
    error: &DbError,
    candidate: Option<&CandidateValues>,
) -> Response {
    log_db_error("mutation", error);
    let status = if matches!(error, DbError::Settings(_)) {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    render_locked(
        state,
        session,
        status,
        Some(db_error_copy(error, session.locale.admin_copy())),
        None,
        candidate,
    )
    .await
}

async fn render_transport_error(
    state: &AppState,
    session: &AdminSession,
    error: TransportFailure,
    candidate: &CandidateValues,
) -> Response {
    // Only sanitized enum classes and the outcome bit are logged. In
    // particular, never format the failure or its source/server response.
    tracing::warn!(
        class = transport_error_class(error.class()),
        phase = transport_phase_class(error.phase()),
        outcome_unknown = error.outcome_unknown(),
        "smtp admin candidate test failed"
    );
    let status = match error.class() {
        TransportError::Build => StatusCode::UNPROCESSABLE_ENTITY,
        TransportError::NotConfigured => StatusCode::INTERNAL_SERVER_ERROR,
        TransportError::Connect | TransportError::Timeout | TransportError::Server => {
            StatusCode::BAD_GATEWAY
        }
    };
    render_locked(
        state,
        session,
        status,
        Some(transport_error_copy(
            &error,
            candidate,
            session.locale.admin_copy(),
        )),
        None,
        Some(candidate),
    )
    .await
}

/// Render while the caller holds admin_lock. Both status reads are attempted
/// on every path; raw DB errors are reduced to a static class and localized
/// copy. Candidate values never include the submitted password.
async fn render_locked(
    state: &AppState,
    session: &AdminSession,
    status: StatusCode,
    error: Option<&str>,
    notice: Option<&str>,
    candidate: Option<&CandidateValues>,
) -> Response {
    let stored_result = smtp_store::admin_view(state.store.pool()).await;
    let statuses_result = smtp_store::admin_status(state.store.pool()).await;
    let read_failed = stored_result.is_err() || statuses_result.is_err();
    if let Err(error) = &stored_result {
        log_db_error("admin_view", error);
    }
    if let Err(error) = &statuses_result {
        log_db_error("admin_status", error);
    }

    let stored = stored_result.unwrap_or_default();
    let statuses = statuses_result.unwrap_or_default();
    let t = session.locale.admin_copy();
    let view = build_view(
        state,
        session,
        stored,
        statuses,
        candidate,
        if read_failed {
            Some(t.smtp_error_save)
        } else {
            error
        },
        notice,
    );
    (
        if read_failed {
            StatusCode::INTERNAL_SERVER_ERROR
        } else {
            status
        },
        HtmlTemplate(view),
    )
        .into_response()
}

fn build_view(
    state: &AppState,
    session: &AdminSession,
    stored: Option<SmtpAdminView>,
    statuses: smtp_store::SmtpAdminStatus,
    candidate: Option<&CandidateValues>,
    error: Option<&str>,
    notice: Option<&str>,
) -> SmtpView {
    let t = session.locale.admin_copy();
    let configured = stored.is_some();
    let has_password = stored.as_ref().is_some_and(|view| view.has_password);
    let import_status = import_status_copy(statuses.import_status, t).to_string();
    let runtime_status =
        runtime_status_copy(statuses.runtime_status, stored.as_ref(), t).to_string();
    let updated_at = stored
        .as_ref()
        .map(|view| view.updated_at.as_str())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(t.smtp_status_updated_never)
        .to_string();

    let (host, port, sender, username, allow_private) = match candidate {
        Some(candidate) => (
            candidate.host.clone(),
            candidate.port.clone(),
            candidate.sender.clone(),
            candidate.username.clone(),
            candidate.allow_private,
        ),
        None => match stored {
            Some(view) => (
                view.host,
                view.port.to_string(),
                view.sender,
                view.username.unwrap_or_default(),
                view.allow_private,
            ),
            None => (
                String::new(),
                "587".to_string(),
                String::new(),
                String::new(),
                false,
            ),
        },
    };

    SmtpView {
        accent_css: accent_css(&state.cfg.server.accent_color),
        csrf_token: session.csrf_token.clone(),
        nav_active: "smtp",
        t,
        host,
        port,
        sender,
        username,
        has_password,
        allow_private,
        configured,
        import_status,
        runtime_status,
        updated_at,
        error: error.map(str::to_string),
        notice: notice.map(str::to_string),
    }
}

fn import_status_copy(status: Option<&str>, t: &AdminCopy) -> &'static str {
    match status {
        Some(smtp_store::SMTP_STATUS_EMPTY) => t.smtp_status_import_empty,
        Some(smtp_store::SMTP_STATUS_IMPORTED_UNVERIFIED) => {
            t.smtp_status_import_imported_unverified
        }
        Some(smtp_store::SMTP_STATUS_INVALID) => t.smtp_status_import_invalid,
        Some(smtp_store::SMTP_STATUS_KEY_ERROR) => t.smtp_status_import_key_error,
        Some(smtp_store::SMTP_STATUS_EXISTING) => t.smtp_status_import_existing,
        _ => t.smtp_status_import_not_run,
    }
}

fn runtime_status_copy(
    status: Option<&str>,
    stored: Option<&SmtpAdminView>,
    t: &AdminCopy,
) -> &'static str {
    match status {
        Some(smtp_store::SMTP_RUNTIME_UNCONFIGURED) => t.smtp_status_runtime_unconfigured,
        Some(smtp_store::SMTP_RUNTIME_UNVERIFIED) => t.smtp_status_runtime_unverified,
        Some(smtp_store::SMTP_RUNTIME_VERIFIED) => t.smtp_status_runtime_verified,
        Some(smtp_store::SMTP_RUNTIME_KEY_ERROR) => t.smtp_status_runtime_key_error,
        Some(smtp_store::SMTP_RUNTIME_INVALID) => t.smtp_status_runtime_invalid,
        _ => match stored {
            None => t.smtp_status_runtime_unconfigured,
            Some(view) if view.delivery_verified => t.smtp_status_runtime_verified,
            Some(_) => t.smtp_status_runtime_unverified,
        },
    }
}
