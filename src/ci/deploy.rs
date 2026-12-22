//! Environments and deployments (SPEC-EVOLUTIVA E5.3). A job with `environment` (action `start`)
//! gets a deployment when it is created, which then follows the job's status; a successful
//! deployment makes the environment available. Stopping runs the `on_stop` job of the last
//! deployment, or marks the environment stopped when there is none.

use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use sqlx::SqliteConnection;

use super::pipeline::{self, JobRow};
use crate::auth::Auth;
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::git::repo;
use crate::models::{DEVELOPER, MAINTAINER, User};
use crate::params::{Params, paginated};
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct EnvRow {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub external_url: Option<String>,
    pub state: String,
    pub tier: String,
    pub auto_stop_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct DeployRow {
    pub id: i64,
    pub project_id: i64,
    pub environment_id: i64,
    pub iid: i64,
    pub r#ref: String,
    pub sha: String,
    pub status: String,
    pub job_id: Option<i64>,
    pub user_id: Option<i64>,
    pub on_stop: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

pub fn router() -> Router<AppState> {
    let p = "/api/v4/projects/{id}";
    Router::new()
        .route(&format!("{p}/environments"), get(list).post(create))
        .route(
            &format!("{p}/environments/{{eid}}"),
            get(show).put(update).delete(remove),
        )
        .route(&format!("{p}/environments/{{eid}}/stop"), post(stop_env))
        .route(&format!("{p}/deployments"), get(deployments))
        .route(&format!("{p}/deployments/{{did}}"), get(deployment))
        .route(
            "/-/projects/{id}/merge_requests/{iid}/deployments",
            get(mr_deployments),
        )
}

fn environment(def: &Value) -> Option<&serde_json::Map<String, Value>> {
    def["environment"].as_object()
}

/// The environment's id, creating it (state `available`) when the name is new. Slugs are unique
/// per project: a clash gets a numeric suffix.
async fn ensure_env(
    conn: &mut SqliteConnection,
    project_id: i64,
    name: &str,
    url: Option<&str>,
    tier: Option<&str>,
) -> ApiResult<i64> {
    if let Some(id) =
        sqlx::query_scalar("SELECT id FROM environments WHERE project_id = ? AND name = ?")
            .bind(project_id)
            .bind(name)
            .fetch_optional(&mut *conn)
            .await?
    {
        return Ok(id);
    }
    let base = pipeline::slug(name, 24);
    let base = if base.is_empty() {
        "env".to_string()
    } else {
        base
    };
    let mut slug = base.clone();
    for n in 2.. {
        let taken: Option<i64> =
            sqlx::query_scalar("SELECT id FROM environments WHERE project_id = ? AND slug = ?")
                .bind(project_id)
                .bind(&slug)
                .fetch_optional(&mut *conn)
                .await?;
        if taken.is_none() {
            break;
        }
        slug = format!("{}-{n}", base.chars().take(20).collect::<String>());
    }
    let now = db::now();
    Ok(sqlx::query_scalar(
        "INSERT INTO environments (project_id, name, slug, external_url, tier, created_at, updated_at) VALUES (?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(project_id)
    .bind(name)
    .bind(&slug)
    .bind(url)
    .bind(tier.unwrap_or("other"))
    .bind(&now)
    .bind(&now)
    .fetch_one(&mut *conn)
    .await?)
}

/// Called in the transaction that creates a job: a deploying job gets its environment and a
/// `created` deployment.
pub async fn on_job_created(
    conn: &mut SqliteConnection,
    project_id: i64,
    job_id: i64,
    def: &Value,
    r#ref: &str,
    sha: &str,
    user_id: Option<i64>,
) -> ApiResult<()> {
    let Some(env) = environment(def) else {
        return Ok(());
    };
    if env.get("action").and_then(Value::as_str) == Some("stop") {
        return Ok(());
    }
    let name = env.get("name").and_then(Value::as_str).unwrap_or_default();
    let eid = ensure_env(
        conn,
        project_id,
        name,
        env.get("url").and_then(Value::as_str),
        env.get("deployment_tier").and_then(Value::as_str),
    )
    .await?;
    let iid: i64 = sqlx::query_scalar("UPDATE projects SET deployment_iid_seq = deployment_iid_seq + 1 WHERE id = ? RETURNING deployment_iid_seq")
        .bind(project_id)
        .fetch_one(&mut *conn)
        .await?;
    let now = db::now();
    sqlx::query(
        "INSERT INTO deployments (project_id, environment_id, iid, ref, sha, status, job_id, user_id, on_stop, created_at, updated_at) \
         VALUES (?,?,?,?,?,'created',?,?,?,?,?)",
    )
    .bind(project_id)
    .bind(eid)
    .bind(iid)
    .bind(r#ref)
    .bind(sha)
    .bind(job_id)
    .bind(user_id)
    .bind(env.get("on_stop").and_then(Value::as_str))
    .bind(&now)
    .bind(&now)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

fn deploy_status(job_status: &str) -> &'static str {
    match job_status {
        "running" => "running",
        "success" => "success",
        "failed" => "failed",
        "canceled" | "canceling" => "canceled",
        "skipped" => "skipped",
        _ => "created",
    }
}

/// Follows a job's new status: its deployment, or for a stop job, the environment's state.
pub async fn job_status(app: &App, j: &JobRow, status: &str) -> ApiResult<()> {
    let def = j.def();
    let Some(env) = environment(&def) else {
        return Ok(());
    };
    let name = env.get("name").and_then(Value::as_str).unwrap_or_default();
    let now = db::now();
    if env.get("action").and_then(Value::as_str) == Some("stop") {
        let state = match status {
            "success" => "stopped",
            "failed" | "canceled" => "available",
            _ => return Ok(()),
        };
        sqlx::query("UPDATE environments SET state = ?, auto_stop_at = CASE WHEN ? = 'stopped' THEN NULL ELSE auto_stop_at END, updated_at = ? WHERE project_id = ? AND name = ? AND state = 'stopping'")
            .bind(state)
            .bind(state)
            .bind(&now)
            .bind(j.project_id)
            .bind(name)
            .execute(&app.db)
            .await?;
        return Ok(());
    }
    let new = deploy_status(status);
    let changed = sqlx::query(
        "UPDATE deployments SET status = ?, updated_at = ? WHERE job_id = ? AND status != ?",
    )
    .bind(new)
    .bind(&now)
    .bind(j.id)
    .bind(new)
    .execute(&app.db)
    .await?;
    if changed.rows_affected() == 0 {
        return Ok(());
    }
    if new == "success" {
        let stop_at = env
            .get("auto_stop_in")
            .and_then(Value::as_str)
            .and_then(super::config::parse_duration)
            .map(|s| db::in_secs(s as i64));
        sqlx::query(
            "UPDATE environments SET state = 'available', external_url = COALESCE(?, external_url), \
             auto_stop_at = CASE WHEN EXISTS (SELECT 1 FROM deployments d WHERE d.environment_id = environments.id AND d.status = 'success' \
               AND d.id > (SELECT id FROM deployments WHERE job_id = ?)) THEN auto_stop_at ELSE ? END, updated_at = ? WHERE project_id = ? AND name = ?",
        )
        .bind(env.get("url").and_then(Value::as_str))
        .bind(j.id)
        .bind(stop_at)
        .bind(&now)
        .bind(j.project_id)
        .bind(name)
        .execute(&app.db)
        .await?;
    }
    if matches!(new, "running" | "success" | "failed" | "canceled") {
        hook(app, j.id).await?;
    }
    Ok(())
}

async fn last_deployment(app: &App, env_id: i64) -> ApiResult<Option<DeployRow>> {
    // The last successful one, else the latest.
    Ok(sqlx::query_as("SELECT * FROM deployments WHERE environment_id = ? ORDER BY status = 'success' DESC, id DESC LIMIT 1")
        .bind(env_id)
        .fetch_optional(&app.db)
        .await?)
}

/// May the job be started for this user: active, and with the rights its pipeline needs?
async fn may_start(app: &App, j: &JobRow, user_id: Option<i64>) -> ApiResult<bool> {
    let user = match user_id {
        Some(id) => crate::auth::user_by_id(app, id).await?.filter(User::active),
        None => None,
    };
    let (Some(u), Some(p), Some(pl)) = (
        user,
        crate::events::load_project(app, j.project_id).await?,
        pipeline::pipeline(app, j.pipeline_id).await?,
    ) else {
        return Ok(false);
    };
    let access = if u.is_admin {
        crate::models::OWNER
    } else {
        perm::member_level(app, &p, u.id).await?.unwrap_or(0)
    };
    pipeline::can_run_jobs(app, &pl, access).await
}

/// Stops an environment: runs the last deployment's `on_stop` job when there is one (the
/// environment is `stopping` until it ends), otherwise marks it stopped. The job runs as `user_id`,
/// else as whoever started the pipeline that deployed; 403 if that user may not run it.
pub async fn stop(app: &App, env: &EnvRow, user_id: Option<i64>, force: bool) -> ApiResult<()> {
    let now = db::now();
    let stop_job: Option<JobRow> = match (force, last_deployment(app, env.id).await?) {
        (false, Some(d)) if d.on_stop.is_some() => {
            sqlx::query_as(
                "SELECT * FROM jobs WHERE pipeline_id = (SELECT pipeline_id FROM jobs WHERE id = ?) AND name = ? AND retried = 0 ORDER BY id DESC LIMIT 1",
            )
            .bind(d.job_id)
            .bind(&d.on_stop)
            .fetch_optional(&app.db)
            .await?
        }
        _ => None,
    };
    let Some(sj) = stop_job else {
        sqlx::query("UPDATE environments SET state = 'stopped', auto_stop_at = NULL, updated_at = ? WHERE id = ?")
            .bind(&now)
            .bind(env.id)
            .execute(&app.db)
            .await?;
        return Ok(());
    };
    // Not the job's current user, which is whoever ran it last.
    let user_id = match user_id {
        Some(id) => Some(id),
        None => pipeline::pipeline(app, sj.pipeline_id)
            .await?
            .and_then(|p| p.user_id),
    };
    let idle = matches!(
        sj.status.as_str(),
        "manual" | "success" | "failed" | "canceled" | "skipped"
    );
    if idle && !may_start(app, &sj, user_id).await? {
        return Err(ApiError::forbidden_msg(
            "You do not have permission to run the stop job of this environment",
        ));
    }
    sqlx::query("UPDATE environments SET state = 'stopping', auto_stop_at = NULL, updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(env.id)
        .execute(&app.db)
        .await?;
    match sj.status.as_str() {
        "manual" => pipeline::start_manual(app, &sj, user_id).await,
        "success" | "failed" | "canceled" | "skipped" => {
            let user = match user_id {
                Some(id) => crate::auth::user_by_id(app, id).await?,
                None => None,
            };
            pipeline::retry_job(app, sj.id, user.as_ref(), false)
                .await
                .map(|_| ())
        }
        _ => Ok(()), // already on its way
    }
}

/// `stop` without anyone asking for it now: when nobody may run the stop job any more (its user was
/// removed or blocked), the environment is only marked stopped.
async fn stop_unattended(app: &App, env: &EnvRow) -> ApiResult<()> {
    match stop(app, env, None, false).await {
        Err(e) if e.status == axum::http::StatusCode::FORBIDDEN => stop(app, env, None, true).await,
        r => r,
    }
}

/// Deleting a branch stops the environments whose last deployment came from it. The stop job never
/// runs as whoever deletes or merges the branch: the branch's author wrote it.
pub async fn stop_for_branch(app: &App, project_id: i64, branch: &str) -> ApiResult<()> {
    let envs: Vec<EnvRow> = sqlx::query_as(
        "SELECT e.* FROM environments e WHERE e.project_id = ? AND e.state = 'available' \
         AND (SELECT d.ref FROM deployments d WHERE d.environment_id = e.id ORDER BY d.status = 'success' DESC, d.id DESC LIMIT 1) = ?",
    )
    .bind(project_id)
    .bind(branch)
    .fetch_all(&app.db)
    .await?;
    for e in envs {
        stop_unattended(app, &e).await?;
    }
    Ok(())
}

/// Housekeeping: environments past `auto_stop_at`.
pub async fn auto_stop(app: &App) -> ApiResult<()> {
    let envs: Vec<EnvRow> = sqlx::query_as("SELECT * FROM environments WHERE state = 'available' AND auto_stop_at IS NOT NULL AND auto_stop_at <= ?")
        .bind(db::now())
        .fetch_all(&app.db)
        .await?;
    for e in envs {
        stop_unattended(app, &e).await?;
    }
    Ok(())
}

/// The `deployment` webhook event.
async fn hook(app: &App, job_id: i64) -> ApiResult<()> {
    let Some(d): Option<DeployRow> = sqlx::query_as("SELECT * FROM deployments WHERE job_id = ?")
        .bind(job_id)
        .fetch_optional(&app.db)
        .await?
    else {
        return Ok(());
    };
    let any: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM webhooks WHERE project_id = ? AND deployment_events = 1 LIMIT 1",
    )
    .bind(d.project_id)
    .fetch_optional(&app.db)
    .await?;
    if any.is_none() {
        return Ok(());
    }
    let Some(p) = crate::events::load_project(app, d.project_id).await? else {
        return Ok(());
    };
    let e: EnvRow = sqlx::query_as("SELECT * FROM environments WHERE id = ?")
        .bind(d.environment_id)
        .fetch_one(&app.db)
        .await?;
    let user = match d.user_id {
        Some(id) => crate::auth::user_by_id(app, id).await?,
        None => None,
    };
    let sha = d.sha.clone();
    let title = app
        .repos
        .with(app.cfg.repo_path(p.id), move |r| {
            repo::commit_info(
                r,
                gix::ObjectId::from_hex(sha.as_bytes()).map_err(ApiError::internal)?,
            )
        })
        .await
        .ok()
        .map(|c| c.message.lines().next().unwrap_or_default().to_string());
    let web = entities::project_url(app, &p);
    let body = json!({
        "object_kind": "deployment", "status": d.status, "status_changed_at": d.updated_at, "deployment_id": d.id,
        "deployable_id": d.job_id, "deployable_url": d.job_id.map(|j| format!("{web}/-/jobs/{j}")),
        "environment": e.name, "environment_tier": e.tier, "environment_slug": e.slug, "environment_external_url": e.external_url,
        "project": crate::webhooks::project_json(app, &p), "short_sha": d.sha.chars().take(8).collect::<String>(),
        "user": crate::webhooks::user_json(app, user.as_ref()), "user_url": user.as_ref().map(|u| format!("{}/{}", app.cfg.external_url, u.username)),
        "commit_url": format!("{web}/-/commit/{}", d.sha), "commit_title": title, "ref": d.r#ref,
    });
    crate::webhooks::trigger(
        app,
        p.id,
        "deployment_events",
        "Deployment Hook",
        body,
        None,
    )
    .await
}

// ---- API ----

fn env_json(e: &EnvRow) -> Value {
    json!({
        "id": e.id, "name": e.name, "slug": e.slug, "description": null, "external_url": e.external_url, "state": e.state,
        "tier": e.tier, "created_at": e.created_at, "updated_at": e.updated_at, "auto_stop_at": e.auto_stop_at,
        "enable_advanced_logs_querying": false, "logs_api_path": null, "kubernetes_namespace": null, "flux_resource_path": null,
        "cluster_agent": null,
    })
}

async fn deploy_json(
    app: &App,
    ctx: &ProjectCtx,
    d: &DeployRow,
    env: Option<&EnvRow>,
) -> ApiResult<Value> {
    let user = match d.user_id {
        Some(id) => crate::auth::user_by_id(app, id).await?,
        None => None,
    };
    let job = match d.job_id {
        Some(j) => pipeline::job(app, j).await?,
        None => None,
    };
    let deployable = match &job {
        Some(j) => pipeline::job_json(app, ctx, j, None, false).await?,
        None => Value::Null,
    };
    let env = match env {
        Some(e) => env_json(e),
        None => env_json(
            &sqlx::query_as("SELECT * FROM environments WHERE id = ?")
                .bind(d.environment_id)
                .fetch_one(&app.db)
                .await?,
        ),
    };
    Ok(json!({
        "id": d.id, "iid": d.iid, "ref": d.r#ref, "sha": d.sha, "status": d.status, "created_at": d.created_at, "updated_at": d.updated_at,
        "user": user.as_ref().map(|u| entities::user_basic(app, u)), "deployable": deployable, "environment": env,
    }))
}

async fn load_env(app: &App, ctx: &ProjectCtx, eid: i64) -> ApiResult<EnvRow> {
    sqlx::query_as("SELECT * FROM environments WHERE id = ? AND project_id = ?")
        .bind(eid)
        .bind(ctx.id())
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Environment"))
}

async fn read_ctx(app: &App, auth: &Auth, id: &str) -> ApiResult<ProjectCtx> {
    let ctx = perm::project_ctx(app, auth, id).await?;
    ctx.require_code()?;
    Ok(ctx)
}

async fn with_last(app: &App, ctx: &ProjectCtx, e: &EnvRow) -> ApiResult<Value> {
    let mut v = env_json(e);
    let last: Option<DeployRow> = sqlx::query_as(
        "SELECT * FROM deployments WHERE environment_id = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(e.id)
    .fetch_optional(&app.db)
    .await?;
    v["last_deployment"] = match last {
        Some(d) => deploy_json(app, ctx, &d, Some(e)).await?,
        None => Value::Null,
    };
    // GitLab's BasicProjectDetails: the namespace is an object here, not the webhook string.
    let p = &ctx.project;
    let mut pj = entities::project_identity(p);
    pj["namespace"] = entities::namespace_of(app, p);
    pj["web_url"] = json!(entities::project_url(app, p));
    pj["http_url_to_repo"] = json!(format!("{}.git", entities::project_url(app, p)));
    pj["default_branch"] = json!(p.default_branch);
    pj["visibility"] = json!(p.visibility);
    pj["avatar_url"] = crate::avatars::project_url(app, p);
    pj["last_activity_at"] = json!(p.last_activity_at);
    pj["topics"] = json!([]);
    pj["tag_list"] = json!([]);
    v["project"] = pj;
    Ok(v)
}

async fn list(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = read_ctx(&app, &auth, &id).await?;
    let name = p.str("name");
    let search = p
        .str("search")
        .map(|s| format!("%{}%", s.replace(['%', '_'], "")));
    let states = p.str("states");
    if states
        .as_deref()
        .is_some_and(|s| !matches!(s, "available" | "stopping" | "stopped"))
    {
        return Err(ApiError::param("states does not have a valid value"));
    }
    let page = p.page()?;
    let filter = "project_id = ?1 AND (?2 IS NULL OR name = ?2) AND (?3 IS NULL OR name LIKE ?3) AND (?4 IS NULL OR state = ?4)";
    let rows: Vec<EnvRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT * FROM environments WHERE {filter} ORDER BY name LIMIT ?5 OFFSET ?6"
    )))
    .bind(ctx.id())
    .bind(&name)
    .bind(&search)
    .bind(&states)
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM environments WHERE {filter}"
    )))
    .bind(ctx.id())
    .bind(&name)
    .bind(&search)
    .bind(&states)
    .fetch_one(&app.db)
    .await?;
    let mut items = vec![];
    for e in &rows {
        items.push(with_last(&app, &ctx, e).await?);
    }
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

fn tier_param(p: &Params) -> ApiResult<Option<String>> {
    let t = p.str("tier");
    if t.as_deref().is_some_and(|t| {
        !matches!(
            t,
            "production" | "staging" | "testing" | "development" | "other"
        )
    }) {
        return Err(ApiError::param("tier does not have a valid value"));
    }
    Ok(t)
}

fn url_param(p: &Params) -> ApiResult<Option<String>> {
    let u = p.text("external_url");
    if u.as_deref()
        .is_some_and(|u| !(u.starts_with("http://") || u.starts_with("https://")))
    {
        return Err(ApiError::validation(
            "external_url",
            "is blocked: Only allowed schemes are http, https",
        ));
    }
    Ok(u)
}

async fn create(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let name = p.req("name")?;
    let (url, tier) = (url_param(&p)?, tier_param(&p)?);
    let mut conn = app.db.acquire().await?;
    let exists: Option<i64> =
        sqlx::query_scalar("SELECT id FROM environments WHERE project_id = ? AND name = ?")
            .bind(ctx.id())
            .bind(&name)
            .fetch_optional(&mut *conn)
            .await?;
    if exists.is_some() {
        return Err(ApiError::validation("name", "has already been taken"));
    }
    let eid = ensure_env(&mut conn, ctx.id(), &name, url.as_deref(), tier.as_deref()).await?;
    drop(conn);
    let e = load_env(&app, &ctx, eid).await?;
    Ok(crate::api::created(with_last(&app, &ctx, &e).await?))
}

async fn show(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, eid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = read_ctx(&app, &auth, &id).await?;
    let e = load_env(&app, &ctx, eid).await?;
    Ok(Json(with_last(&app, &ctx, &e).await?))
}

async fn update(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, eid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let e = load_env(&app, &ctx, eid).await?;
    if p.has("name") && p.str("name").as_deref() != Some(e.name.as_str()) {
        return Err(ApiError::bad_request(
            "the name of an environment cannot be changed",
        ));
    }
    let url = if p.has("external_url") {
        url_param(&p)?
    } else {
        e.external_url.clone()
    };
    let tier = tier_param(&p)?.unwrap_or(e.tier.clone());
    sqlx::query("UPDATE environments SET external_url = ?, tier = ?, updated_at = ? WHERE id = ?")
        .bind(url)
        .bind(tier)
        .bind(db::now())
        .bind(e.id)
        .execute(&app.db)
        .await?;
    let e = load_env(&app, &ctx, eid).await?;
    Ok(Json(with_last(&app, &ctx, &e).await?))
}

async fn remove(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, eid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let e = load_env(&app, &ctx, eid).await?;
    if e.state != "stopped" {
        return Err(ApiError::forbidden_msg(
            "Stop the environment before deleting it",
        ));
    }
    sqlx::query("DELETE FROM environments WHERE id = ?")
        .bind(e.id)
        .execute(&app.db)
        .await?;
    Ok(crate::api::no_content())
}

async fn stop_env(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, eid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let user: &User = ctx.user()?;
    let e = load_env(&app, &ctx, eid).await?;
    if e.state == "available" || (e.state == "stopping" && p.flag("force")?) {
        stop(&app, &e, Some(user.id), p.flag("force")?).await?;
    }
    let e = load_env(&app, &ctx, eid).await?;
    Ok(Json(with_last(&app, &ctx, &e).await?))
}

async fn deployments(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = read_ctx(&app, &auth, &id).await?;
    let status = p.str("status");
    if status.as_deref().is_some_and(|s| {
        !matches!(
            s,
            "created" | "running" | "success" | "failed" | "canceled" | "skipped" | "blocked"
        )
    }) {
        return Err(ApiError::param("status does not have a valid value"));
    }
    let order = match p.str("order_by").as_deref() {
        None | Some("id") => "d.id",
        Some("iid") => "d.iid",
        Some("created_at") => "d.created_at, d.id",
        Some("updated_at") => "d.updated_at, d.id",
        Some("ref") => "d.ref, d.id",
        Some(_) => return Err(ApiError::param("order_by does not have a valid value")),
    };
    let sort = match p.str("sort").as_deref() {
        None | Some("asc") => "ASC",
        Some("desc") => "DESC",
        Some(_) => return Err(ApiError::param("sort does not have a valid value")),
    };
    let order = order
        .split(", ")
        .map(|c| format!("{c} {sort}"))
        .collect::<Vec<_>>()
        .join(", ");
    let env = p.str("environment");
    let page = p.page()?;
    let filter =
        "d.project_id = ?1 AND (?2 IS NULL OR d.status = ?2) AND (?3 IS NULL OR e.name = ?3)";
    let rows: Vec<DeployRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT d.* FROM deployments d JOIN environments e ON e.id = d.environment_id WHERE {filter} ORDER BY {order} LIMIT ?4 OFFSET ?5"
    )))
    .bind(ctx.id())
    .bind(&status)
    .bind(&env)
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM deployments d JOIN environments e ON e.id = d.environment_id WHERE {filter}"
    )))
    .bind(ctx.id())
    .bind(&status)
    .bind(&env)
    .fetch_one(&app.db)
    .await?;
    let mut items = vec![];
    for d in &rows {
        items.push(deploy_json(&app, &ctx, d, None).await?);
    }
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

async fn deployment(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, did)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = read_ctx(&app, &auth, &id).await?;
    let d: DeployRow = sqlx::query_as("SELECT * FROM deployments WHERE id = ? AND project_id = ?")
        .bind(did)
        .bind(ctx.id())
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Deployment"))?;
    Ok(Json(deploy_json(&app, &ctx, &d, None).await?))
}

/// Where the MR's head commit is deployed: the latest deployment per environment.
async fn mr_deployments(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = read_ctx(&app, &auth, &id).await?;
    let sha: Option<String> =
        sqlx::query_scalar("SELECT head_sha FROM merge_requests WHERE project_id = ? AND iid = ?")
            .bind(ctx.id())
            .bind(iid)
            .fetch_optional(&app.db)
            .await?
            .ok_or_else(|| ApiError::not_found("Merge Request"))?;
    let rows: Vec<DeployRow> = sqlx::query_as(
        "SELECT * FROM deployments WHERE id IN (SELECT MAX(id) FROM deployments WHERE project_id = ? AND sha = ? GROUP BY environment_id) ORDER BY id DESC",
    )
    .bind(ctx.id())
    .bind(sha.unwrap_or_default())
    .fetch_all(&app.db)
    .await?;
    let mut out = vec![];
    for d in &rows {
        out.push(deploy_json(&app, &ctx, d, None).await?);
    }
    Ok(Json(Value::Array(out)))
}
