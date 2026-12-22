//! `/-/auth/*` and `/-/session`: login ceremonies (OPAQUE, passkeys, OIDC), second factor, enrollment.

use std::net::IpAddr;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    SESSION_COOKIE, cookie, create_session, csrf_for, load_session, user_by_id, user_by_username,
};
use crate::auth::opaque::{OpaqueServer, PendingLogin, server_confirmation};
use crate::auth::{totp, webauthn};
use crate::crypto;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::models::{User, valid_username};
use crate::state::{App, AppState, Guess};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/-/session", get(session))
        .route("/-/auth/logout", post(logout))
        .route("/-/auth/opaque/login/start", post(login_start))
        .route("/-/auth/opaque/login/finish", post(login_finish))
        .route("/-/auth/enroll/{token}", get(enroll_info))
        .route("/-/auth/opaque/register/start", post(register_start))
        .route("/-/auth/opaque/register/finish", post(register_finish))
        .route("/-/auth/signup", post(signup))
        .route("/-/auth/mfa/totp", post(mfa_totp))
        .route("/-/auth/mfa/webauthn/start", post(mfa_webauthn_start))
        .route("/-/auth/mfa/webauthn/finish", post(mfa_webauthn_finish))
        .route("/-/auth/webauthn/login/start", post(passkey_login_start))
        .route("/-/auth/webauthn/login/finish", post(passkey_login_finish))
        .route("/-/auth/oidc/{provider}/start", get(oidc_start))
        .route("/-/auth/oidc/{provider}/link", post(oidc_link))
        .route("/-/auth/oidc/{provider}/callback", get(oidc_callback))
}

/// Peer IP from ConnectInfo + trusted proxies.
pub struct ClientIp(pub IpAddr);

impl axum::extract::FromRequestParts<AppState> for ClientIp {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        app: &AppState,
    ) -> Result<Self, Self::Rejection> {
        Ok(ClientIp(super::client_ip(app, parts)))
    }
}

fn ua(h: &HeaderMap) -> Option<&str> {
    h.get(header::USER_AGENT).and_then(|v| v.to_str().ok())
}

fn with_cookie(mut r: Response, cookie: String) -> Response {
    if let Ok(v) = HeaderValue::from_str(&cookie) {
        r.headers_mut().append(header::SET_COOKIE, v);
    }
    r
}

pub async fn registration_open(app: &App) -> bool {
    let v: Option<(String,)> =
        sqlx::query_as("SELECT value FROM instance_settings WHERE key = 'registration_open'")
            .fetch_optional(&app.db)
            .await
            .ok()
            .flatten();
    v.map(|v| v.0 == "true")
        .unwrap_or(app.cfg.registration_open)
}

pub async fn mfa_methods(app: &App, user_id: i64) -> ApiResult<Vec<&'static str>> {
    let mut m = vec![];
    if totp::is_enabled(app, user_id).await? {
        m.push("totp");
    }
    if webauthn::has_passkeys(app, user_id).await? {
        m.push("webauthn");
    }
    Ok(m)
}

pub fn user_brief(app: &App, u: &User) -> Value {
    json!({"id": u.id, "username": u.username, "name": u.name, "is_admin": u.is_admin, "avatar_url": crate::avatars::user_url(app, u),
           "web_url": app.url(&format!("/{}", u.username)), "state": u.state,
           "theme_id": u.theme_id, "color_scheme_id": u.color_scheme_id, "color_mode_id": u.color_mode_id,
           "ui_prefs": ui_prefs_json(u)})
}

pub fn ui_prefs_json(u: &User) -> Value {
    serde_json::from_str(&u.ui_prefs).unwrap_or_else(|_| json!({}))
}

async fn session(State(app): State<AppState>, headers: HeaderMap) -> ApiResult<Response> {
    let mut user = Value::Null;
    let mut mfa_pending = false;
    let mut methods: Vec<&str> = vec![];
    let mut set_cookie = None;
    let token = match cookie(&headers, SESSION_COOKIE) {
        Some(t) => match load_session(&app, &t).await? {
            Some((_, u, stage)) => {
                if stage == "full" {
                    user = user_brief(&app, &u);
                } else {
                    mfa_pending = true;
                    methods = mfa_methods(&app, u.id).await?;
                }
                t
            }
            None => {
                set_cookie = Some(super::clear_cookie_header());
                String::new()
            }
        },
        None => String::new(),
    };
    // Anonymous visitors get a CSRF token bound to nothing; it is only checked for cookie sessions.
    let csrf = if token.is_empty() {
        String::new()
    } else {
        csrf_for(&app, &token)
    };
    let providers: Vec<Value> = app
        .cfg
        .oidc
        .iter()
        .map(|p| json!({"name": p.name, "label": p.name}))
        .collect();
    let body = json!({
        "user": user, "mfa_pending": mfa_pending, "mfa_methods": methods, "csrf_token": csrf,
        "registration_open": registration_open(&app).await, "oidc_providers": providers,
        "external_url": app.cfg.external_url, "version": crate::REVISION,
        "mcp_enabled": app.cfg.mcp_enabled,
    });
    let mut r = Json(body).into_response();
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(match set_cookie {
        Some(c) => with_cookie(r, c),
        None => r,
    })
}

/// Session-cookie check for `/-/` POSTs: returns (token, session id, user, stage) and verifies CSRF.
pub async fn current_session(
    app: &App,
    headers: &HeaderMap,
) -> ApiResult<(String, i64, User, String)> {
    let token = cookie(headers, SESSION_COOKIE).ok_or_else(ApiError::unauthorized)?;
    let (id, user, stage) = load_session(app, &token)
        .await?
        .ok_or_else(ApiError::unauthorized)?;
    let sent = headers
        .get("x-csrf-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !crypto::constant_time_eq(sent.as_bytes(), csrf_for(app, &token).as_bytes()) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "403 Forbidden - invalid CSRF token",
        ));
    }
    Ok((token, id, user, stage))
}

/// A full session user with a valid CSRF token (for mutations): (session id, user).
pub async fn session_user(app: &App, headers: &HeaderMap) -> ApiResult<(i64, User)> {
    let (_, sid, user, stage) = current_session(app, headers).await?;
    if stage != "full" {
        return Err(ApiError::unauthorized());
    }
    Ok((sid, user))
}

/// How long a sign-in (or re-authentication) allows changing credentials.
const SUDO_SECS: i64 = 900;

/// `session_user` who proved who they are recently: needed to change or mint credentials, so that a
/// stolen session does not become a stolen account. The web UI answers `reauth_required` with a
/// prompt (`POST /-/profile/reauth`) and repeats the request.
pub async fn sudo_user(app: &App, headers: &HeaderMap) -> ApiResult<(i64, User)> {
    let (sid, user) = session_user(app, headers).await?;
    let at: Option<String> = sqlx::query_scalar("SELECT reauth_at FROM sessions WHERE id = ?")
        .bind(sid)
        .fetch_one(&app.db)
        .await?;
    let fresh = at
        .as_deref()
        .and_then(db::parse_time)
        .is_some_and(|t| (chrono::Utc::now() - t).num_seconds() < SUDO_SECS);
    if !fresh {
        let mut e = ApiError::forbidden_msg("Confirm your identity to continue");
        e.body["error"] = json!("reauth_required");
        return Err(e);
    }
    Ok((sid, user))
}

async fn logout(State(app): State<AppState>, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(t) = cookie(&headers, SESSION_COOKIE) {
        sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
            .bind(crypto::hash_token(&t))
            .execute(&app.db)
            .await?;
    }
    Ok(with_cookie(
        StatusCode::NO_CONTENT.into_response(),
        super::clear_cookie_header(),
    ))
}

/// After a successful first factor: full session, or an `mfa` session if a second factor is configured.
async fn complete_first_factor(
    app: &App,
    user: &User,
    ip: IpAddr,
    ua: Option<&str>,
    skip_mfa: bool,
) -> ApiResult<(String, Vec<&'static str>)> {
    let methods = if skip_mfa {
        vec![]
    } else {
        mfa_methods(app, user.id).await?
    };
    let stage = if methods.is_empty() { "full" } else { "mfa" };
    let token = create_session(app, user.id, stage, ip, ua).await?;
    if stage == "full" {
        super::touch_activity(app, user).await;
    }
    Ok((token, methods))
}

fn login_failed() -> ApiError {
    ApiError::new(StatusCode::UNAUTHORIZED, "Invalid login or password")
}

#[derive(Deserialize)]
struct LoginStart {
    username: String,
    #[serde(rename = "startLoginRequest")]
    start_login_request: String,
}

async fn login_start(
    State(app): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(b): Json<LoginStart>,
) -> ApiResult<Json<Value>> {
    let username = b.username.trim().to_string();
    // Kept until the sign-in finishes.
    if username.len() > 255 {
        return Err(login_failed());
    }
    // The answer already tells the client whether the password is right: the guess counts here, and
    // finishing the sign-in takes it back.
    if !app.limiter.start(ip) || !app.limiter.attempt(ip, Guess::Password(&username)) {
        return Err(ApiError::too_many());
    }
    let user = user_by_username(&app, &username)
        .await?
        .filter(|u| u.active());
    let record: Option<Vec<u8>> = match &user {
        Some(u) => {
            sqlx::query_scalar("SELECT record FROM opaque_records WHERE user_id = ?")
                .bind(u.id)
                .fetch_optional(&app.db)
                .await?
        }
        None => None,
    };
    // Unknown users (or users without a password) get OPAQUE's fake response, keyed on the
    // lower-cased username so repeated attempts look consistent.
    let ident = match (&user, &record) {
        (Some(u), Some(_)) => u.id.to_string(),
        _ => format!("unknown:{}", username.to_lowercase()),
    };
    let (state, resp) = app
        .opaque
        .login_start(&ident, record.as_deref(), &b.start_login_request)
        .map_err(ApiError::bad_request)?;
    let login_id = crypto::b64url(&crypto::random_bytes::<16>());
    app.ephemeral.opaque_login.insert(
        login_id.clone(),
        PendingLogin {
            state,
            user: user.map(|u| u.id).zip(record),
            username,
        },
        std::time::Duration::from_secs(60),
    );
    Ok(Json(json!({"login_id": login_id, "loginResponse": resp})))
}

#[derive(Deserialize)]
struct LoginFinish {
    login_id: String,
    #[serde(rename = "finishLoginRequest")]
    finish_login_request: String,
}

/// Step 2 of a password check (sign-in or re-authentication): the user whose password it was, the
/// record it was checked against and the session key.
pub async fn check_password(
    app: &App,
    ip: IpAddr,
    login_id: &str,
    finish: &str,
) -> ApiResult<(User, Vec<u8>, Vec<u8>)> {
    let pending = app
        .ephemeral
        .opaque_login
        .take(&login_id.to_string())
        .ok_or_else(login_failed)?;
    let guess = Guess::Password(&pending.username);
    let key = OpaqueServer::login_finish(pending.state, finish);
    let (Ok(key), Some((uid, record))) = (key, pending.user) else {
        return Err(login_failed());
    };
    app.limiter.success(ip, guess);
    let user = user_by_id(app, uid)
        .await?
        .filter(|u| u.active())
        .ok_or_else(login_failed)?;
    if !record_is_current(app, uid, &record).await? {
        return Err(login_failed());
    }
    Ok((user, record, key))
}

/// Is `record` still the user's password record? A login started before a reset or a change must
/// not finish after it.
async fn record_is_current(app: &App, user_id: i64, record: &[u8]) -> ApiResult<bool> {
    let now: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT record FROM opaque_records WHERE user_id = ?")
            .bind(user_id)
            .fetch_optional(&app.db)
            .await?;
    Ok(now.as_deref() == Some(record))
}

async fn login_finish(
    State(app): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(b): Json<LoginFinish>,
) -> ApiResult<Response> {
    let (user, record, key) =
        check_password(&app, ip, &b.login_id, &b.finish_login_request).await?;
    let (token, methods) = complete_first_factor(&app, &user, ip, ua(&headers), false).await?;
    // Checked again now that the session exists: a reset in between deleted the sessions it saw.
    if !record_is_current(&app, user.id, &record).await? {
        sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
            .bind(crypto::hash_token(&token))
            .execute(&app.db)
            .await?;
        return Err(login_failed());
    }
    let status = if methods.is_empty() {
        "ok"
    } else {
        "mfa_required"
    };
    let body = json!({"status": status, "mfa_methods": methods, "server_confirmation": server_confirmation(&key)});
    let max_age = if methods.is_empty() {
        super::SESSION_TTL_SECS
    } else {
        super::MFA_SESSION_TTL_SECS
    };
    Ok(with_cookie(
        Json(body).into_response(),
        super::session_cookie_header(&token, max_age),
    ))
}

#[derive(sqlx::FromRow)]
struct LinkRow {
    id: i64,
    user_id: i64,
    purpose: String,
}

async fn valid_link(app: &App, token: &str) -> ApiResult<(LinkRow, User)> {
    let row: Option<LinkRow> = sqlx::query_as(
        "SELECT id, user_id, purpose FROM enrollment_links WHERE token_hash = ? AND used_at IS NULL AND expires_at > ?",
    )
    .bind(crypto::hash_token(token))
    .bind(db::now())
    .fetch_optional(&app.db)
    .await?;
    let row = row.ok_or_else(|| ApiError::not_found("Link"))?;
    let user = user_by_id(app, row.user_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Link"))?;
    if user.state == "blocked" {
        return Err(ApiError::not_found("Link"));
    }
    Ok((row, user))
}

async fn enroll_info(
    State(app): State<AppState>,
    Path(token): Path<String>,
) -> ApiResult<Json<Value>> {
    let (link, user) = valid_link(&app, &token).await?;
    Ok(Json(
        json!({"username": user.username, "name": user.name, "purpose": link.purpose}),
    ))
}

#[derive(Deserialize)]
struct RegisterStart {
    token: String,
    #[serde(rename = "registrationRequest")]
    registration_request: String,
}

async fn register_start(
    State(app): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(b): Json<RegisterStart>,
) -> ApiResult<Json<Value>> {
    if app.limiter.blocked(ip) {
        return Err(ApiError::too_many());
    }
    let (_, user) = valid_link(&app, &b.token)
        .await
        .inspect_err(|_| app.limiter.fail(ip))?;
    let resp = app
        .opaque
        .register_start(&user.id.to_string(), &b.registration_request)
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({"registrationResponse": resp})))
}

#[derive(Deserialize)]
struct RegisterFinish {
    token: String,
    #[serde(rename = "registrationRecord")]
    registration_record: String,
}

async fn register_finish(
    State(app): State<AppState>,
    Json(b): Json<RegisterFinish>,
) -> ApiResult<Json<Value>> {
    let (link, user) = valid_link(&app, &b.token).await?;
    let record = app
        .opaque
        .register_finish(&b.registration_record)
        .map_err(ApiError::bad_request)?;
    let now = db::now();
    let mut tx = app.db.begin().await?;
    let used =
        sqlx::query("UPDATE enrollment_links SET used_at = ? WHERE id = ? AND used_at IS NULL")
            .bind(&now)
            .bind(link.id)
            .execute(&mut *tx)
            .await?;
    if used.rows_affected() != 1 {
        return Err(ApiError::not_found("Link"));
    }
    sqlx::query("INSERT INTO opaque_records (user_id, record, created_at) VALUES (?,?,?) ON CONFLICT(user_id) DO UPDATE SET record = excluded.record, created_at = excluded.created_at")
        .bind(user.id)
        .bind(record)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE users SET state = 'active', updated_at = ? WHERE id = ? AND state = 'pending'",
    )
    .bind(&now)
    .bind(user.id)
    .execute(&mut *tx)
    .await?;
    if link.purpose == "reset" {
        // A reset takes back every access obtained before it: sessions, tokens and every other way
        // to sign in, which whoever had the account may have added. The owner sets them up again.
        for sql in [
            "DELETE FROM sessions WHERE user_id = ?",
            "DELETE FROM webauthn_credentials WHERE user_id = ?",
            "DELETE FROM totp_secrets WHERE user_id = ?",
            "DELETE FROM recovery_codes WHERE user_id = ?",
            "DELETE FROM oidc_identities WHERE user_id = ?",
        ] {
            sqlx::query(sql).bind(user.id).execute(&mut *tx).await?;
        }
        revoke_tokens(&mut tx, user.id).await?;
    }
    tx.commit().await?;
    tracing::info!(user = %user.username, purpose = %link.purpose, "credentials enrolled");
    Ok(Json(json!({"username": user.username})))
}

/// Revokes the user's personal access tokens and MCP tokens.
pub async fn revoke_tokens(tx: &mut sqlx::SqliteConnection, user_id: i64) -> ApiResult<()> {
    for sql in [
        "UPDATE personal_access_tokens SET revoked = 1 WHERE user_id = ?",
        "UPDATE mcp_tokens SET revoked = 1 WHERE user_id = ?",
    ] {
        sqlx::query(sql).bind(user_id).execute(&mut *tx).await?;
    }
    Ok(())
}

/// Creates an enrollment link for a user; returns the clear token.
pub async fn new_enrollment_link(app: &App, user_id: i64, purpose: &str) -> ApiResult<String> {
    let token = crypto::b64url(&crypto::random_bytes::<32>());
    let now = db::now();
    // Older unused links for the same user stop working.
    sqlx::query("UPDATE enrollment_links SET used_at = ? WHERE user_id = ? AND used_at IS NULL")
        .bind(&now)
        .bind(user_id)
        .execute(&app.db)
        .await?;
    sqlx::query("INSERT INTO enrollment_links (user_id, token_hash, purpose, expires_at, created_at) VALUES (?,?,?,?,?)")
        .bind(user_id)
        .bind(crypto::hash_token(&token))
        .bind(purpose)
        .bind(db::in_secs(86400))
        .bind(&now)
        .execute(&app.db)
        .await?;
    Ok(token)
}

pub fn enroll_url(app: &App, token: &str) -> String {
    app.url(&format!("/users/enroll/{token}"))
}

/// Inserts a user row (state `pending` until credentials are enrolled, unless `active`).
/// Did an account with this name exist? Only an administrator gives such a name out again: the web
/// commits of the deleted account carry it.
async fn name_retired(app: &App, username: &str) -> ApiResult<bool> {
    let n: Option<i64> = sqlx::query_scalar("SELECT 1 FROM deleted_usernames WHERE username = ?")
        .bind(username)
        .fetch_optional(&app.db)
        .await?;
    Ok(n.is_some())
}

pub async fn insert_user(
    app: &App,
    username: &str,
    name: &str,
    is_admin: bool,
    state: &str,
) -> ApiResult<User> {
    if !valid_username(username) {
        return Err(ApiError::validation("username", "is invalid or reserved"));
    }
    let name = name.trim();
    let name = if name.is_empty() { username } else { name };
    let now = db::now();
    let taken = |e: sqlx::Error| match ApiError::from(e) {
        e if e.status == StatusCode::CONFLICT => {
            ApiError::validation("username", "has already been taken")
        }
        e => e,
    };
    let name: String = name.chars().take(255).collect();
    // The personal namespace shares the path space with groups (E6.1).
    let mut tx = app.db.begin().await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO users (username, name, is_admin, state, webauthn_uuid, created_at, updated_at) VALUES (?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(username)
    .bind(&name)
    .bind(is_admin)
    .bind(state)
    .bind(uuid_v4())
    .bind(&now)
    .bind(&now)
    .fetch_one(&mut *tx)
    .await
    .map_err(taken)?;
    let ns: i64 = sqlx::query_scalar(
        "INSERT INTO namespaces (kind, path, name, full_path, traversal, user_id, created_at, updated_at) VALUES ('user',?,?,?,'',?,?,?) RETURNING id",
    )
    .bind(username)
    .bind(&name)
    .bind(username)
    .bind(id)
    .bind(&now)
    .bind(&now)
    .fetch_one(&mut *tx)
    .await
    .map_err(taken)?;
    sqlx::query("UPDATE namespaces SET traversal = ? WHERE id = ?")
        .bind(format!("/{ns}/"))
        .bind(ns)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    user_by_id(app, id)
        .await?
        .ok_or_else(|| ApiError::internal("user vanished"))
}

pub fn uuid_v4() -> String {
    let mut b = crypto::random_bytes::<16>();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex::encode(b);
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

#[derive(Deserialize)]
struct Signup {
    username: String,
    #[serde(default)]
    name: String,
}

async fn signup(
    State(app): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(b): Json<Signup>,
) -> ApiResult<Json<Value>> {
    if !registration_open(&app).await {
        return Err(ApiError::forbidden_msg("Sign-up is disabled"));
    }
    if app.limiter.blocked(ip) {
        return Err(ApiError::too_many());
    }
    app.limiter.fail(ip); // counts sign-ups per IP
    if name_retired(&app, b.username.trim()).await? {
        return Err(ApiError::validation("username", "has already been taken"));
    }
    let user = insert_user(&app, b.username.trim(), &b.name, false, "pending").await?;
    let token = new_enrollment_link(&app, user.id, "signup").await?;
    Ok(Json(json!({"enroll_token": token})))
}

/// The session must be in the `mfa` stage.
async fn mfa_session(app: &App, headers: &HeaderMap) -> ApiResult<(String, i64, User)> {
    let (token, id, user, stage) = current_session(app, headers).await?;
    if stage != "mfa" {
        return Err(ApiError::bad_request("no second factor pending"));
    }
    Ok((token, id, user))
}

async fn promote(app: &App, session_id: i64, user: &User) -> ApiResult<Response> {
    sqlx::query("UPDATE sessions SET stage = 'full', expires_at = ?, reauth_at = ? WHERE id = ?")
        .bind(db::in_secs(super::SESSION_TTL_SECS))
        .bind(db::now())
        .bind(session_id)
        .execute(&app.db)
        .await?;
    super::touch_activity(app, user).await;
    Ok(Json(json!({"status": "ok"})).into_response())
}

#[derive(Deserialize)]
struct Code {
    code: String,
}

/// A TOTP or recovery code of the user, as a counted guess.
pub async fn check_code(app: &App, ip: IpAddr, user: &User, code: &str) -> ApiResult<()> {
    let guess = Guess::SecondFactor(user.id);
    if !app.limiter.attempt(ip, guess) {
        return Err(ApiError::too_many());
    }
    if !totp::verify(app, user.id, code, true).await?
        && !totp::use_recovery_code(app, user.id, code).await?
    {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "Invalid two-factor code",
        ));
    }
    app.limiter.success(ip, guess);
    Ok(())
}

async fn mfa_totp(
    State(app): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(b): Json<Code>,
) -> ApiResult<Response> {
    let (token, id, user) = mfa_session(&app, &headers).await?;
    check_code(&app, ip, &user, &b.code).await?;
    let r = promote(&app, id, &user).await?;
    Ok(with_cookie(
        r,
        super::session_cookie_header(&token, super::SESSION_TTL_SECS),
    ))
}

async fn mfa_webauthn_start(
    State(app): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let (_, _, user) = mfa_session(&app, &headers).await?;
    Ok(Json(webauthn::mfa_start(&app, user.id).await?))
}

#[derive(Deserialize)]
struct Cred {
    credential: Value,
    #[serde(default)]
    login_id: String,
}

async fn mfa_webauthn_finish(
    State(app): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(b): Json<Cred>,
) -> ApiResult<Response> {
    let (token, id, user) = mfa_session(&app, &headers).await?;
    if !webauthn::mfa_finish(&app, user.id, b.credential).await? {
        app.limiter.fail(ip);
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "Passkey verification failed",
        ));
    }
    let r = promote(&app, id, &user).await?;
    Ok(with_cookie(
        r,
        super::session_cookie_header(&token, super::SESSION_TTL_SECS),
    ))
}

async fn passkey_login_start(
    State(app): State<AppState>,
    ClientIp(ip): ClientIp,
) -> ApiResult<Json<Value>> {
    if !app.limiter.start(ip) {
        return Err(ApiError::too_many());
    }
    let (id, mut options) = webauthn::login_start(&app)?;
    if let Value::Object(o) = &mut options {
        o.insert("login_id".into(), Value::String(id));
    }
    Ok(Json(options))
}

async fn passkey_login_finish(
    State(app): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(b): Json<Cred>,
) -> ApiResult<Response> {
    if app.limiter.blocked(ip) {
        return Err(ApiError::too_many());
    }
    let Some(user) = webauthn::login_finish(&app, &b.login_id, b.credential).await? else {
        app.limiter.fail(ip);
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "Passkey verification failed",
        ));
    };
    // A discoverable passkey with user verification is already multi-factor.
    let (token, _) = complete_first_factor(&app, &user, ip, ua(&headers), true).await?;
    Ok(with_cookie(
        Json(json!({"status": "ok"})).into_response(),
        super::session_cookie_header(&token, super::SESSION_TTL_SECS),
    ))
}

#[derive(Deserialize)]
struct OidcStartQ {
    redirect: Option<String>,
}

/// Only same-site relative paths are accepted as post-login redirects. Browsers drop tabs and
/// newlines from URLs, so `/<tab>/host` would be another site.
fn safe_redirect(r: Option<String>) -> String {
    match r {
        Some(r)
            if r.starts_with('/')
                && !r.starts_with("//")
                && !r.contains('\\')
                && !r.chars().any(|c| c.is_control() || c.is_whitespace()) =>
        {
            r
        }
        _ => "/".into(),
    }
}

/// Back to the sign-in page with an error code; the page has the texts (`SignIn.vue`).
fn sign_in_error(code: &str) -> Response {
    Redirect::to(&format!("/users/sign_in?error={code}")).into_response()
}

/// The code of an error of the OIDC client, whose details are for the administrator.
fn oidc_error(provider: &str, e: &str) -> Response {
    tracing::warn!(provider, error = %e, "OIDC sign-in failed");
    sign_in_error(if e == super::oidc::EXPIRED {
        "expired"
    } else {
        "provider"
    })
}

/// Starts an OIDC flow for this browser: the provider's URL and the cookie that ties the flow to
/// the browser (kept across flows, so that two tabs can sign in at once).
async fn oidc_begin(
    app: &App,
    provider: &str,
    headers: &HeaderMap,
    redirect: String,
    link_user: Option<i64>,
) -> Result<(String, String), String> {
    let browser = cookie(headers, super::oidc::BROWSER_COOKIE)
        .filter(|c| c.len() == 43)
        .unwrap_or_else(|| crypto::b64url(&crypto::random_bytes::<32>()));
    let set = format!(
        "{}={browser}; Path=/-/auth/oidc; HttpOnly; Secure; SameSite=Lax; Max-Age={}",
        super::oidc::BROWSER_COOKIE,
        super::oidc::PENDING_SECS
    );
    let url = super::oidc::start(app, provider, redirect, link_user, browser).await?;
    Ok((url, set))
}

async fn oidc_start(
    State(app): State<AppState>,
    Path(provider): Path<String>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Query(q): Query<OidcStartQ>,
) -> Response {
    if !app.limiter.start(ip) {
        return ApiError::too_many().into_response();
    }
    match oidc_begin(&app, &provider, &headers, safe_redirect(q.redirect), None).await {
        Ok((url, set)) => with_cookie(Redirect::to(&url).into_response(), set),
        Err(e) => oidc_error(&provider, &e),
    }
}

/// `POST /-/auth/oidc/:provider/link`: links an identity to the signed-in account, so it needs the
/// CSRF token and a recent sign-in. Returns the provider's URL.
async fn oidc_link(
    State(app): State<AppState>,
    Path(provider): Path<String>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> ApiResult<Response> {
    let (_, user) = sudo_user(&app, &headers).await?;
    let redirect = safe_redirect(b["redirect"].as_str().map(str::to_string));
    let (url, set) = oidc_begin(&app, &provider, &headers, redirect, Some(user.id))
        .await
        .map_err(ApiError::bad_request)?;
    Ok(with_cookie(Json(json!({"url": url})).into_response(), set))
}

#[derive(Deserialize)]
struct OidcCallbackQ {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
}

async fn oidc_callback(
    State(app): State<AppState>,
    Path(provider): Path<String>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Query(q): Query<OidcCallbackQ>,
) -> Response {
    if let Some(e) = q.error {
        return oidc_error(&provider, &e);
    }
    let (Some(state), Some(code)) = (q.state, q.code) else {
        return oidc_error(&provider, "missing code");
    };
    let browser = cookie(&headers, super::oidc::BROWSER_COOKIE).unwrap_or_default();
    let (pending, claims) =
        match super::oidc::finish(&app, &provider, &state, &code, &browser).await {
            Ok(v) => v,
            Err(e) => return oidc_error(&provider, &e),
        };
    if let Some(uid) = pending.link_user_id {
        // The account that started the link must still be the one signed in here.
        let same = match cookie(&headers, SESSION_COOKIE) {
            Some(t) => matches!(load_session(&app, &t).await,
                Ok(Some((_, u, stage))) if u.id == uid && stage == "full"),
            None => false,
        };
        if !same {
            return sign_in_error("expired");
        }
    }
    match oidc_complete(&app, &provider, pending, claims, ip, ua(&headers)).await {
        Ok(r) => r,
        Err(OidcError::Code(c)) => sign_in_error(c),
        Err(OidcError::Api(e)) => oidc_error(&provider, &e.body.to_string()),
    }
}

/// Why a verified identity does not sign in: a code of the sign-in page, or an internal error.
enum OidcError {
    Code(&'static str),
    Api(ApiError),
}

impl<E: Into<ApiError>> From<E> for OidcError {
    fn from(e: E) -> Self {
        OidcError::Api(e.into())
    }
}

/// Keeps the identity's verified email claim and confirms the user's matching commit email (E2.1).
async fn record_verified_email(app: &App, c: &super::oidc::Claims, uid: i64) -> ApiResult<()> {
    sqlx::query("UPDATE oidc_identities SET email = ? WHERE issuer = ? AND subject = ?")
        .bind(c.email.as_ref().filter(|_| c.email_verified))
        .bind(&c.issuer)
        .bind(&c.subject)
        .execute(&app.db)
        .await?;
    crate::api::identity::confirm_from_oidc(app, uid).await
}

async fn oidc_complete(
    app: &App,
    provider: &str,
    pending: super::oidc::PendingAuth,
    c: super::oidc::Claims,
    ip: IpAddr,
    ua: Option<&str>,
) -> Result<Response, OidcError> {
    let existing: Option<(i64,)> =
        sqlx::query_as("SELECT user_id FROM oidc_identities WHERE issuer = ? AND subject = ?")
            .bind(&c.issuer)
            .bind(&c.subject)
            .fetch_optional(&app.db)
            .await?;
    if let Some(uid) = pending.link_user_id {
        if let Some((other,)) = existing {
            if other != uid {
                return Err(OidcError::Code("linked"));
            }
        } else {
            sqlx::query("INSERT INTO oidc_identities (user_id, provider, issuer, subject, created_at) VALUES (?,?,?,?,?)")
                .bind(uid)
                .bind(provider)
                .bind(&c.issuer)
                .bind(&c.subject)
                .bind(db::now())
                .execute(&app.db)
                .await?;
        }
        record_verified_email(app, &c, uid).await?;
        return Ok(Redirect::to(&pending.redirect).into_response());
    }
    let user = match existing {
        Some((uid,)) => user_by_id(app, uid)
            .await?
            .ok_or(OidcError::Code("no_account"))?,
        None => {
            if !super::oidc::auto_create(app, provider) {
                return Err(OidcError::Code("no_account"));
            }
            let base: String = c
                .preferred_username
                .clone()
                .or_else(|| {
                    c.email
                        .as_ref()
                        .and_then(|e| e.split('@').next().map(str::to_string))
                })
                .unwrap_or_else(|| "user".into())
                .chars()
                .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
                .collect::<String>()
                .trim_matches(|ch: char| !ch.is_ascii_alphanumeric())
                .to_string();
            let base = if valid_username(&base) {
                base
            } else {
                format!("user{}", crypto::random_alnum(6).to_lowercase())
            };
            let mut user = None;
            for i in 0..20 {
                let candidate = if i == 0 {
                    base.clone()
                } else {
                    format!("{base}{i}")
                };
                if name_retired(app, &candidate).await? {
                    continue;
                }
                match insert_user(
                    app,
                    &candidate,
                    c.name.as_deref().unwrap_or(&candidate),
                    false,
                    "active",
                )
                .await
                {
                    Ok(u) => {
                        user = Some(u);
                        break;
                    }
                    Err(e) if e.status == StatusCode::BAD_REQUEST => continue,
                    Err(e) => return Err(e.into()),
                }
            }
            let user = user.ok_or_else(|| ApiError::conflict("could not allocate a username"))?;
            sqlx::query("INSERT INTO oidc_identities (user_id, provider, issuer, subject, created_at) VALUES (?,?,?,?,?)")
                .bind(user.id)
                .bind(provider)
                .bind(&c.issuer)
                .bind(&c.subject)
                .bind(db::now())
                .execute(&app.db)
                .await?;
            user
        }
    };
    if !user.active() {
        return Err(OidcError::Code("blocked"));
    }
    record_verified_email(app, &c, user.id).await?;
    let (token, methods) = complete_first_factor(app, &user, ip, ua, false).await?;
    let target = if methods.is_empty() {
        pending.redirect
    } else {
        format!(
            "/users/sign_in?mfa=1&redirect={}",
            percent_encoding::utf8_percent_encode(
                &pending.redirect,
                percent_encoding::NON_ALPHANUMERIC
            )
        )
    };
    let max_age = if methods.is_empty() {
        super::SESSION_TTL_SECS
    } else {
        super::MFA_SESSION_TTL_SECS
    };
    Ok(with_cookie(
        Redirect::to(&target).into_response(),
        super::session_cookie_header(&token, max_age),
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn redirects_stay_on_the_site() {
        let go = |r: &str| super::safe_redirect(Some(r.into()));
        assert_eq!(go("/a/b?c=d#e"), "/a/b?c=d#e");
        for bad in [
            "//evil.example",
            "/\t/evil.example",
            "/\n/evil.example",
            "/\\evil.example",
            "https://evil.example",
            "/ /x",
            "",
        ] {
            assert_eq!(go(bad), "/", "{bad:?}");
        }
    }
}
