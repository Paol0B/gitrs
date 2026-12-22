//! Pipelines and jobs (user side of the API).

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, header};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::{created, no_content};
use crate::auth::Auth;
use crate::ci::pipeline::{self, CreateError, JobRow, PipelineRow};
use crate::error::{ApiError, ApiResult};
use crate::models::DEVELOPER;
use crate::params::{Params, paginated};
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    let p = "/api/v4/projects/{id}";
    Router::new()
        .route(&format!("{p}/pipelines"), get(list))
        .route(&format!("{p}/pipeline"), post(create))
        .route(&format!("{p}/pipelines/latest"), get(latest))
        .route(&format!("{p}/pipelines/{{pid}}"), get(show).delete(remove))
        .route(&format!("{p}/pipelines/{{pid}}/retry"), post(retry))
        .route(&format!("{p}/pipelines/{{pid}}/cancel"), post(cancel))
        .route(&format!("{p}/pipelines/{{pid}}/jobs"), get(pipeline_jobs))
        .route(
            &format!("{p}/pipelines/{{pid}}/bridges"),
            get(pipeline_bridges),
        )
        .route(&format!("{p}/jobs"), get(jobs))
        .route(&format!("{p}/jobs/{{jid}}"), get(job))
        .route(&format!("{p}/jobs/{{jid}}/trace"), get(trace))
        .route(&format!("{p}/jobs/{{jid}}/artifacts"), get(artifacts))
        .route(&format!("{p}/jobs/{{jid}}/retry"), post(retry_job))
        .route(&format!("{p}/jobs/{{jid}}/cancel"), post(cancel_job))
        .route(&format!("{p}/jobs/{{jid}}/play"), post(play_job))
}

async fn ctx(app: &App, auth: &Auth, id: &str) -> ApiResult<ProjectCtx> {
    let c = perm::project_ctx(app, auth, id).await?;
    c.require_code()?;
    Ok(c)
}

async fn load_pipeline(app: &App, c: &ProjectCtx, pid: i64) -> ApiResult<PipelineRow> {
    pipeline::pipeline(app, pid)
        .await?
        .filter(|p| p.project_id == c.id())
        .ok_or_else(|| ApiError::not_found("Pipeline"))
}

async fn load_job(app: &App, c: &ProjectCtx, jid: i64) -> ApiResult<JobRow> {
    pipeline::job(app, jid)
        .await?
        .filter(|j| j.project_id == c.id())
        .ok_or_else(|| ApiError::not_found("Job"))
}

const STATUSES: &[&str] = &[
    "created",
    "waiting_for_resource",
    "preparing",
    "pending",
    "running",
    "success",
    "failed",
    "canceled",
    "canceling",
    "skipped",
    "manual",
    "scheduled",
];

async fn list(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let c = ctx(&app, &auth, &id).await?;
    let page = p.page()?;
    let mut sql = vec![format!("project_id = {}", c.id())];
    let mut binds = vec![];
    if let Some(s) = p.text("status") {
        if !STATUSES.contains(&s.as_str()) {
            return Err(ApiError::param("status does not have a valid value"));
        }
        sql.push("status = ?".into());
        binds.push(s);
    }
    match p.str("scope").as_deref() {
        None => {}
        Some("running") => sql.push("status = 'running'".into()),
        Some("pending") => sql.push("status = 'pending'".into()),
        Some("finished") => sql.push("status IN ('success','failed','canceled','skipped')".into()),
        Some("branches") => sql.push("tag = 0".into()),
        Some("tags") => sql.push("tag = 1".into()),
        Some(_) => return Err(ApiError::param("scope does not have a valid value")),
    }
    for k in ["ref", "sha", "source"] {
        if let Some(v) = p.text(k) {
            sql.push(format!("{k} = ?"));
            binds.push(v);
        }
    }
    if let Some(u) = p.text("username") {
        sql.push("user_id IN (SELECT id FROM users WHERE username = ? COLLATE NOCASE)".into());
        binds.push(u);
    }
    if p.flag("yaml_errors")? {
        sql.push("yaml_errors IS NOT NULL".into());
    }
    for (k, op, col) in [
        ("updated_after", ">=", "updated_at"),
        ("updated_before", "<=", "updated_at"),
        ("created_after", ">=", "created_at"),
        ("created_before", "<=", "created_at"),
    ] {
        if let Some(v) = p.text(k) {
            sql.push(format!("{col} {op} ?"));
            binds.push(
                crate::db::parse_time(&v)
                    .map(crate::db::fmt_time)
                    .ok_or_else(|| ApiError::param(format!("{k} is invalid")))?,
            );
        }
    }
    let (col, dir) = p.order(
        &[
            ("id", "id"),
            ("status", "status"),
            ("ref", "ref"),
            ("updated_at", "updated_at"),
            ("user_id", "user_id"),
        ],
        "id",
    )?;
    let where_ = sql.join(" AND ");
    let q_sql = format!(
        "SELECT * FROM pipelines WHERE {where_} ORDER BY {col} {dir}, id {dir} LIMIT ? OFFSET ?"
    );
    let mut q = sqlx::query_as::<_, PipelineRow>(sqlx::AssertSqlSafe(&*q_sql));
    for b in &binds {
        q = q.bind(b);
    }
    let rows = q
        .bind(page.limit())
        .bind(page.offset())
        .fetch_all(&app.db)
        .await?;
    let c_sql = format!("SELECT COUNT(*) FROM pipelines WHERE {where_}");
    let mut cq = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(&*c_sql));
    for b in &binds {
        cq = cq.bind(b);
    }
    let total = cq.fetch_one(&app.db).await?;
    let items = rows
        .iter()
        .map(|pl| pipeline::pipeline_basic(&app, &c.project, pl))
        .collect();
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
    Path((id, pid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let c = ctx(&app, &auth, &id).await?;
    let pl = load_pipeline(&app, &c, pid).await?;
    Ok(Json(pipeline::pipeline_full(&app, &c.project, &pl).await?))
}

/// Latest pipeline for `ref` (default branch by default); used by `glab ci status`.
async fn latest(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let c = ctx(&app, &auth, &id).await?;
    let r = p
        .text("ref")
        .or_else(|| c.project.default_branch.clone())
        .ok_or_else(|| ApiError::not_found("Pipeline"))?;
    let tag = crate::ci::reports::names_tag(&app, c.id(), &r).await?;
    let pl: PipelineRow = sqlx::query_as(
        "SELECT * FROM pipelines WHERE project_id = ? AND tag = ? AND ref = ? AND parent_pipeline_id IS NULL ORDER BY id DESC LIMIT 1",
    )
    .bind(c.id())
    .bind(tag)
    .bind(&r)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found("Pipeline"))?;
    Ok(Json(pipeline::pipeline_full(&app, &c.project, &pl).await?))
}

async fn create(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let c = perm::project_ctx(&app, &auth, &id).await?;
    c.require(DEVELOPER)?;
    let user = c.user()?.clone();
    let r = p.req("ref")?;
    if p.has("inputs") {
        return Err(ApiError::bad_request(
            "pipeline inputs are not supported by gitrs",
        ));
    }
    let mut vars = vec![];
    if let Some(Value::Array(list)) = p.value("variables") {
        for v in list {
            let key = v["key"]
                .as_str()
                .ok_or_else(|| ApiError::param("variables[key] is missing"))?
                .to_string();
            if key.is_empty()
                || !key
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            {
                return Err(ApiError::bad_request(format!(
                    "variable key {key} is invalid"
                )));
            }
            let value = match &v["value"] {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            let t = v["variable_type"].as_str().unwrap_or("env_var").to_string();
            if t != "env_var" && t != "file" {
                return Err(ApiError::param(
                    "variables[variable_type] does not have a valid value",
                ));
            }
            vars.push((key, value, t));
        }
    }
    let (sha, tag) = {
        let rr = r.clone();
        app.repos
            .with(app.cfg.repo_path(c.id()), move |repo| {
                if let Some(b) = crate::git::repo::resolve_commit(repo, &format!("refs/heads/{rr}"))
                {
                    return Ok(Some((b, false)));
                }
                Ok(
                    crate::git::repo::resolve_commit(repo, &format!("refs/tags/{rr}"))
                        .map(|t| (t, true)),
                )
            })
            .await?
            .ok_or_else(|| ApiError::bad_request("Reference not found"))?
    };
    // Running a pipeline on a protected ref needs the right to push or merge there.
    if !pipeline::can_run(&app, c.id(), &r, tag, c.access).await? {
        return Err(ApiError::forbidden_msg(
            "You do not have permission to run a pipeline on this protected branch",
        ));
    }
    let source = if matches!(auth.via, crate::auth::Via::Session) {
        "web"
    } else {
        "api"
    };
    match pipeline::create_checked(
        &app,
        &c.project,
        &r,
        tag,
        &sha.to_string(),
        "",
        source,
        Some(&user),
        vars,
    )
    .await?
    {
        Ok(pid) => {
            let pl = load_pipeline(&app, &c, pid).await?;
            Ok(created(
                pipeline::pipeline_full(&app, &c.project, &pl).await?,
            ))
        }
        Err(CreateError::NoConfig) => Err(ApiError::new(
            axum::http::StatusCode::BAD_REQUEST,
            json!({"base": ["Missing CI config file"]}),
        )),
        Err(CreateError::Filtered) => Err(ApiError::new(
            axum::http::StatusCode::BAD_REQUEST,
            json!({"base": ["Pipeline will not run for the selected trigger. The rules configuration prevented any jobs from being added to the pipeline."]}),
        )),
        Err(CreateError::Invalid(_, e)) => Err(ApiError::new(
            axum::http::StatusCode::BAD_REQUEST,
            json!({"base": [e]}),
        )),
    }
}

async fn remove(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, pid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let c = perm::project_ctx(&app, &auth, &id).await?;
    c.require(crate::models::OWNER)?;
    let pl = load_pipeline(&app, &c, pid).await?;
    let jobs: Vec<JobRow> = sqlx::query_as("SELECT * FROM jobs WHERE pipeline_id = ?")
        .bind(pl.id)
        .fetch_all(&app.db)
        .await?;
    for j in &jobs {
        let _ = tokio::fs::remove_file(pipeline::log_path(&app, j)).await;
        let _ = tokio::fs::remove_file(pipeline::artifact_path(&app, j.project_id, j.id)).await;
        let _ = tokio::fs::remove_file(pipeline::junit_path(&app, j.project_id, j.id)).await;
    }
    // Trigger jobs that wait for this pipeline would wait forever.
    let waiting: Vec<JobRow> = sqlx::query_as(
        "SELECT * FROM jobs WHERE downstream_pipeline_id = ? AND pipeline_id IS ? AND status = 'running'",
    )
    .bind(pl.id)
    .bind(pl.parent_pipeline_id)
    .fetch_all(&app.db)
    .await?;
    let mut tx = app.db.begin().await?;
    for sql in [
        "UPDATE jobs SET downstream_pipeline_id = NULL WHERE downstream_pipeline_id = ?",
        "DELETE FROM pipelines WHERE id = ?",
    ] {
        sqlx::query(sql).bind(pl.id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    for j in &waiting {
        pipeline::finish_job(&app, j, "canceled", None, None).await?;
    }
    Ok(no_content())
}

/// Starting jobs again, or manual ones, needs the rights that creating their pipeline needs.
async fn require_run(app: &App, c: &ProjectCtx, pipeline_id: i64) -> ApiResult<()> {
    let pl = load_pipeline(app, c, pipeline_id).await?;
    if pipeline::can_run_jobs(app, &pl, c.access).await? {
        return Ok(());
    }
    Err(ApiError::forbidden_msg(
        "You do not have permission to run jobs on this protected branch",
    ))
}

async fn retry(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, pid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let c = perm::project_ctx(&app, &auth, &id).await?;
    c.require(DEVELOPER)?;
    let pl = load_pipeline(&app, &c, pid).await?;
    require_run(&app, &c, pl.id).await?;
    pipeline::retry_pipeline(&app, pl.id, c.user.as_ref()).await?;
    let pl = load_pipeline(&app, &c, pid).await?;
    Ok(created(
        pipeline::pipeline_full(&app, &c.project, &pl).await?,
    ))
}

async fn cancel(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, pid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let c = perm::project_ctx(&app, &auth, &id).await?;
    c.require(DEVELOPER)?;
    let pl = load_pipeline(&app, &c, pid).await?;
    require_run(&app, &c, pl.id).await?;
    pipeline::cancel_pipeline(&app, pl.id).await?;
    let pl = load_pipeline(&app, &c, pid).await?;
    Ok(created(
        pipeline::pipeline_full(&app, &c.project, &pl).await?,
    ))
}

fn scope_filter(p: &Params) -> ApiResult<String> {
    let scopes = p.list("scope").unwrap_or_default();
    for s in &scopes {
        if !STATUSES.contains(&s.as_str()) {
            return Err(ApiError::param("scope does not have a valid value"));
        }
    }
    Ok(if scopes.is_empty() {
        String::new()
    } else {
        format!(
            " AND status IN ({})",
            scopes
                .iter()
                .map(|s| format!("'{s}'"))
                .collect::<Vec<_>>()
                .join(",")
        )
    })
}

async fn job_list(app: &App, c: &ProjectCtx, p: &Params, where_: String) -> ApiResult<Response> {
    let page = p.page()?;
    let rows: Vec<JobRow> = sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
        "SELECT * FROM jobs WHERE {where_} ORDER BY id DESC LIMIT ? OFFSET ?"
    )))
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let (total,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
        "SELECT COUNT(*) FROM jobs WHERE {where_}"
    )))
    .fetch_one(&app.db)
    .await?;
    let mut items = vec![];
    for j in &rows {
        items.push(pipeline::job_json(app, c, j, None, true).await?);
    }
    Ok(paginated(
        &app.cfg.external_url,
        p,
        page,
        items,
        Some(total),
    ))
}

async fn pipeline_jobs(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, pid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    let c = ctx(&app, &auth, &id).await?;
    let pl = load_pipeline(&app, &c, pid).await?;
    let retried = if p.flag("include_retried")? {
        ""
    } else {
        " AND retried = 0"
    };
    job_list(
        &app,
        &c,
        &p,
        format!(
            "pipeline_id = {}{retried}{}{NOT_BRIDGE}",
            pl.id,
            scope_filter(&p)?
        ),
    )
    .await
}

/// Trigger jobs are listed apart from jobs, as in GitLab.
const NOT_BRIDGE: &str = " AND json_extract(definition, '$.trigger') IS NULL";

async fn pipeline_bridges(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, pid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    let c = ctx(&app, &auth, &id).await?;
    let pl = load_pipeline(&app, &c, pid).await?;
    job_list(
        &app,
        &c,
        &p,
        format!("pipeline_id = {} AND retried = 0 AND json_extract(definition, '$.trigger') IS NOT NULL{}", pl.id, scope_filter(&p)?),
    )
    .await
}

async fn jobs(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let c = ctx(&app, &auth, &id).await?;
    job_list(
        &app,
        &c,
        &p,
        format!("project_id = {}{}{NOT_BRIDGE}", c.id(), scope_filter(&p)?),
    )
    .await
}

async fn job(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, jid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let c = ctx(&app, &auth, &id).await?;
    let j = load_job(&app, &c, jid).await?;
    Ok(Json(pipeline::job_json(&app, &c, &j, None, true).await?))
}

async fn trace(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, jid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let c = ctx(&app, &auth, &id).await?;
    let j = load_job(&app, &c, jid).await?;
    let path = pipeline::log_path(&app, &j);
    let body = match tokio::fs::File::open(&path).await {
        Ok(f) => Body::from_stream(tokio_util::io::ReaderStream::new(f)),
        Err(_) => Body::empty(),
    };
    let mut r = Response::new(body);
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    r.headers_mut().insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    Ok(r)
}

async fn artifacts(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, jid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let c = perm::project_ctx(&app, &auth, &id).await?;
    c.require_code()?;
    let j = load_job(&app, &c, jid).await?;
    crate::ci::runner::serve_artifact(&app, &j).await
}

async fn retry_job(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, jid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let c = perm::project_ctx(&app, &auth, &id).await?;
    c.require(DEVELOPER)?;
    let j = load_job(&app, &c, jid).await?;
    if !matches!(j.status.as_str(), "success" | "failed" | "canceled") || j.retried {
        return Err(ApiError::forbidden_msg("Job is not retryable"));
    }
    require_run(&app, &c, j.pipeline_id).await?;
    let new_id = pipeline::retry_job(&app, j.id, c.user.as_ref(), false).await?;
    let nj = load_job(&app, &c, new_id).await?;
    Ok(created(
        pipeline::job_json(&app, &c, &nj, None, true).await?,
    ))
}

async fn cancel_job(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, jid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let c = perm::project_ctx(&app, &auth, &id).await?;
    c.require(DEVELOPER)?;
    let j = load_job(&app, &c, jid).await?;
    require_run(&app, &c, j.pipeline_id).await?;
    pipeline::cancel_job(&app, &j).await?;
    let j = load_job(&app, &c, jid).await?;
    Ok(created(pipeline::job_json(&app, &c, &j, None, true).await?))
}

async fn play_job(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, jid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let c = perm::project_ctx(&app, &auth, &id).await?;
    c.require(DEVELOPER)?;
    let user = c.user()?.clone();
    if p.value("job_variables_attributes")
        .is_some_and(|v| v.as_array().is_some_and(|a| !a.is_empty()))
    {
        return Err(ApiError::bad_request(
            "job_variables_attributes are not supported by gitrs",
        ));
    }
    let j = load_job(&app, &c, jid).await?;
    require_run(&app, &c, j.pipeline_id).await?;
    let j = if j.status == "manual" {
        pipeline::play_job(&app, &j, &user).await?
    } else if matches!(j.status.as_str(), "success" | "failed" | "canceled")
        && j.when_ == "manual"
        && !j.retried
    {
        let nid = pipeline::retry_job(&app, j.id, Some(&user), false).await?;
        load_job(&app, &c, nid).await?
    } else {
        return Err(ApiError::bad_request("Unplayable Job"));
    };
    Ok(Json(pipeline::job_json(&app, &c, &j, None, false).await?))
}
