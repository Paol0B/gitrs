//! Request authentication: session cookie (+CSRF), personal access tokens, job tokens.

pub mod oidc;
pub mod opaque;
pub mod routes;
pub mod totp;
pub mod webauthn;

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, header};

use crate::crypto;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::models::User;
use crate::state::{App, AppState};

pub const SESSION_COOKIE: &str = "_gitrs_session";
pub const SESSION_TTL_SECS: i64 = 14 * 86400;
pub const MFA_SESSION_TTL_SECS: i64 = 600;

#[derive(Debug, Clone)]
pub enum Via {
    Anonymous,
    Session,
    Token {
        id: i64,
    },
    Job {
        job_id: i64,
        project_id: i64,
    },
    /// Set only in-process by `/mcp`; `projects` is the token's perimeter (None = all).
    Mcp {
        projects: Option<std::sync::Arc<[i64]>>,
    },
}

#[derive(Debug, Clone)]
pub struct Auth {
    pub user: Option<User>,
    pub via: Via,
}

impl Auth {
    pub fn user(&self) -> ApiResult<&User> {
        self.user.as_ref().ok_or_else(ApiError::unauthorized)
    }
    pub fn user_id(&self) -> Option<i64> {
        self.user.as_ref().map(|u| u.id)
    }
    pub fn admin(&self) -> ApiResult<&User> {
        let u = self.user()?;
        if u.is_admin && !matches!(self.via, Via::Job { .. }) {
            Ok(u)
        } else {
            Err(ApiError::forbidden())
        }
    }
}

pub fn client_ip(app: &App, parts: &Parts) -> IpAddr {
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip())
        .unwrap_or(IpAddr::from([127, 0, 0, 1]));
    real_ip(app, peer, &parts.headers)
}

pub fn real_ip(app: &App, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
    if !app.cfg.is_trusted_proxy(peer) {
        return peer;
    }
    // Walk X-Forwarded-For from the right, skipping trusted proxies.
    let xff = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect::<Vec<_>>()
        .join(",");
    for part in xff.rsplit(',') {
        if let Ok(ip) = part.trim().parse::<IpAddr>()
            && !app.cfg.is_trusted_proxy(ip)
        {
            return ip;
        }
    }
    peer
}

pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|c| {
            c.split(';').find_map(|kv| {
                let (k, v) = kv.trim().split_once('=')?;
                (k == name).then(|| v.to_string())
            })
        })
}

pub fn csrf_for(app: &App, session_token: &str) -> String {
    crypto::b64url(&app.key.mac("csrf", session_token.as_bytes()))
}

pub fn session_cookie_header(token: &str, max_age: i64) -> String {
    format!("{SESSION_COOKIE}={token}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={max_age}")
}

pub fn clear_cookie_header() -> String {
    format!("{SESSION_COOKIE}=; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=0")
}

#[derive(sqlx::FromRow)]
struct SessionRow {
    id: i64,
    user_id: i64,
    stage: String,
    expires_at: String,
    last_seen_at: String,
}

/// Resolves a session cookie. Returns (session id, user, stage).
pub async fn load_session(app: &App, token: &str) -> ApiResult<Option<(i64, User, String)>> {
    let row: Option<SessionRow> = sqlx::query_as(
        "SELECT id, user_id, stage, expires_at, last_seen_at FROM sessions WHERE token_hash = ?",
    )
    .bind(crypto::hash_token(token))
    .fetch_optional(&app.db)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let now = chrono::Utc::now();
    if db::parse_time(&row.expires_at).is_none_or(|e| e < now) {
        sqlx::query("DELETE FROM sessions WHERE id = ?")
            .bind(row.id)
            .execute(&app.db)
            .await?;
        return Ok(None);
    }
    let Some(user) = user_by_id(app, row.user_id).await? else {
        return Ok(None);
    };
    if !user.active() {
        return Ok(None);
    }
    if db::parse_time(&row.last_seen_at).is_none_or(|t| (now - t).num_seconds() > 300) {
        sqlx::query("UPDATE sessions SET last_seen_at = ? WHERE id = ?")
            .bind(db::now())
            .bind(row.id)
            .execute(&app.db)
            .await?;
        touch_activity(app, &user).await;
    }
    Ok(Some((row.id, user, row.stage)))
}

pub async fn touch_activity(app: &App, user: &User) {
    let today = db::today();
    if user.last_activity_on.as_deref() != Some(today.as_str()) {
        let _ = sqlx::query("UPDATE users SET last_activity_on = ? WHERE id = ?")
            .bind(&today)
            .bind(user.id)
            .execute(&app.db)
            .await;
    }
}

pub async fn user_by_id(app: &App, id: i64) -> ApiResult<Option<User>> {
    Ok(sqlx::query_as("SELECT * FROM users WHERE id = ?")
        .bind(id)
        .fetch_optional(&app.db)
        .await?)
}

pub async fn user_by_username(app: &App, username: &str) -> ApiResult<Option<User>> {
    Ok(
        sqlx::query_as("SELECT * FROM users WHERE username = ? COLLATE NOCASE")
            .bind(username)
            .fetch_optional(&app.db)
            .await?,
    )
}

/// Creates a session and returns the cookie token. A full session starts re-authenticated.
pub async fn create_session(
    app: &App,
    user_id: i64,
    stage: &str,
    ip: IpAddr,
    ua: Option<&str>,
) -> ApiResult<String> {
    let token = crypto::b64url(&crypto::random_bytes::<32>());
    let ttl = if stage == "full" {
        SESSION_TTL_SECS
    } else {
        MFA_SESSION_TTL_SECS
    };
    let now = db::now();
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, stage, created_at, expires_at, last_seen_at, ip, user_agent, reauth_at) VALUES (?,?,?,?,?,?,?,?,?)",
    )
    .bind(crypto::hash_token(&token))
    .bind(user_id)
    .bind(stage)
    .bind(&now)
    .bind(db::in_secs(ttl))
    .bind(&now)
    .bind(ip.to_string())
    .bind(ua.map(|s| s.chars().take(255).collect::<String>()))
    .bind((stage == "full").then_some(&now))
    .execute(&app.db)
    .await?;
    Ok(token)
}

#[derive(sqlx::FromRow)]
struct TokenRow {
    id: i64,
    user_id: i64,
    scopes: String,
    revoked: bool,
    expires_at: Option<String>,
    last_used_at: Option<String>,
}

/// Validates a personal access token; returns (token id, scopes, user).
pub async fn personal_token(app: &App, token: &str) -> ApiResult<Option<(i64, Vec<String>, User)>> {
    let row: Option<TokenRow> = sqlx::query_as(
        "SELECT id, user_id, scopes, revoked, expires_at, last_used_at FROM personal_access_tokens WHERE token_hash = ?",
    )
    .bind(crypto::hash_token(token))
    .fetch_optional(&app.db)
    .await?;
    let Some(row) = row else { return Ok(None) };
    if row.revoked
        || row
            .expires_at
            .as_deref()
            .is_some_and(|e| e <= db::today().as_str())
    {
        return Ok(None);
    }
    let Some(user) = user_by_id(app, row.user_id).await? else {
        return Ok(None);
    };
    if !user.active() {
        return Ok(None);
    }
    let stale = row
        .last_used_at
        .as_deref()
        .and_then(db::parse_time)
        .is_none_or(|t| (chrono::Utc::now() - t).num_seconds() > 600);
    if stale {
        sqlx::query("UPDATE personal_access_tokens SET last_used_at = ? WHERE id = ?")
            .bind(db::now())
            .bind(row.id)
            .execute(&app.db)
            .await?;
        touch_activity(app, &user).await;
    }
    let scopes: Vec<String> = serde_json::from_str(&row.scopes).unwrap_or_default();
    Ok(Some((row.id, scopes, user)))
}

/// Is `user` still active and a Developer or above on the project? What they set going earlier (CI
/// jobs, approvals) holds only while they are.
pub async fn active_developer(app: &App, project_id: i64, user: &User) -> ApiResult<bool> {
    if !user.active() || user.is_admin {
        return Ok(user.active());
    }
    let Some(p) = crate::events::load_project(app, project_id).await? else {
        return Ok(false);
    };
    let level = crate::perm::member_level(app, &p, user.id).await?;
    Ok(level.unwrap_or(0) >= crate::models::DEVELOPER)
}

/// Where a job token is accepted: reads of its project (`perm::ctx_for` confines them) and the
/// package registry. It carries the user who started the job, whose script is someone else's, so
/// nothing personal (tokens, keys, todos, comments, other projects) is within its reach.
fn job_token_path(method: &Method, path: &str) -> bool {
    if path.starts_with("/api/v4/packages/") {
        return true;
    }
    if let Some(rest) = path.strip_prefix("/api/v4/projects/") {
        return matches!(*method, Method::GET | Method::HEAD)
            || rest.split('/').nth(1) == Some("packages");
    }
    // Uploads and release downloads of a project.
    matches!(*method, Method::GET | Method::HEAD)
        && !path.starts_with("/api/")
        && !path.starts_with("/-/")
}

/// Validates a CI job token: only valid while the job is running and its user may run it (a job
/// without a user is one of a deleted user).
pub async fn job_token(app: &App, token: &str) -> ApiResult<Option<(i64, i64, Option<User>)>> {
    let row: Option<(i64, i64, Option<i64>, Option<i64>)> =
        sqlx::query_as("SELECT id, project_id, user_id, runner_id FROM jobs WHERE token_hash = ? AND status IN ('running','canceling')")
            .bind(crypto::hash_token(token))
            .fetch_optional(&app.db)
            .await?;
    let Some((job_id, project_id, user_id, runner_id)) = row else {
        return Ok(None);
    };
    // The runner holds the token: it stops with whoever answers for the runner.
    if let Some(r) = runner_id
        && !crate::ci::runner::still_serves(app, r, project_id).await?
    {
        return Ok(None);
    }
    let user = match user_id {
        Some(id) => user_by_id(app, id).await?,
        None => None,
    };
    match &user {
        Some(u) if active_developer(app, project_id, u).await? => {}
        _ => return Ok(None),
    }
    Ok(Some((job_id, project_id, user)))
}

fn header_str<'a>(h: &'a HeaderMap, k: &str) -> Option<&'a str> {
    h.get(k)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

impl FromRequestParts<AppState> for Auth {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        app: &AppState,
    ) -> Result<Self, Self::Rejection> {
        // Resolved in-process by `/mcp` (extensions cannot be set from the network).
        if let Some(a) = parts.extensions.get::<Auth>() {
            return Ok(a.clone());
        }
        let ip = client_ip(app, parts);
        let h = &parts.headers;
        let bearer =
            header_str(h, "authorization").and_then(|a| a.strip_prefix("Bearer ").map(str::trim));
        let pat = header_str(h, "private-token").or(bearer);
        if let Some(tok) = pat {
            if app.limiter.blocked(ip) {
                return Err(ApiError::too_many());
            }
            let Some((id, scopes, user)) = personal_token(app, tok).await? else {
                app.limiter.fail(ip);
                return Err(ApiError::unauthorized());
            };
            let read_only = matches!(parts.method, Method::GET | Method::HEAD);
            let ok = scopes.iter().any(|s| s == "api")
                || (read_only && scopes.iter().any(|s| s == "read_api"));
            if !ok {
                return Err(ApiError::new(
                    axum::http::StatusCode::FORBIDDEN,
                    "insufficient_scope",
                ));
            }
            return Ok(Auth {
                user: Some(user),
                via: Via::Token { id },
            });
        }
        if let Some(tok) = header_str(h, "job-token") {
            let Some((job_id, project_id, user)) = job_token(app, tok).await? else {
                app.limiter.fail(ip);
                return Err(ApiError::unauthorized());
            };
            if !job_token_path(&parts.method, parts.uri.path()) {
                return Err(ApiError::forbidden_msg(
                    "403 Forbidden - the CI job token cannot be used here",
                ));
            }
            return Ok(Auth {
                user,
                via: Via::Job { job_id, project_id },
            });
        }
        if let Some(tok) = cookie(h, SESSION_COOKIE)
            && let Some((_, user, stage)) = load_session(app, &tok).await?
            && stage == "full"
        {
            if !matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS) {
                let sent = header_str(h, "x-csrf-token").unwrap_or("");
                if !crypto::constant_time_eq(sent.as_bytes(), csrf_for(app, &tok).as_bytes()) {
                    return Err(ApiError::new(
                        axum::http::StatusCode::FORBIDDEN,
                        "403 Forbidden - invalid CSRF token",
                    ));
                }
            }
            return Ok(Auth {
                user: Some(user),
                via: Via::Session,
            });
        }
        Ok(Auth {
            user: None,
            via: Via::Anonymous,
        })
    }
}

/// HTTP Basic credentials for git: the password must be a token (PAT or job token).
pub enum GitIdentity {
    Anonymous,
    User {
        user: User,
        scopes: Vec<String>,
        token_id: i64,
    },
    Job {
        project_id: i64,
        user: Option<User>,
    },
}

pub async fn git_basic_auth(
    app: &App,
    headers: &HeaderMap,
    ip: IpAddr,
) -> ApiResult<Option<GitIdentity>> {
    use base64::Engine;
    let Some(v) = header_str(headers, "authorization") else {
        return Ok(Some(GitIdentity::Anonymous));
    };
    let Some(b64) = v.strip_prefix("Basic ") else {
        return Ok(None);
    };
    let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) else {
        return Ok(None);
    };
    let raw = String::from_utf8_lossy(&raw).to_string();
    // Only the token counts: the user name is whatever the client sends.
    let Some((_, pass)) = raw.split_once(':') else {
        return Ok(None);
    };
    if app.limiter.blocked(ip) {
        return Err(ApiError::too_many());
    }
    if let Some((_, project_id, juser)) = job_token(app, pass).await? {
        return Ok(Some(GitIdentity::Job {
            project_id,
            user: juser,
        }));
    }
    if let Some((token_id, scopes, user)) = personal_token(app, pass).await? {
        return Ok(Some(GitIdentity::User {
            user,
            scopes,
            token_id,
        }));
    }
    app.limiter.fail(ip);
    Ok(None)
}
