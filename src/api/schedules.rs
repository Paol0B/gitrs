//! Pipeline schedules (SPEC-EVOLUTIVA E5.1): 5-field cron (`croner`) in an IANA time zone
//! (`jiff`, bundled tz database). Each active schedule has one job in the persisted queue, run at
//! `next_run_at`; the job creates the pipeline (source `schedule`) as the owner and queues the next.

use std::str::FromStr;

use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::auth::Auth;
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::models::{DEVELOPER, MAINTAINER, User};
use crate::params::{Params, paginated};
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    let s = "/api/v4/projects/{id}/pipeline_schedules";
    Router::new()
        .route(s, get(list).post(create))
        .route(
            &format!("{s}/{{sid}}"),
            get(show).put(update).delete(remove),
        )
        .route(&format!("{s}/{{sid}}/pipelines"), get(pipelines))
        .route(&format!("{s}/{{sid}}/play"), post(play))
        .route(&format!("{s}/{{sid}}/take_ownership"), post(take_ownership))
        .route(&format!("{s}/{{sid}}/variables"), post(add_var))
        .route(
            &format!("{s}/{{sid}}/variables/{{key}}"),
            get(get_var).put(update_var).delete(delete_var),
        )
}

/// The next occurrence of `cron` after `after`, in time zone `tz`, as a stored timestamp.
pub fn next_run(
    cron: &str,
    tz: &str,
    after: chrono::DateTime<chrono::Utc>,
) -> Result<String, String> {
    if cron.split_whitespace().count() != 5 {
        return Err("cron must have 5 fields".into());
    }
    let c = croner::Cron::from_str(cron).map_err(|e| e.to_string())?;
    let zone = jiff::tz::TimeZone::get(tz).map_err(|_| format!("unknown time zone {tz}"))?;
    let start: jiff::ZonedDateTime = jiff::Timestamp::from_millisecond(after.timestamp_millis())
        .map_err(|e| e.to_string())?
        .to_zoned_datetime(zone);
    let next: jiff::ZonedDateTime = c
        .find_next_occurrence(&start, false)
        .map_err(|e| e.to_string())?;
    let ms = next.timestamp().as_millisecond();
    Ok(db::fmt_time(
        chrono::DateTime::from_timestamp_millis(ms).ok_or("time out of range")?,
    ))
}

#[derive(sqlx::FromRow)]
struct ScheduleRow {
    id: i64,
    project_id: i64,
    description: String,
    r#ref: String,
    cron: String,
    cron_timezone: String,
    next_run_at: Option<String>,
    active: bool,
    owner_id: Option<i64>,
    created_at: String,
    updated_at: String,
}

const COLS: &str = "id, project_id, description, ref, cron, cron_timezone, next_run_at, active, owner_id, created_at, updated_at";

async fn find(app: &App, project_id: i64, sid: i64) -> ApiResult<ScheduleRow> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM pipeline_schedules WHERE id = ? AND project_id = ?"
    )))
    .bind(sid)
    .bind(project_id)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found("Pipeline Schedule"))
}

async fn schedule_json(
    app: &App,
    ctx: &ProjectCtx,
    s: &ScheduleRow,
    full: bool,
) -> ApiResult<Value> {
    let owner = match s.owner_id {
        Some(o) => crate::auth::user_by_id(app, o).await?,
        None => None,
    };
    let last: Option<(i64, String, String, String)> = sqlx::query_as(
        "SELECT id, sha, ref, status FROM pipelines WHERE schedule_id = ? AND project_id = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(s.id)
    .bind(ctx.id())
    .fetch_optional(&app.db)
    .await?;
    let mut v = json!({
        "id": s.id, "description": s.description, "ref": s.r#ref, "cron": s.cron, "cron_timezone": s.cron_timezone,
        "next_run_at": s.next_run_at, "active": s.active, "created_at": s.created_at, "updated_at": s.updated_at,
        "owner": entities::user_opt(app, owner.as_ref()),
        "last_pipeline": last.map(|(id, sha, r, status)| json!({"id": id, "sha": sha, "ref": r, "status": status})),
    });
    if full {
        let vars: Vec<(String, Vec<u8>, String)> =
            sqlx::query_as("SELECT key, value_enc, variable_type FROM pipeline_schedule_variables WHERE schedule_id = ? ORDER BY key")
                .bind(s.id)
                .fetch_all(&app.db)
                .await?;
        // Values are shown only to Maintainers (like project variables).
        let show = ctx.access >= MAINTAINER || ctx.user.as_ref().map(|u| u.id) == s.owner_id;
        v["variables"] = json!(vars
            .iter()
            .map(|(k, val, t)| json!({"key": k, "variable_type": t, "value": if show { app.key.decrypt_str(val) } else { None }}))
            .collect::<Vec<_>>());
    }
    Ok(v)
}

async fn list(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let filter = match p.str("scope").as_deref() {
        None | Some("all") => "",
        Some("active") => " AND active = 1",
        Some("inactive") => " AND active = 0",
        Some(_) => return Err(ApiError::param("scope does not have a valid value")),
    };
    let page = p.page()?;
    let rows: Vec<ScheduleRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM pipeline_schedules WHERE project_id = ?{filter} ORDER BY id LIMIT ? OFFSET ?"
    )))
    .bind(ctx.id())
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM pipeline_schedules WHERE project_id = ?{filter}"
    )))
    .bind(ctx.id())
    .fetch_one(&app.db)
    .await?;
    let mut items = vec![];
    for s in &rows {
        items.push(schedule_json(&app, &ctx, s, false).await?);
    }
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

async fn show(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let s = find(&app, ctx.id(), sid).await?;
    Ok(Json(schedule_json(&app, &ctx, &s, true).await?))
}

/// Recomputes `next_run_at` and queues the run (a stale queued run sees another time and skips).
async fn reschedule(app: &App, sid: i64) -> ApiResult<()> {
    let s: ScheduleRow = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM pipeline_schedules WHERE id = ?"
    )))
    .bind(sid)
    .fetch_one(&app.db)
    .await?;
    let next = if s.active {
        next_run(&s.cron, &s.cron_timezone, chrono::Utc::now()).ok()
    } else {
        None
    };
    sqlx::query("UPDATE pipeline_schedules SET next_run_at = ? WHERE id = ?")
        .bind(&next)
        .bind(sid)
        .execute(&app.db)
        .await?;
    if let Some(n) = next {
        let delay = db::parse_time(&n)
            .map(|t| (t - chrono::Utc::now()).num_seconds().max(0))
            .unwrap_or(0);
        crate::queue::enqueue_unique(
            app,
            "pipeline_schedule",
            json!({"schedule_id": sid, "at": n}),
            delay,
        )
        .await?;
    }
    Ok(())
}

fn validate(cron: &str, tz: &str) -> ApiResult<()> {
    next_run(cron, tz, chrono::Utc::now())
        .map(|_| ())
        .map_err(|e| ApiError::validation("cron", e))
}

async fn check_ref(app: &App, ctx: &ProjectCtx, r: &str) -> ApiResult<()> {
    let r2 = r.to_string();
    let ok = app
        .repos
        .with(app.cfg.repo_path(ctx.id()), move |repo| {
            Ok(
                crate::git::repo::resolve_commit(repo, &format!("refs/heads/{r2}")).is_some()
                    || crate::git::repo::resolve_commit(repo, &format!("refs/tags/{r2}")).is_some(),
            )
        })
        .await?;
    if ok {
        Ok(())
    } else {
        Err(ApiError::validation("ref", "does not exist"))
    }
}

async fn create(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let user = ctx.user()?.clone();
    let cron = p.req("cron")?;
    let tz = p.text("cron_timezone").unwrap_or_else(|| "UTC".into());
    validate(&cron, &tz)?;
    let r = p.req("ref")?.trim_start_matches("refs/heads/").to_string();
    check_ref(&app, &ctx, &r).await?;
    let now = db::now();
    let sid: i64 = sqlx::query_scalar(
        "INSERT INTO pipeline_schedules (project_id, description, ref, cron, cron_timezone, active, owner_id, created_at, updated_at) \
         VALUES (?,?,?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(ctx.id())
    .bind(p.str("description").unwrap_or_default())
    .bind(&r)
    .bind(&cron)
    .bind(&tz)
    .bind(p.bool("active")?.unwrap_or(true))
    .bind(user.id)
    .bind(&now)
    .bind(&now)
    .fetch_one(&app.db)
    .await?;
    reschedule(&app, sid).await?;
    let s = find(&app, ctx.id(), sid).await?;
    Ok(super::created(schedule_json(&app, &ctx, &s, true).await?))
}

/// Its pipelines run as the owner, with what the owner reads: only they decide what runs. A
/// Maintainer takes the ownership first.
fn owns(ctx: &ProjectCtx, s: &ScheduleRow) -> ApiResult<()> {
    match (&ctx.user, s.owner_id) {
        (Some(u), Some(o)) if u.id == o => Ok(()),
        _ => Err(ApiError::forbidden_msg(
            "Only the owner of a schedule can change it: take ownership first",
        )),
    }
}

/// A Maintainer may also turn a schedule off or delete it.
fn may_edit(ctx: &ProjectCtx, s: &ScheduleRow) -> ApiResult<()> {
    if ctx.access >= MAINTAINER || ctx.user.as_ref().map(|u| u.id) == s.owner_id {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

async fn update(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let s = find(&app, ctx.id(), sid).await?;
    may_edit(&ctx, &s)?;
    if ["ref", "cron", "cron_timezone", "description"]
        .iter()
        .any(|k| p.has(k))
        || p.bool("active")? == Some(true)
    {
        owns(&ctx, &s)?;
    }
    let cron = p.text("cron").unwrap_or(s.cron.clone());
    let tz = p.text("cron_timezone").unwrap_or(s.cron_timezone.clone());
    validate(&cron, &tz)?;
    let r = p
        .text("ref")
        .map(|r| r.trim_start_matches("refs/heads/").to_string())
        .unwrap_or(s.r#ref.clone());
    check_ref(&app, &ctx, &r).await?;
    sqlx::query("UPDATE pipeline_schedules SET description = ?, ref = ?, cron = ?, cron_timezone = ?, active = ?, updated_at = ? WHERE id = ?")
        .bind(p.str("description").unwrap_or(s.description.clone()))
        .bind(&r)
        .bind(&cron)
        .bind(&tz)
        .bind(p.bool("active")?.unwrap_or(s.active))
        .bind(db::now())
        .bind(sid)
        .execute(&app.db)
        .await?;
    reschedule(&app, sid).await?;
    let s = find(&app, ctx.id(), sid).await?;
    Ok(Json(schedule_json(&app, &ctx, &s, true).await?))
}

async fn remove(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let s = find(&app, ctx.id(), sid).await?;
    may_edit(&ctx, &s)?;
    let mut tx = app.db.begin().await?;
    for sql in [
        "UPDATE pipelines SET schedule_id = NULL WHERE schedule_id = ?",
        "DELETE FROM pipeline_schedules WHERE id = ?",
    ] {
        sqlx::query(sql).bind(sid).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(super::no_content())
}

async fn pipelines(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    find(&app, ctx.id(), sid).await?;
    let page = p.page()?;
    let rows: Vec<crate::ci::pipeline::PipelineRow> = sqlx::query_as(
        "SELECT * FROM pipelines WHERE schedule_id = ? AND project_id = ? ORDER BY id DESC LIMIT ? OFFSET ?",
    )
    .bind(sid)
    .bind(ctx.id())
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let items = rows
        .iter()
        .map(|pl| crate::ci::pipeline::pipeline_basic(&app, &ctx.project, pl))
        .collect();
    Ok(paginated(&app.cfg.external_url, &p, page, items, None))
}

/// `POST …/:id/play`: runs the schedule now (queued) as the caller, who must be allowed to run
/// pipelines on its ref, without changing its next run.
async fn play(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let s = find(&app, ctx.id(), sid).await?;
    let tag = is_tag(&app, &s).await;
    if !crate::ci::pipeline::can_run(&app, ctx.id(), &s.r#ref, tag, ctx.access).await? {
        return Err(ApiError::forbidden_msg(
            "You do not have permission to run a pipeline on this protected branch",
        ));
    }
    crate::queue::enqueue(
        &app,
        "pipeline_schedule",
        json!({"schedule_id": sid, "play": true, "user_id": ctx.user()?.id}),
        0,
    )
    .await?;
    Ok(super::created(json!({"message": "201 Created"})))
}

/// 201 when the owner changes, 200 when the caller already owns the schedule (as GitLab).
async fn take_ownership(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let user = ctx.user()?.clone();
    let owned = find(&app, ctx.id(), sid).await?.owner_id == Some(user.id);
    sqlx::query("UPDATE pipeline_schedules SET owner_id = ?, updated_at = ? WHERE id = ?")
        .bind(user.id)
        .bind(db::now())
        .bind(sid)
        .execute(&app.db)
        .await?;
    let v = schedule_json(&app, &ctx, &find(&app, ctx.id(), sid).await?, true).await?;
    Ok(if owned {
        Json(v).into_response()
    } else {
        super::created(v)
    })
}

fn var_type(p: &Params) -> ApiResult<String> {
    match p.str("variable_type").as_deref() {
        None | Some("env_var") => Ok("env_var".into()),
        Some("file") => Ok("file".into()),
        Some(_) => Err(ApiError::param("variable_type does not have a valid value")),
    }
}

async fn add_var(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let s = find(&app, ctx.id(), sid).await?;
    owns(&ctx, &s)?;
    let key = p.req("key")?;
    if !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || key.len() > 255 {
        return Err(ApiError::validation(
            "key",
            "can contain only letters, digits and '_'.",
        ));
    }
    let value = p.str("value").unwrap_or_default();
    let t = var_type(&p)?;
    let n = sqlx::query("INSERT OR IGNORE INTO pipeline_schedule_variables (schedule_id, key, value_enc, variable_type) VALUES (?,?,?,?)")
        .bind(sid)
        .bind(&key)
        .bind(app.key.encrypt_str(&value))
        .bind(&t)
        .execute(&app.db)
        .await?;
    if n.rows_affected() == 0 {
        return Err(ApiError::validation("key", "has already been taken"));
    }
    Ok(super::created(
        json!({"key": key, "value": value, "variable_type": t}),
    ))
}

async fn get_var(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sid, key)): Path<(String, i64, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let s = find(&app, ctx.id(), sid).await?;
    may_edit(&ctx, &s)?;
    let (enc, t): (Vec<u8>, String) = sqlx::query_as("SELECT value_enc, variable_type FROM pipeline_schedule_variables WHERE schedule_id = ? AND key = ?")
        .bind(sid)
        .bind(&key)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Variable"))?;
    Ok(Json(
        json!({"key": key, "value": app.key.decrypt_str(&enc).unwrap_or_default(), "variable_type": t}),
    ))
}

async fn update_var(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sid, key)): Path<(String, i64, String)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let s = find(&app, ctx.id(), sid).await?;
    owns(&ctx, &s)?;
    let value = p.str("value").unwrap_or_default();
    let t = var_type(&p)?;
    let n = sqlx::query("UPDATE pipeline_schedule_variables SET value_enc = ?, variable_type = ? WHERE schedule_id = ? AND key = ?")
        .bind(app.key.encrypt_str(&value))
        .bind(&t)
        .bind(sid)
        .bind(&key)
        .execute(&app.db)
        .await?;
    if n.rows_affected() == 0 {
        return Err(ApiError::not_found("Variable"));
    }
    Ok(Json(
        json!({"key": key, "value": value, "variable_type": t}),
    ))
}

/// 202 with the deleted variable (as GitLab).
async fn delete_var(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sid, key)): Path<(String, i64, String)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let s = find(&app, ctx.id(), sid).await?;
    owns(&ctx, &s)?;
    let row: Option<(Vec<u8>, String)> = sqlx::query_as("DELETE FROM pipeline_schedule_variables WHERE schedule_id = ? AND key = ? RETURNING value_enc, variable_type")
        .bind(sid)
        .bind(&key)
        .fetch_optional(&app.db)
        .await?;
    let (enc, t) = row.ok_or_else(|| ApiError::not_found("Variable"))?;
    let value = app.key.decrypt_str(&enc).unwrap_or_default();
    Ok((
        axum::http::StatusCode::ACCEPTED,
        Json(json!({"key": key, "value": value, "variable_type": t})),
    )
        .into_response())
}

/// The `pipeline_schedule` job: creates the pipeline as the owner (`play`: as the user who asked),
/// then queues the next run. If the owner may no longer run pipelines on the ref, the schedule is
/// deactivated.
pub async fn run_job(app: &App, payload: &Value) -> Result<(), String> {
    let e = |e: ApiError| format!("{:?}", e.body);
    let sid = payload["schedule_id"].as_i64().unwrap_or(0);
    let play = payload["play"].as_bool().unwrap_or(false);
    let s: Option<ScheduleRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM pipeline_schedules WHERE id = ?"
    )))
    .bind(sid)
    .fetch_optional(&app.db)
    .await
    .map_err(|x| x.to_string())?;
    let Some(s) = s else { return Ok(()) };
    if !play && (!s.active || s.next_run_at.as_deref() != payload["at"].as_str()) {
        return Ok(()); // superseded by an update
    }
    let runner = if play {
        payload["user_id"].as_i64()
    } else {
        s.owner_id
    };
    let owner: Option<User> = match runner {
        Some(o) => crate::auth::user_by_id(app, o).await.map_err(e)?,
        None => None,
    };
    let project = crate::events::load_project(app, s.project_id)
        .await
        .map_err(e)?
        .ok_or("project gone")?;
    let tag = is_tag(app, &s).await;
    let allowed = match &owner {
        Some(u) if u.active() => {
            let auth = Auth {
                user: Some(u.clone()),
                via: crate::auth::Via::Session,
            };
            match perm::ctx_for(app, &auth, project.clone()).await {
                Ok(ctx) if play => {
                    crate::ci::pipeline::can_run(app, s.project_id, &s.r#ref, tag, ctx.access)
                        .await
                        .unwrap_or(false)
                }
                Ok(ctx) => {
                    super::mr_ops::can_push(app, &ctx, &s.r#ref)
                        .await
                        .unwrap_or(false)
                        || (ctx.access >= DEVELOPER && tag)
                }
                Err(_) => false,
            }
        }
        _ => false,
    };
    if !allowed && play {
        return Ok(());
    }
    if !allowed {
        sqlx::query("UPDATE pipeline_schedules SET active = 0, next_run_at = NULL WHERE id = ?")
            .bind(sid)
            .execute(&app.db)
            .await
            .map_err(|x| x.to_string())?;
        return Ok(());
    }
    let vars: Vec<(String, Vec<u8>, String)> = sqlx::query_as("SELECT key, value_enc, variable_type FROM pipeline_schedule_variables WHERE schedule_id = ?")
        .bind(sid)
        .fetch_all(&app.db)
        .await
        .map_err(|x| x.to_string())?;
    let vars = vars
        .into_iter()
        .map(|(k, v, t)| (k, app.key.decrypt_str(&v).unwrap_or_default(), t))
        .collect();
    let r = s.r#ref.clone();
    let sha = app
        .repos
        .with(app.cfg.repo_path(s.project_id), move |repo| {
            Ok(crate::git::repo::resolve_commit(
                repo,
                &format!("refs/{}/{r}", if tag { "tags" } else { "heads" }),
            ))
        })
        .await
        .map_err(e)?;
    if let Some(sha) = sha
        && let Some(pid) = crate::ci::pipeline::create(
            app,
            &project,
            &s.r#ref,
            tag,
            &sha.to_string(),
            "",
            "schedule",
            owner.as_ref(),
            vars,
        )
        .await
        .map_err(e)?
    {
        sqlx::query("UPDATE pipelines SET schedule_id = ? WHERE id = ?")
            .bind(sid)
            .bind(pid)
            .execute(&app.db)
            .await
            .map_err(|x| x.to_string())?;
    }
    if !play {
        reschedule(app, sid).await.map_err(e)?;
    }
    Ok(())
}

async fn is_tag(app: &App, s: &ScheduleRow) -> bool {
    let r = s.r#ref.clone();
    app.repos
        .with(app.cfg.repo_path(s.project_id), move |repo| {
            Ok(
                crate::git::repo::resolve_commit(repo, &format!("refs/heads/{r}")).is_none()
                    && crate::git::repo::resolve_commit(repo, &format!("refs/tags/{r}")).is_some(),
            )
        })
        .await
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    #[test]
    fn next_runs_follow_the_time_zone() {
        let at = chrono::DateTime::parse_from_rfc3339("2026-12-10T10:02:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert_eq!(
            super::next_run("*/5 * * * *", "UTC", at).unwrap(),
            "2026-12-10T10:05:00.000Z"
        );
        // 09:00 in Rome (UTC+1 in December) is 08:00 UTC.
        assert_eq!(
            super::next_run("0 9 * * *", "Europe/Rome", at).unwrap(),
            "2026-12-11T08:00:00.000Z"
        );
        assert!(super::next_run("0 9 * *", "UTC", at).is_err());
        assert!(super::next_run("0 9 * * *", "Mars/Olympus", at).is_err());
    }
}
