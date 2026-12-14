//! Repository mirrors (SPEC-EVOLUTIVA E4.5): push mirrors after pushes (at most every 5 minutes)
//! and pull mirrors every `mirrors.min_interval`. HTTPS only; credentials are encrypted at rest
//! and reach git through the environment (`http.extraHeader`), never through arguments; the host
//! is resolved and checked by gitrs (the webhook SSRF rules) and pinned with `http.curloptResolve`.
//! Mirrors run in the sequential job queue.

use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use serde_json::{Value, json};

use crate::auth::Auth;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::git::cmd;
use crate::git::hooks::RefUpdate;
use crate::models::MAINTAINER;
use crate::params::Params;
use crate::perm;
use crate::state::{App, AppState};

/// Push mirrors run at most this often per mirror.
const PUSH_INTERVAL: i64 = 300;
const MIRROR_TIMEOUT: u64 = 600;

pub fn router() -> Router<AppState> {
    let m = "/api/v4/projects/{id}/remote_mirrors";
    Router::new()
        .route(m, get(list).post(create))
        .route(
            &format!("{m}/{{mid}}"),
            get(show).put(update).delete(remove),
        )
        .route(&format!("{m}/{{mid}}/sync"), post(sync_now))
        .route(
            "/api/v4/projects/{id}/mirror/pull",
            get(pull_show).put(pull_update).post(pull_now),
        )
}

/// Splits `https://user:pass@host/path` into the URL without credentials and "user:pass".
fn split_url(raw: &str) -> ApiResult<(String, Option<String>)> {
    let mut u = url::Url::parse(raw.trim())
        .map_err(|_| ApiError::validation("url", "is blocked: Only valid URLs are allowed"))?;
    if u.scheme() != "https" {
        return Err(ApiError::validation(
            "url",
            "is blocked: Only allowed schemes are https",
        ));
    }
    if u.host_str().is_none() {
        return Err(ApiError::validation("url", "is blocked: URL has no host"));
    }
    let user = percent_encoding::percent_decode_str(u.username())
        .decode_utf8_lossy()
        .to_string();
    let pass = u.password().map(|p| {
        percent_encoding::percent_decode_str(p)
            .decode_utf8_lossy()
            .to_string()
    });
    let creds = (!user.is_empty() || pass.is_some())
        .then(|| format!("{user}:{}", pass.unwrap_or_default()));
    let _ = u.set_username("");
    let _ = u.set_password(None);
    Ok((u.to_string(), creds))
}

/// The URL as shown: credentials masked.
fn shown(url: &str, has_creds: bool) -> String {
    if has_creds {
        url.replacen("https://", "https://*****:*****@", 1)
    } else {
        url.to_string()
    }
}

/// Strips anything that could echo a secret from git's error output.
fn clean_error(stderr: &str) -> String {
    stderr
        .lines()
        .filter(|l| !l.to_lowercase().contains("authorization"))
        .take(5)
        .collect::<Vec<_>>()
        .join("\n")
}

// ---- Push mirrors ----

#[derive(sqlx::FromRow)]
struct MirrorRow {
    id: i64,
    project_id: i64,
    url: String,
    credentials: Option<Vec<u8>>,
    enabled: bool,
    only_protected_branches: bool,
    keep_divergent_refs: bool,
    update_status: String,
    last_update_started_at: Option<String>,
    last_update_at: Option<String>,
    last_successful_update_at: Option<String>,
    last_error: Option<String>,
    created_by_id: Option<i64>,
}

const M_COLS: &str = "id, project_id, url, credentials, enabled, only_protected_branches, keep_divergent_refs, update_status, \
    last_update_started_at, last_update_at, last_successful_update_at, last_error, created_by_id";

/// Why a mirror may not run: whoever set it up chose where the code goes or comes from, and that
/// holds only while they are an active Maintainer. Saving the mirror again takes it over.
async fn orphaned(
    app: &App,
    project_id: i64,
    user_id: Option<i64>,
) -> Result<Option<String>, String> {
    let e = |e: ApiError| format!("{:?}", e.body);
    let user = match user_id {
        Some(id) => crate::auth::user_by_id(app, id).await.map_err(e)?,
        None => None,
    };
    if let Some(u) = user.filter(|u| u.active()) {
        if u.is_admin {
            return Ok(None);
        }
        if let Some(p) = crate::events::load_project(app, project_id)
            .await
            .map_err(e)?
        {
            let level = perm::member_level(app, &p, u.id).await.map_err(e)?;
            if level.unwrap_or(0) >= MAINTAINER {
                return Ok(None);
            }
        }
    }
    Ok(Some(
        "The user who set up this mirror is no longer a Maintainer: save the mirror again to take it over"
            .into(),
    ))
}

fn mirror_json(m: &MirrorRow) -> Value {
    json!({
        "id": m.id, "enabled": m.enabled, "url": shown(&m.url, m.credentials.is_some()), "update_status": m.update_status,
        "last_update_started_at": m.last_update_started_at, "last_update_at": m.last_update_at,
        "last_successful_update_at": m.last_successful_update_at, "last_error": m.last_error,
        "only_protected_branches": m.only_protected_branches, "keep_divergent_refs": m.keep_divergent_refs,
        "auth_method": "password", "mirror_branch_regex": null,
    })
}

async fn find(app: &App, project_id: i64, mid: i64) -> ApiResult<MirrorRow> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {M_COLS} FROM remote_mirrors WHERE id = ? AND project_id = ?"
    )))
    .bind(mid)
    .bind(project_id)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found("Remote Mirror"))
}

async fn list(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let rows: Vec<MirrorRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {M_COLS} FROM remote_mirrors WHERE project_id = ? ORDER BY id"
    )))
    .bind(ctx.id())
    .fetch_all(&app.db)
    .await?;
    Ok(Json(Value::Array(rows.iter().map(mirror_json).collect())))
}

async fn show(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, mid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    Ok(Json(mirror_json(&find(&app, ctx.id(), mid).await?)))
}

async fn create(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let (url, creds) = split_url(&p.req("url")?)?;
    check_url(&app, &url).await?;
    let mid: i64 = sqlx::query_scalar(
        "INSERT INTO remote_mirrors (project_id, url, credentials, enabled, only_protected_branches, keep_divergent_refs, created_at, created_by_id) \
         VALUES (?,?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(ctx.id())
    .bind(&url)
    .bind(creds.map(|c| app.key.encrypt_str(&c)))
    .bind(p.flag("enabled")?)
    .bind(p.flag("only_protected_branches")?)
    .bind(p.flag("keep_divergent_refs")?)
    .bind(db::now())
    .bind(ctx.user()?.id)
    .fetch_one(&app.db)
    .await?;
    Ok(super::created(mirror_json(
        &find(&app, ctx.id(), mid).await?,
    )))
}

/// Rejects URLs gitrs may not reach (same rules as webhooks), when the mirror is saved.
async fn check_url(app: &App, url: &str) -> ApiResult<()> {
    let parsed = url::Url::parse(url).map_err(|_| ApiError::validation("url", "is invalid"))?;
    crate::webhooks::check_target(app, &parsed)
        .await
        .map(|_| ())
        .map_err(|e| ApiError::validation("url", format!("is blocked: {e}")))
}

async fn update(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, mid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let m = find(&app, ctx.id(), mid).await?;
    let (url, creds) = match p.text("url") {
        Some(u) => {
            let (url, creds) = split_url(&u)?;
            check_url(&app, &url).await?;
            (url, creds.map(|c| app.key.encrypt_str(&c)))
        }
        None => (m.url.clone(), m.credentials.clone()),
    };
    sqlx::query("UPDATE remote_mirrors SET url = ?, credentials = ?, enabled = ?, only_protected_branches = ?, keep_divergent_refs = ?, created_by_id = ? WHERE id = ?")
        .bind(&url)
        .bind(creds)
        .bind(p.bool("enabled")?.unwrap_or(m.enabled))
        .bind(p.bool("only_protected_branches")?.unwrap_or(m.only_protected_branches))
        .bind(p.bool("keep_divergent_refs")?.unwrap_or(m.keep_divergent_refs))
        .bind(ctx.user()?.id)
        .bind(mid)
        .execute(&app.db)
        .await?;
    Ok(Json(mirror_json(&find(&app, ctx.id(), mid).await?)))
}

async fn remove(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, mid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    find(&app, ctx.id(), mid).await?;
    sqlx::query("DELETE FROM remote_mirrors WHERE id = ?")
        .bind(mid)
        .execute(&app.db)
        .await?;
    Ok(super::no_content())
}

async fn sync_now(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, mid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    find(&app, ctx.id(), mid).await?;
    crate::queue::enqueue_unique(
        &app,
        "push_mirror",
        json!({"mirror_id": mid, "manual": true}),
        0,
    )
    .await?;
    Ok(axum::response::IntoResponse::into_response(
        axum::http::StatusCode::NO_CONTENT,
    ))
}

/// After a push: schedule the project's enabled push mirrors, at most once per 5 minutes each.
pub async fn after_push(app: &App, project_id: i64) -> ApiResult<()> {
    let rows: Vec<(i64, Option<String>)> =
        sqlx::query_as("SELECT id, last_update_started_at FROM remote_mirrors WHERE project_id = ? AND enabled = 1")
            .bind(project_id)
            .fetch_all(&app.db)
            .await?;
    for (mid, last) in rows {
        let wait = last
            .as_deref()
            .and_then(db::parse_time)
            .map(|t| (PUSH_INTERVAL - (chrono::Utc::now() - t).num_seconds()).max(0))
            .unwrap_or(0);
        crate::queue::enqueue_unique(app, "push_mirror", json!({"mirror_id": mid}), wait).await?;
    }
    Ok(())
}

/// The `push_mirror` job. Queued by a push, it does nothing if the mirror was turned off since
/// (`manual`: a Maintainer asked for it, also while it is off).
pub async fn push_job(app: &App, payload: &Value) -> Result<(), String> {
    let mid = payload["mirror_id"].as_i64().unwrap_or(0);
    let m: Option<MirrorRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {M_COLS} FROM remote_mirrors WHERE id = ?"
    )))
    .bind(mid)
    .fetch_optional(&app.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some(m) = m else { return Ok(()) };
    if !m.enabled && payload["manual"] != true {
        return Ok(());
    }
    if let Some(why) = orphaned(app, m.project_id, m.created_by_id).await? {
        sqlx::query("UPDATE remote_mirrors SET enabled = 0, update_status = 'failed', last_error = ? WHERE id = ?")
            .bind(why)
            .bind(mid)
            .execute(&app.db)
            .await
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    let now = db::now();
    let _ = sqlx::query("UPDATE remote_mirrors SET update_status = 'started', last_update_started_at = ? WHERE id = ?").bind(&now).bind(mid).execute(&app.db).await;
    let force = if m.keep_divergent_refs { "" } else { "+" };
    let mut specs = vec![];
    if m.only_protected_branches {
        let rules = crate::git::hooks::protected_branches(app, m.project_id)
            .await
            .map_err(|e| e.to_string())?;
        let branches = cmd::run(
            app,
            &app.cfg.repo_path(m.project_id),
            &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
            None,
            &[],
        )
        .await
        .map_err(|e| format!("{:?}", e.body))?
        .text();
        for b in branches.lines() {
            if crate::git::hooks::matching_rule(&rules, b).is_some() {
                specs.push(format!("{force}refs/heads/{b}:refs/heads/{b}"));
            }
        }
    } else {
        specs.push(format!("{force}refs/heads/*:refs/heads/*"));
        specs.push(format!("{force}refs/tags/*:refs/tags/*"));
    }
    let refs: Vec<&str> = specs.iter().map(String::as_str).collect();
    let res = git_remote_push(app, &m, &refs).await;
    let (status, err) = match res {
        Ok(()) => ("finished", None),
        Err(e) => ("failed", Some(e)),
    };
    let done = db::now();
    let _ = sqlx::query(
        "UPDATE remote_mirrors SET update_status = ?, last_update_at = ?, last_error = ?, \
         last_successful_update_at = CASE WHEN ? = 'finished' THEN ? ELSE last_successful_update_at END WHERE id = ?",
    )
    .bind(status)
    .bind(&done)
    .bind(&err)
    .bind(status)
    .bind(&done)
    .bind(mid)
    .execute(&app.db)
    .await;
    Ok(())
}

async fn git_remote_push(app: &App, m: &MirrorRow, refs: &[&str]) -> Result<(), String> {
    if refs.is_empty() {
        return Ok(());
    }
    let out = git_remote_with_specs(
        app,
        m.project_id,
        &m.url,
        m.credentials.as_deref(),
        &["push", "--porcelain"],
        refs,
    )
    .await?;
    if out.ok() {
        Ok(())
    } else {
        Err(clean_error(&out.stderr))
    }
}

/// Runs `git <args> <url> <specs…>` against a mirror: host checked and pinned, credentials in
/// the environment, never in arguments.
async fn git_remote_with_specs(
    app: &App,
    project_id: i64,
    url: &str,
    creds: Option<&[u8]>,
    args: &[&str],
    specs: &[&str],
) -> Result<cmd::GitOutput, String> {
    let parsed = url::Url::parse(url).map_err(|e| e.to_string())?;
    let (host, addr) = crate::webhooks::check_target(app, &parsed).await?;
    let mut config = vec![
        (
            "http.curloptResolve".to_string(),
            format!("{host}:{}:{}", addr.port(), addr.ip()),
        ),
        ("http.followRedirects".to_string(), "false".to_string()),
    ];
    if let Some(c) = creds.and_then(|c| app.key.decrypt_str(c)) {
        config.push((
            "http.extraHeader".into(),
            format!(
                "Authorization: Basic {}",
                base64::engine::general_purpose::STANDARD.encode(c)
            ),
        ));
    }
    let keys: Vec<String> = (0..config.len())
        .map(|i| format!("GIT_CONFIG_KEY_{i}"))
        .collect();
    let vals: Vec<String> = (0..config.len())
        .map(|i| format!("GIT_CONFIG_VALUE_{i}"))
        .collect();
    let mut env: Vec<(&str, String)> = vec![("GIT_CONFIG_COUNT", config.len().to_string())];
    for (i, (k, v)) in config.into_iter().enumerate() {
        env.push((keys[i].as_str(), k));
        env.push((vals[i].as_str(), v));
    }
    let mut full: Vec<&str> = args.to_vec();
    full.push(url);
    full.extend_from_slice(specs);
    cmd::run_timeout(
        app,
        &app.cfg.repo_path(project_id),
        &full,
        &env,
        MIRROR_TIMEOUT,
    )
    .await
    .map_err(|e| {
        e.body["message"]
            .as_str()
            .unwrap_or("git failed")
            .to_string()
    })
}

// ---- Pull mirror ----

#[derive(sqlx::FromRow)]
struct PullRow {
    pull_mirror_url: Option<String>,
    pull_mirror_credentials: Option<Vec<u8>>,
    pull_mirror_enabled: bool,
    pull_mirror_trigger_builds: bool,
    pull_mirror_only_protected: bool,
    pull_mirror_status: String,
    pull_mirror_last_update_at: Option<String>,
    pull_mirror_last_successful_at: Option<String>,
    pull_mirror_last_error: Option<String>,
    pull_mirror_user_id: Option<i64>,
}

async fn pull_row(app: &App, project_id: i64) -> ApiResult<PullRow> {
    Ok(sqlx::query_as(
        "SELECT pull_mirror_url, pull_mirror_credentials, pull_mirror_enabled, pull_mirror_trigger_builds, pull_mirror_only_protected, \
         pull_mirror_status, pull_mirror_last_update_at, pull_mirror_last_successful_at, pull_mirror_last_error, pull_mirror_user_id FROM projects WHERE id = ?",
    )
    .bind(project_id)
    .fetch_one(&app.db)
    .await?)
}

fn pull_json(project_id: i64, r: &PullRow) -> Value {
    json!({
        "id": project_id, "url": r.pull_mirror_url.as_deref().map(|u| shown(u, r.pull_mirror_credentials.is_some())),
        "enabled": r.pull_mirror_enabled, "mirror_trigger_builds": r.pull_mirror_trigger_builds,
        "only_mirror_protected_branches": r.pull_mirror_only_protected, "mirror_overwrites_diverged_branches": true,
        "update_status": r.pull_mirror_status, "last_update_at": r.pull_mirror_last_update_at,
        "last_update_started_at": r.pull_mirror_last_update_at, "last_successful_update_at": r.pull_mirror_last_successful_at,
        "last_error": r.pull_mirror_last_error,
    })
}

async fn pull_show(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    Ok(Json(pull_json(ctx.id(), &pull_row(&app, ctx.id()).await?)))
}

/// `PUT P/mirror/pull` (`url`, `enabled`, `mirror_trigger_builds`, `only_mirror_protected_branches`).
async fn pull_update(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let r = pull_row(&app, ctx.id()).await?;
    let (url, creds) = match p.text("url") {
        Some(u) => {
            let (url, creds) = split_url(&u)?;
            check_url(&app, &url).await?;
            (Some(url), creds.map(|c| app.key.encrypt_str(&c)))
        }
        // An empty url removes the mirror and its credentials.
        None if p.has("url") => (None, None),
        None => (r.pull_mirror_url.clone(), r.pull_mirror_credentials.clone()),
    };
    let enabled = p
        .bool("enabled")?
        .unwrap_or(r.pull_mirror_enabled && url.is_some());
    if enabled && url.is_none() {
        return Err(ApiError::validation("url", "can't be blank"));
    }
    sqlx::query(
        "UPDATE projects SET pull_mirror_url = ?, pull_mirror_credentials = ?, pull_mirror_enabled = ?, pull_mirror_trigger_builds = ?, \
         pull_mirror_only_protected = ?, pull_mirror_user_id = ? WHERE id = ?",
    )
    .bind(&url)
    .bind(creds)
    .bind(enabled)
    .bind(p.bool("mirror_trigger_builds")?.unwrap_or(r.pull_mirror_trigger_builds))
    .bind(p.bool("only_mirror_protected_branches")?.unwrap_or(r.pull_mirror_only_protected))
    .bind(ctx.user()?.id)
    .bind(ctx.id())
    .execute(&app.db)
    .await?;
    Ok(Json(pull_json(ctx.id(), &pull_row(&app, ctx.id()).await?)))
}

/// `POST P/mirror/pull`: update now (queued).
async fn pull_now(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    if pull_row(&app, ctx.id()).await?.pull_mirror_url.is_none() {
        return Err(ApiError::bad_request("The project has no pull mirror"));
    }
    crate::queue::enqueue_unique(
        &app,
        "pull_mirror",
        json!({"project_id": ctx.id(), "manual": true}),
        0,
    )
    .await?;
    Ok(axum::response::IntoResponse::into_response(
        axum::http::StatusCode::NO_CONTENT,
    ))
}

/// Housekeeping: queue the pull mirrors not updated for `mirrors.min_interval`.
pub async fn schedule_pulls(app: &App) -> ApiResult<()> {
    let due: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM projects WHERE pull_mirror_enabled = 1 AND pull_mirror_url IS NOT NULL \
         AND (pull_mirror_last_update_at IS NULL OR pull_mirror_last_update_at < ?)",
    )
    .bind(db::in_secs(-(app.cfg.mirror_interval as i64)))
    .fetch_all(&app.db)
    .await?;
    for pid in due {
        crate::queue::enqueue_unique(app, "pull_mirror", json!({"project_id": pid}), 0).await?;
    }
    Ok(())
}

async fn refs(app: &App, project_id: i64) -> std::collections::BTreeMap<String, String> {
    cmd::run(
        app,
        &app.cfg.repo_path(project_id),
        &[
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            "refs/heads",
            "refs/tags",
        ],
        None,
        &[],
    )
    .await
    .map(|o| {
        o.text()
            .lines()
            .filter_map(|l| {
                l.split_once(' ')
                    .map(|(o, r)| (r.to_string(), o.to_string()))
            })
            .collect()
    })
    .unwrap_or_default()
}

/// The `pull_mirror` job: fetch, then the usual post-push work (pipelines only if asked). Like a push
/// mirror, it does nothing once turned off, unless asked for by hand.
pub async fn pull_job(app: &App, payload: &Value) -> Result<(), String> {
    let pid = payload["project_id"].as_i64().unwrap_or(0);
    let Ok(r) = pull_row(app, pid).await else {
        return Ok(());
    };
    let Some(url) = r.pull_mirror_url.clone() else {
        return Ok(());
    };
    if !r.pull_mirror_enabled && payload["manual"] != true {
        return Ok(());
    }
    if let Some(why) = orphaned(app, pid, r.pull_mirror_user_id).await? {
        sqlx::query("UPDATE projects SET pull_mirror_enabled = 0, pull_mirror_status = 'failed', pull_mirror_last_error = ? WHERE id = ?")
            .bind(why)
            .bind(pid)
            .execute(&app.db)
            .await
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    let now = db::now();
    let _ = sqlx::query("UPDATE projects SET pull_mirror_status = 'started', pull_mirror_last_update_at = ? WHERE id = ?").bind(&now).bind(pid).execute(&app.db).await;
    let before = refs(app, pid).await;
    let specs: Vec<String> = if r.pull_mirror_only_protected {
        let rules = crate::git::hooks::protected_branches(app, pid)
            .await
            .map_err(|e| e.to_string())?;
        rules
            .iter()
            .filter(|b| !b.name.contains('*'))
            .map(|b| format!("+refs/heads/{0}:refs/heads/{0}", b.name))
            .collect()
    } else {
        vec![
            "+refs/heads/*:refs/heads/*".into(),
            "+refs/tags/*:refs/tags/*".into(),
        ]
    };
    let specs: Vec<&str> = specs.iter().map(String::as_str).collect();
    let res = git_remote_with_specs(
        app,
        pid,
        &url,
        r.pull_mirror_credentials.as_deref(),
        &["fetch", "--prune", "--quiet", "--no-tags"],
        &specs,
    )
    .await;
    app.repos.forget(&app.cfg.repo_path(pid));
    let err = match res {
        Ok(out) if out.ok() => None,
        Ok(out) => Some(clean_error(&out.stderr)),
        Err(e) => Some(e),
    };
    if err.is_none() {
        let after = refs(app, pid).await;
        let mut updates = vec![];
        for (r, new) in &after {
            let old = before
                .get(r)
                .cloned()
                .unwrap_or_else(|| cmd::ZERO_SHA.into());
            if &old != new {
                updates.push(RefUpdate {
                    old,
                    new: new.clone(),
                    refname: r.clone(),
                    force: true,
                });
            }
        }
        for (r, old) in &before {
            if !after.contains_key(r) {
                updates.push(RefUpdate {
                    old: old.clone(),
                    new: cmd::ZERO_SHA.into(),
                    refname: r.clone(),
                    force: true,
                });
            }
        }
        if !updates.is_empty() {
            // In the name of the Maintainer who set the mirror up: CI jobs need a user.
            crate::events::on_push_opts(
                app,
                pid,
                r.pull_mirror_user_id,
                updates,
                if r.pull_mirror_trigger_builds {
                    crate::events::Ci::Pusher
                } else {
                    crate::events::Ci::Off
                },
            )
            .await
            .map_err(|e| format!("{:?}", e.body))?;
        }
    }
    let done = db::now();
    let _ = sqlx::query(
        "UPDATE projects SET pull_mirror_status = ?, pull_mirror_last_update_at = ?, pull_mirror_last_error = ?, \
         pull_mirror_last_successful_at = CASE WHEN ? IS NULL THEN ? ELSE pull_mirror_last_successful_at END WHERE id = ?",
    )
    .bind(if err.is_none() { "finished" } else { "failed" })
    .bind(&done)
    .bind(&err)
    .bind(&err)
    .bind(&done)
    .bind(pid)
    .execute(&app.db)
    .await;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn credentials_are_split_from_urls() {
        let (u, c) = super::split_url("https://bob:s3cr%40t@git.example.com/x.git").unwrap();
        assert_eq!(
            (u.as_str(), c.as_deref()),
            ("https://git.example.com/x.git", Some("bob:s3cr@t"))
        );
        assert!(super::split_url("http://git.example.com/x.git").is_err());
        assert_eq!(
            super::shown(&u, true),
            "https://*****:*****@git.example.com/x.git"
        );
    }
}
