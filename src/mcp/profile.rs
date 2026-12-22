//! Endpoints of the user page `/-/user_settings/mcp` (§11, §13): session and CSRF only, each
//! user sees and changes only their own tokens and calls.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde_json::{Map, Value, json};

use super::tools::{DEFAULT_TOOLSETS, Level, TOOLS, TOOLSETS};
use super::{TOKEN_COLS, TOKEN_PREFIX, TokenRow};
use crate::auth::{Auth, Via};
use crate::crypto;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::models::User;
use crate::params::Params;
use crate::state::{App, AppState};

pub const MAX_TOKENS: i64 = 20;
pub const DEFAULT_DAYS: i64 = 90;
pub const MAX_DAYS: i64 = 365;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/-/profile/mcp/tools", get(tools))
        .route("/-/profile/mcp/tokens", get(list).post(create))
        .route("/-/profile/mcp/tokens/{id}", put(update).delete(revoke))
        .route("/-/profile/mcp/pause_all", post(pause_all))
        .route("/-/profile/mcp/calls", get(calls))
}

fn enabled(app: &App) -> ApiResult<()> {
    if app.cfg.mcp_enabled {
        Ok(())
    } else {
        Err(ApiError::not_found(""))
    }
}

/// Reads: the session cookie through the normal extractor (no CSRF needed for GET).
fn reader(app: &App, auth: &Auth) -> ApiResult<User> {
    enabled(app)?;
    match auth.via {
        Via::Session => auth.user().cloned(),
        _ => Err(ApiError::forbidden_msg(
            "This endpoint is only available to the web UI",
        )),
    }
}

/// Writes: a full session with a valid CSRF token.
async fn writer(app: &App, headers: &HeaderMap) -> ApiResult<User> {
    enabled(app)?;
    Ok(crate::auth::routes::session_user(app, headers).await?.1)
}

/// Writes that mint or extend a credential: also a recent sign-in.
async fn minter(app: &App, headers: &HeaderMap) -> ApiResult<User> {
    enabled(app)?;
    Ok(crate::auth::routes::sudo_user(app, headers).await?.1)
}

async fn tools(State(app): State<AppState>, auth: Auth) -> ApiResult<Json<Value>> {
    reader(&app, &auth)?;
    Ok(Json(json!(
        TOOLS
            .iter()
            .map(|t| json!({
                "name": t.name, "toolset": t.toolset, "level": t.level.name(),
                "idempotent": t.idempotent, "description": super::tools::description(t),
            }))
            .collect::<Vec<_>>()
    )))
}

async fn token_json(app: &App, u: &User, t: &TokenRow) -> ApiResult<Value> {
    // A project the user no longer sees stays in the list, by id only.
    let projects: Vec<(i64, Option<String>, Option<String>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT tp.project_id, n.full_path || '/' || p.path AS shown_path, p.visibility FROM mcp_token_projects tp \
         LEFT JOIN projects p ON p.id = tp.project_id AND {} \
         LEFT JOIN namespaces n ON n.id = p.namespace_id WHERE tp.token_id = ? ORDER BY shown_path IS NULL, shown_path, tp.project_id",
        crate::perm::visibility_filter(Some(u))
    )))
    .bind(t.id)
    .fetch_all(&app.db)
    .await?;
    let calls: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM mcp_calls WHERE token_id = ? AND created_at >= ?")
            .bind(t.id)
            .bind(db::in_secs(-86400))
            .fetch_one(&app.db)
            .await?;
    Ok(json!({
        "id": t.id, "name": t.name, "level": Level::from_i64(t.level).map(Level::name), "toolsets": t.toolsets(),
        "all_projects": t.all_projects,
        "projects": projects.iter().map(|p| json!({"id": p.0, "path": p.1, "visibility": p.2})).collect::<Vec<_>>(),
        "branch_patterns": t.patterns(), "state": t.state(), "paused": t.paused, "revoked": t.revoked,
        "expires_at": t.expires_at, "created_at": t.created_at, "last_used_at": t.last_used_at,
        "last_client": t.last_client, "calls_24h": calls, "throttled_count": t.throttled_count,
        "throttled_at": t.throttled_at,
    }))
}

async fn load(app: &App, user: &User, id: i64) -> ApiResult<TokenRow> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {TOKEN_COLS} FROM mcp_tokens WHERE id = ? AND user_id = ?"
    )))
    .bind(id)
    .bind(user.id)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found("Token"))
}

async fn list(State(app): State<AppState>, auth: Auth) -> ApiResult<Json<Value>> {
    let u = reader(&app, &auth)?;
    let rows: Vec<TokenRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {TOKEN_COLS} FROM mcp_tokens WHERE user_id = ? ORDER BY revoked, id DESC"
    )))
    .bind(u.id)
    .fetch_all(&app.db)
    .await?;
    let mut out = vec![];
    for r in &rows {
        out.push(token_json(&app, &u, r).await?);
    }
    Ok(Json(json!(out)))
}

/// Validated permission fields of a create or edit form.
#[derive(Default)]
struct Perms {
    name: Option<String>,
    level: Option<i64>,
    toolsets: Option<Vec<String>>,
    all_projects: Option<bool>,
    projects: Option<Vec<i64>>,
    patterns: Option<Vec<String>>,
    expires_at: Option<String>,
}

async fn parse_perms(app: &App, user: &User, p: &Params) -> ApiResult<Perms> {
    let mut out = Perms::default();
    if p.has("name") {
        let n = p.text("name").unwrap_or_default();
        if n.is_empty() || n.chars().count() > 255 {
            return Err(ApiError::validation("name", "must be 1 to 255 characters"));
        }
        out.name = Some(n);
    }
    if let Some(l) = p.str("level") {
        out.level =
            Some(Level::parse(&l).ok_or_else(|| {
                ApiError::validation("level", "must be read, write or destructive")
            })? as i64);
    }
    if p.has("toolsets") {
        let mut sets = p.list("toolsets").unwrap_or_default();
        if sets.iter().any(|s| !TOOLSETS.contains(&s.as_str())) {
            return Err(ApiError::validation(
                "toolsets",
                format!("must be among {}", TOOLSETS.join(", ")),
            ));
        }
        sets.sort_by_key(|s| TOOLSETS.iter().position(|t| t == s));
        sets.dedup();
        out.toolsets = Some(sets);
    }
    out.all_projects = p.bool("all_projects")?;
    if p.has("projects") {
        let ids = p.ids("projects")?.unwrap_or_default();
        let auth = Auth {
            user: Some(user.clone()),
            via: Via::Session,
        };
        for id in &ids {
            crate::perm::project_ctx(app, &auth, &id.to_string())
                .await
                .map_err(|_| ApiError::validation("projects", format!("project {id} not found")))?;
        }
        let mut ids = ids;
        ids.sort_unstable();
        ids.dedup();
        out.projects = Some(ids);
    }
    if p.has("branch_patterns") {
        let pats = p.list("branch_patterns").unwrap_or_default();
        if pats.len() > 50
            || pats
                .iter()
                .any(|x| x.len() > 255 || glob::Pattern::new(x).is_err())
        {
            return Err(ApiError::validation(
                "branch_patterns",
                "must be at most 50 valid branch names or wildcards",
            ));
        }
        out.patterns = Some(pats);
    }
    if let Some(e) = p.text("expires_at") {
        let d = chrono::NaiveDate::parse_from_str(&e, "%Y-%m-%d")
            .map_err(|_| ApiError::validation("expires_at", "must be a date (YYYY-MM-DD)"))?;
        let today = chrono::Utc::now().date_naive();
        if d <= today || d > today + chrono::Duration::days(MAX_DAYS) {
            return Err(ApiError::validation(
                "expires_at",
                format!("must be after today and at most {MAX_DAYS} days away"),
            ));
        }
        out.expires_at = Some(e);
    }
    Ok(out)
}

async fn set_projects(
    tx: &mut sqlx::SqliteConnection,
    token_id: i64,
    ids: &[i64],
) -> ApiResult<()> {
    sqlx::query("DELETE FROM mcp_token_projects WHERE token_id = ?")
        .bind(token_id)
        .execute(&mut *tx)
        .await?;
    for id in ids {
        sqlx::query("INSERT INTO mcp_token_projects (token_id, project_id) VALUES (?, ?)")
            .bind(token_id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

fn body_params(b: Value) -> Params {
    Params::from_map(b.as_object().cloned().unwrap_or_default())
}

async fn create(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> ApiResult<Response> {
    let u = minter(&app, &headers).await?;
    let p = body_params(b);
    if !p.has("name") {
        return Err(ApiError::validation("name", "is required"));
    }
    let f = parse_perms(&app, &u, &p).await?;
    let active: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM mcp_tokens WHERE user_id = ? AND revoked = 0")
            .bind(u.id)
            .fetch_one(&app.db)
            .await?;
    if active >= MAX_TOKENS {
        return Err(ApiError::validation(
            "base",
            format!("at most {MAX_TOKENS} MCP tokens per user: revoke one first"),
        ));
    }
    let projects = f.projects.unwrap_or_default();
    let all = f.all_projects.unwrap_or(projects.is_empty());
    if !all && projects.is_empty() {
        return Err(ApiError::validation(
            "projects",
            "choose at least one project",
        ));
    }
    let toolsets = f
        .toolsets
        .unwrap_or_else(|| DEFAULT_TOOLSETS.iter().map(|s| s.to_string()).collect());
    let patterns = f.patterns.unwrap_or_else(|| vec!["llm/*".into()]);
    let expires = f.expires_at.unwrap_or_else(|| {
        (chrono::Utc::now().date_naive() + chrono::Duration::days(DEFAULT_DAYS))
            .format("%Y-%m-%d")
            .to_string()
    });
    let secret = crypto::new_token(TOKEN_PREFIX);
    let mut tx = app.db.begin().await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO mcp_tokens (user_id, name, token_hash, level, toolsets, all_projects, branch_patterns, expires_at, created_at) \
         VALUES (?,?,?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(u.id)
    .bind(f.name.unwrap_or_default())
    .bind(crypto::hash_token(&secret))
    .bind(f.level.unwrap_or(0))
    .bind(json!(toolsets).to_string())
    .bind(all)
    .bind(json!(patterns).to_string())
    .bind(&expires)
    .bind(db::now())
    .fetch_one(&mut *tx)
    .await?;
    if !all {
        set_projects(&mut tx, id, &projects).await?;
    }
    tx.commit().await?;
    let row = load(&app, &u, id).await?;
    let mut v = token_json(&app, &u, &row).await?;
    v["token"] = json!(secret);
    Ok((StatusCode::CREATED, Json(v)).into_response())
}

async fn update(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    // Pausing and resuming change no permission.
    let only_pause = b
        .as_object()
        .is_some_and(|o| o.keys().all(|k| k == "paused"));
    let u = if only_pause {
        writer(&app, &headers).await?
    } else {
        minter(&app, &headers).await?
    };
    let row = load(&app, &u, id).await?;
    if row.revoked {
        return Err(ApiError::conflict("A revoked token cannot be changed"));
    }
    let p = body_params(b);
    let f = parse_perms(&app, &u, &p).await?;
    let all = f.all_projects.unwrap_or(row.all_projects);
    let projects = match f.projects {
        Some(p) => p,
        None => super::token_projects(&app, id).await?,
    };
    if !all && projects.is_empty() {
        return Err(ApiError::validation(
            "projects",
            "choose at least one project",
        ));
    }
    let mut tx = app.db.begin().await?;
    sqlx::query(
        "UPDATE mcp_tokens SET name = ?, level = ?, toolsets = ?, all_projects = ?, branch_patterns = ?, expires_at = ?, paused = ? WHERE id = ?",
    )
    .bind(f.name.unwrap_or(row.name.clone()))
    .bind(f.level.unwrap_or(row.level))
    .bind(f.toolsets.map_or(row.toolsets.clone(), |t| json!(t).to_string()))
    .bind(all)
    .bind(f.patterns.map_or(row.branch_patterns.clone(), |t| json!(t).to_string()))
    .bind(f.expires_at.unwrap_or(row.expires_at.clone()))
    .bind(p.bool("paused")?.unwrap_or(row.paused))
    .bind(id)
    .execute(&mut *tx)
    .await?;
    set_projects(&mut tx, id, if all { &[] } else { &projects }).await?;
    tx.commit().await?;
    let row = load(&app, &u, id).await?;
    Ok(Json(token_json(&app, &u, &row).await?))
}

async fn revoke(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let u = writer(&app, &headers).await?;
    load(&app, &u, id).await?;
    sqlx::query("UPDATE mcp_tokens SET revoked = 1 WHERE id = ?")
        .bind(id)
        .execute(&app.db)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn pause_all(State(app): State<AppState>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let u = writer(&app, &headers).await?;
    let n = sqlx::query(
        "UPDATE mcp_tokens SET paused = 1 WHERE user_id = ? AND revoked = 0 AND paused = 0",
    )
    .bind(u.id)
    .execute(&app.db)
    .await?
    .rows_affected();
    Ok(Json(json!({"paused": n})))
}

#[derive(sqlx::FromRow)]
struct CallRow {
    id: i64,
    token_id: i64,
    token_name: String,
    project_id: Option<i64>,
    project_path: Option<String>,
    tool: String,
    level: i64,
    args: String,
    outcome: String,
    error_code: Option<String>,
    result: Option<String>,
    duration_ms: i64,
    response_bytes: i64,
    client: Option<String>,
    ip: Option<String>,
    created_at: String,
}

/// `YYYY-MM-DD` or RFC 3339 → stored timestamp; a bare `to` date includes that whole day.
fn bound(s: &str, end: bool) -> ApiResult<String> {
    if let Some(t) = db::parse_time(s) {
        return Ok(db::fmt_time(t));
    }
    let d = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .map_err(|_| ApiError::param("from/to must be YYYY-MM-DD or RFC 3339"))?;
    let d = if end {
        d + chrono::Duration::days(1)
    } else {
        d
    };
    Ok(db::fmt_time(d.and_hms_opt(0, 0, 0).unwrap().and_utc()))
}

async fn calls(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Json<Value>> {
    let u = reader(&app, &auth)?;
    let mut sql = vec!["c.user_id = ?".to_string()];
    let mut binds: Vec<Value> = vec![json!(u.id)];
    for (k, col) in [
        ("token_id", "c.token_id"),
        ("project_id", "c.project_id"),
        ("after", "c.id"),
        ("before", "c.id"),
    ] {
        if let Some(v) = p.i64(k)? {
            let op = match k {
                "after" => ">",
                "before" => "<",
                _ => "=",
            };
            sql.push(format!("{col} {op} ?"));
            binds.push(json!(v));
        }
    }
    if let Some(l) = p.text("level") {
        let l = Level::parse(&l).ok_or_else(|| ApiError::param("level is invalid"))?;
        sql.push("c.level = ?".into());
        binds.push(json!(l as i64));
    }
    for (k, col) in [("tool", "c.tool"), ("outcome", "c.outcome")] {
        if let Some(v) = p.text(k) {
            sql.push(format!("{col} = ?"));
            binds.push(json!(v));
        }
    }
    if let Some(f) = p.text("from") {
        sql.push("c.created_at >= ?".into());
        binds.push(json!(bound(&f, false)?));
    }
    if let Some(t) = p.text("to") {
        sql.push("c.created_at < ?".into());
        binds.push(json!(bound(&t, true)?));
    }
    let limit = p.i64("limit")?.unwrap_or(50).clamp(1, 100);
    let q = format!(
        "SELECT c.id, c.token_id, t.name AS token_name, c.project_id, \
         (SELECT n.full_path || '/' || p.path FROM projects p JOIN namespaces n ON n.id = p.namespace_id WHERE p.id = c.project_id AND {}) AS project_path, \
         c.tool, c.level, c.args, c.outcome, c.error_code, c.result, c.duration_ms, c.response_bytes, c.client, c.ip, c.created_at \
         FROM mcp_calls c JOIN mcp_tokens t ON t.id = c.token_id WHERE {} ORDER BY c.id DESC LIMIT ?",
        crate::perm::visibility_filter(Some(&u)),
        sql.join(" AND ")
    );
    let mut query = sqlx::query_as::<_, CallRow>(sqlx::AssertSqlSafe(q));
    for b in &binds {
        query = match b {
            Value::Number(n) => query.bind(n.as_i64()),
            other => query.bind(other.as_str().unwrap_or_default().to_string()),
        };
    }
    let rows = query.bind(limit).fetch_all(&app.db).await?;
    let parse = |s: &str| serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!(s));
    let items: Vec<Value> = rows
        .iter()
        .map(|r| {
            let mut m = Map::new();
            m.insert("id".into(), json!(r.id));
            m.insert("created_at".into(), json!(r.created_at));
            m.insert("token_id".into(), json!(r.token_id));
            m.insert("token_name".into(), json!(r.token_name));
            m.insert("tool".into(), json!(r.tool));
            m.insert(
                "level".into(),
                json!(Level::from_i64(r.level).map(Level::name)),
            );
            m.insert("project_id".into(), json!(r.project_id));
            m.insert("project_path".into(), json!(r.project_path));
            m.insert("args".into(), parse(&r.args));
            m.insert("outcome".into(), json!(r.outcome));
            m.insert("error_code".into(), json!(r.error_code));
            m.insert("result".into(), json!(r.result.as_deref().map(parse)));
            m.insert("duration_ms".into(), json!(r.duration_ms));
            m.insert("response_bytes".into(), json!(r.response_bytes));
            m.insert("client".into(), json!(r.client));
            m.insert("ip".into(), json!(r.ip));
            Value::Object(m)
        })
        .collect();
    let next = (items.len() as i64 == limit)
        .then(|| rows.last().map(|r| r.id))
        .flatten();
    Ok(Json(json!({"items": items, "next_before": next})))
}
