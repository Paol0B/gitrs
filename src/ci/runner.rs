//! The API used by `gitlab-runner` 19.6 (contract from runner v19.6.1 `network/gitlab.go`),
//! plus the runner management endpoints of API v4.

use std::collections::HashMap;

use axum::body::Body;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use super::pipeline::{self, JobRow};
use crate::auth::Auth;
use crate::auth::routes::ClientIp;
use crate::crypto;
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::params::Params;
use crate::perm;
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v4/runners/verify", post(verify))
        .route("/api/v4/runners/managers", delete(unregister_manager))
        .route("/api/v4/runners/router/discovery", get(discovery))
        .route("/api/v4/jobs/request", post(request_job))
        .route("/api/v4/jobs/{id}", put(update_job))
        .route("/api/v4/jobs/{id}/trace", patch(patch_trace))
        .route(
            "/api/v4/jobs/{id}/artifacts",
            // Streamed to disk with its own limit; every other body is small JSON.
            post(upload_artifacts)
                .layer(axum::extract::DefaultBodyLimit::disable())
                .get(download_artifacts),
        )
        .route("/api/v4/runners/all", get(admin_list))
        .route(
            "/api/v4/runners/{id}",
            get(admin_get).put(admin_update).delete(admin_delete),
        )
        .route(
            "/api/v4/runners/{id}/reset_authentication_token",
            post(reset_token),
        )
        .route("/api/v4/user/runners", post(admin_create))
}

const ONLINE_SECS: i64 = 7200;

pub fn online(contacted: Option<&str>) -> bool {
    contacted
        .and_then(db::parse_time)
        .is_some_and(|t| (chrono::Utc::now() - t).num_seconds() < ONLINE_SECS)
}

pub fn status(paused: bool, contacted: Option<&str>) -> &'static str {
    if contacted.is_none() {
        "never_contacted"
    } else if online(contacted) {
        if paused { "paused" } else { "online" }
    } else {
        "offline"
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct Runner {
    id: i64,
    description: String,
    tag_list: String,
    run_untagged: bool,
    paused: bool,
    locked: bool,
    access_level: String,
    maximum_timeout: Option<i64>,
    maintenance_note: Option<String>,
    created_by_id: Option<i64>,
    created_at: String,
    contacted_at: Option<String>,
    runner_type: String,
}

impl Runner {
    fn tags(&self) -> Vec<String> {
        serde_json::from_str(&self.tag_list).unwrap_or_default()
    }
}

async fn runner_by_token(app: &App, token: &str) -> ApiResult<Option<Runner>> {
    Ok(sqlx::query_as("SELECT * FROM runners WHERE token_hash = ?")
        .bind(crypto::hash_token(token))
        .fetch_optional(&app.db)
        .await?)
}

fn runner_token(headers: &HeaderMap, body: &Value) -> Option<String> {
    headers
        .get("runner-token")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or_else(|| body["token"].as_str().map(str::to_string))
}

fn forbidden() -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(json!({"message": "403 Forbidden"})),
    )
        .into_response()
}

async fn touch_manager(
    app: &App,
    runner_id: i64,
    body: &Value,
    ip: std::net::IpAddr,
) -> ApiResult<Option<i64>> {
    let now = db::now();
    sqlx::query("UPDATE runners SET contacted_at = ? WHERE id = ?")
        .bind(&now)
        .bind(runner_id)
        .execute(&app.db)
        .await?;
    let Some(system_id) = body["system_id"].as_str().filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let info = &body["info"];
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO runner_managers (runner_id, system_id, version, revision, platform, architecture, executor, ip_address, contacted_at, created_at) \
         VALUES (?,?,?,?,?,?,?,?,?,?) ON CONFLICT(runner_id, system_id) DO UPDATE SET version = excluded.version, revision = excluded.revision, \
         platform = excluded.platform, architecture = excluded.architecture, executor = excluded.executor, ip_address = excluded.ip_address, \
         contacted_at = excluded.contacted_at RETURNING id",
    )
    .bind(runner_id)
    .bind(system_id)
    .bind(info["version"].as_str())
    .bind(info["revision"].as_str())
    .bind(info["platform"].as_str())
    .bind(info["architecture"].as_str())
    .bind(info["executor"].as_str())
    .bind(ip.to_string())
    .bind(&now)
    .bind(&now)
    .fetch_one(&app.db)
    .await?;
    Ok(Some(id))
}

async fn verify(
    State(app): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    let Some(token) = runner_token(&headers, &body) else {
        return Ok(forbidden());
    };
    let Some(r) = runner_by_token(&app, &token).await? else {
        return Ok(forbidden());
    };
    touch_manager(&app, r.id, &body, ip).await?;
    Ok(Json(json!({"id": r.id, "token": token, "token_expires_at": null})).into_response())
}

async fn unregister_manager(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    let Some(token) = runner_token(&headers, &body) else {
        return Ok(forbidden());
    };
    let Some(r) = runner_by_token(&app, &token).await? else {
        return Ok(forbidden());
    };
    sqlx::query("DELETE FROM runner_managers WHERE runner_id = ? AND system_id = ?")
        .bind(r.id)
        .bind(body["system_id"].as_str().unwrap_or(""))
        .execute(&app.db)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn discovery() -> Response {
    (
        StatusCode::NOT_IMPLEMENTED,
        Json(json!({"message": "501 Not Implemented"})),
    )
        .into_response()
}

fn last_update_header(r: &mut Response) {
    let v = format!("{:x}", chrono::Utc::now().timestamp_millis());
    if let Ok(h) = HeaderValue::from_str(&v) {
        r.headers_mut().insert("x-gitlab-last-update", h);
    }
}

async fn request_job(
    State(app): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    let Some(token) = runner_token(&headers, &body) else {
        return Ok(forbidden());
    };
    let Some(r) = runner_by_token(&app, &token).await? else {
        return Ok(forbidden());
    };
    let manager = touch_manager(&app, r.id, &body, ip).await?;
    let mut none = StatusCode::NO_CONTENT.into_response();
    last_update_header(&mut none);
    if r.paused {
        return Ok(none);
    }
    let runner_tags = r.tags();
    // Project runners take jobs of their projects only, group runners those of the projects below
    // their group, instance runners those of projects that allow shared runners (E5.5, E6.1).
    let candidates: Vec<(i64, String, bool, i64, Option<i64>)> = sqlx::query_as(
        "SELECT j.id, j.tags, p.protected, j.project_id, j.user_id FROM jobs j JOIN pipelines p ON p.id = j.pipeline_id JOIN projects pr ON pr.id = j.project_id \
         WHERE j.status = 'pending' AND json_extract(j.definition, '$.trigger') IS NULL AND CASE WHEN ?1 = 'project_type' \
         THEN j.project_id IN (SELECT project_id FROM runner_projects WHERE runner_id = ?2) \
         WHEN ?1 = 'group_type' THEN EXISTS (SELECT 1 FROM runner_namespaces rn JOIN namespaces x ON x.id = pr.namespace_id \
           WHERE rn.runner_id = ?2 AND instr(x.traversal, '/' || rn.namespace_id || '/') > 0) \
         ELSE pr.shared_runners_enabled = 1 END \
         ORDER BY j.id LIMIT 200",
    )
    .bind(&r.runner_type)
    .bind(r.id)
    .fetch_all(&app.db)
    .await?;
    let mut vouched: HashMap<i64, bool> = HashMap::new();
    for (job_id, tags, protected, project_id, user_id) in candidates {
        let tags: Vec<String> = serde_json::from_str(&tags).unwrap_or_default();
        let fits = if tags.is_empty() {
            r.run_untagged
        } else {
            tags.iter().all(|t| runner_tags.contains(t))
        };
        if !fits || (r.access_level == "ref_protected" && !protected) {
            continue;
        }
        let trusted = match vouched.get(&project_id) {
            Some(v) => *v,
            None => {
                let v = vouched_for(&app, &r, project_id).await?;
                vouched.insert(project_id, v);
                v
            }
        };
        if !trusted {
            continue;
        }
        if !pipeline::may_run(&app, project_id, user_id).await? {
            if let Some(j) = pipeline::job(&app, job_id).await? {
                pipeline::cancel_job(&app, &j).await?;
            }
            continue;
        }
        let job_token = crypto::new_token("glcbt-");
        let now = db::now();
        let claimed = sqlx::query(
            "UPDATE jobs SET status = 'running', runner_id = ?, runner_manager_id = ?, token_hash = ?, started_at = ?, updated_at = ? WHERE id = ? AND status = 'pending'",
        )
        .bind(r.id)
        .bind(manager)
        .bind(crypto::hash_token(&job_token))
        .bind(&now)
        .bind(&now)
        .bind(job_id)
        .execute(&app.db)
        .await?;
        if claimed.rows_affected() != 1 {
            continue;
        }
        let j = pipeline::job(&app, job_id)
            .await?
            .ok_or_else(|| ApiError::internal("job vanished"))?;
        // Truncate any log left by a previous attempt with the same id (should not happen).
        let log = pipeline::log_path(&app, &j);
        if let Some(d) = log.parent() {
            tokio::fs::create_dir_all(d).await?;
        }
        tokio::fs::write(&log, b"").await?;
        crate::ci::deploy::job_status(&app, &j, "running").await?;
        pipeline::update_status(&app, j.pipeline_id).await?;
        pipeline::job_hook(&app, j.id).await?;
        let payload = job_payload(&app, &j, &job_token, &r).await?;
        let mut resp = (StatusCode::CREATED, Json(payload)).into_response();
        last_update_header(&mut resp);
        return Ok(resp);
    }
    Ok(none)
}

/// Is the user active, and a Maintainer of the project?
pub(crate) async fn maintains(app: &App, user_id: Option<i64>, project_id: i64) -> ApiResult<bool> {
    let Some(id) = user_id else {
        return Ok(false);
    };
    let Some(u) = crate::auth::user_by_id(app, id)
        .await?
        .filter(|u| u.active())
    else {
        return Ok(false);
    };
    let Some(p) = crate::events::load_project(app, project_id).await? else {
        return Ok(false);
    };
    let level = perm::member_level(app, &p, u.id).await?;
    Ok(u.is_admin || level.unwrap_or(0) >= crate::models::MAINTAINER)
}

/// Does someone with the needed role still answer for a project or group runner where it would take
/// this project's jobs? Whoever registered it (or enabled it for the project) holds its token, so
/// the runner stops with their role: Maintainer of the project, Owner of the group. Another member
/// takes it over with `reset_authentication_token`.
async fn vouched_for(app: &App, r: &Runner, project_id: i64) -> ApiResult<bool> {
    if r.runner_type == "instance_type" {
        return Ok(true);
    }
    let Some(p) = crate::events::load_project(app, project_id).await? else {
        return Ok(false);
    };
    // Who registered a project runner holds its token. It serves a project with their role there, or
    // in the project through which someone else enabled it: a role anywhere else does not count.
    if r.runner_type == "project_type" && !maintains(app, r.created_by_id, project_id).await? {
        let via: Option<i64> = sqlx::query_scalar(
            "SELECT via_project_id FROM runner_projects WHERE runner_id = ? AND project_id = ?",
        )
        .bind(r.id)
        .bind(project_id)
        .fetch_optional(&app.db)
        .await?
        .flatten();
        match via {
            Some(v) if maintains(app, r.created_by_id, v).await? => {}
            _ => return Ok(false),
        }
    }
    // (user, group) of each link that covers the project.
    let links: Vec<(Option<i64>, Option<i64>)> = if r.runner_type == "project_type" {
        sqlx::query_as("SELECT created_by_id, NULL FROM runner_projects WHERE runner_id = ? AND project_id = ?")
            .bind(r.id)
            .bind(project_id)
            .fetch_all(&app.db)
            .await?
    } else {
        sqlx::query_as("SELECT created_by_id, namespace_id FROM runner_namespaces WHERE runner_id = ? AND instr(?, '/' || namespace_id || '/') > 0")
            .bind(r.id)
            .bind(&p.namespace_traversal)
            .fetch_all(&app.db)
            .await?
    };
    for (user, group) in links {
        let Some(u) = (match user {
            Some(id) => crate::auth::user_by_id(app, id).await?,
            None => None,
        }) else {
            continue;
        };
        if !u.active() {
            continue;
        }
        let (level, needed) = match group {
            None => (
                perm::member_level(app, &p, u.id).await?,
                crate::models::MAINTAINER,
            ),
            Some(g) => {
                // The group and those above it.
                let ids = p.group_ids();
                let n = ids.iter().position(|x| *x == g).map_or(0, |i| i + 1);
                (
                    perm::group_level(app, &ids[..n], u.id).await?,
                    crate::models::OWNER,
                )
            }
        };
        if u.is_admin || level.unwrap_or(0) >= needed {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `vouched_for`, by id.
pub async fn still_serves(app: &App, runner_id: i64, project_id: i64) -> ApiResult<bool> {
    let r = load_runner(app, runner_id).await?;
    vouched_for(app, &r, project_id).await
}

/// Housekeeping: ends the jobs whose runner nobody answers for any more.
pub async fn end_revoked(app: &App) -> ApiResult<()> {
    let held: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT DISTINCT runner_id, project_id FROM jobs WHERE runner_id IS NOT NULL AND status IN ('running','canceling')",
    )
    .fetch_all(&app.db)
    .await?;
    for (runner, project) in held {
        if !still_serves(app, runner, project).await? {
            end_jobs(app, runner, Some(project)).await?;
        }
    }
    Ok(())
}

/// Ends the jobs a runner holds, and their tokens.
async fn end_jobs(app: &App, runner_id: i64, project_id: Option<i64>) -> ApiResult<()> {
    let jobs: Vec<JobRow> = sqlx::query_as(
        "SELECT * FROM jobs WHERE runner_id = ?1 AND (?2 IS NULL OR project_id = ?2) AND status IN ('running','canceling')",
    )
    .bind(runner_id)
    .bind(project_id)
    .fetch_all(&app.db)
    .await?;
    for j in jobs {
        let status = if j.status == "canceling" {
            "canceled"
        } else {
            "failed"
        };
        pipeline::finish_job(app, &j, status, Some("runner_system_failure"), None).await?;
    }
    Ok(())
}

/// The job's caches, with keys of their own for protected refs (GitLab's suffixes): a job of any
/// branch must not write what a job with protected variables restores.
fn caches(def: &Value, protected: bool) -> Value {
    let mut out = def["cache"].clone();
    let suffix = if protected {
        "-protected"
    } else {
        "-non_protected"
    };
    let add = |k: &mut Value| {
        if let Some(s) = k.as_str() {
            *k = json!(format!("{s}{suffix}"));
        }
    };
    for c in out.as_array_mut().into_iter().flatten() {
        if let Some(k) = c.get_mut("key") {
            add(k);
        }
        if let Some(Value::Array(keys)) = c.get_mut("fallback_keys") {
            keys.iter_mut().for_each(add);
        }
    }
    out
}

fn var(key: &str, value: impl Into<String>, public: bool, masked: bool) -> Value {
    json!({"key": key, "value": value.into(), "public": public, "masked": masked, "file": false, "raw": false})
}

fn image_payload(i: &Value) -> Value {
    if i.is_null() {
        return Value::Null;
    }
    let vars: Vec<Value> = i["variables"]
        .as_array()
        .map(|a| a.iter().map(|v| json!({"key": v["key"], "value": v["value"], "public": true, "masked": false, "file": false, "raw": v["raw"]})).collect())
        .unwrap_or_default();
    let mut o = json!({"name": i["name"], "ports": [], "variables": vars, "executor_opts": {}});
    if let Some(a) = i["alias"].as_str() {
        o["alias"] = json!(a);
    }
    if i["entrypoint"].is_array() {
        o["entrypoint"] = i["entrypoint"].clone();
    }
    if i["command"].is_array() {
        o["command"] = i["command"].clone();
    }
    o
}

async fn job_payload(app: &App, j: &JobRow, token: &str, r: &Runner) -> ApiResult<Value> {
    let pl = pipeline::pipeline(app, j.pipeline_id)
        .await?
        .ok_or_else(|| ApiError::internal("pipeline vanished"))?;
    let p = crate::events::load_project(app, j.project_id)
        .await?
        .ok_or_else(|| ApiError::internal("project vanished"))?;
    let def = j.def();
    let host = url::Url::parse(&app.cfg.external_url).map_err(ApiError::internal)?;
    let repo_url = format!(
        "{}://gitlab-ci-token:{token}@{}{}/{}.git",
        host.scheme(),
        host.host_str().unwrap_or(""),
        host.port().map(|p| format!(":{p}")).unwrap_or_default(),
        p.full_path()
    );
    let timeout = match r.maximum_timeout {
        Some(m) if m > 0 => j.timeout.min(m),
        _ => j.timeout,
    };
    // Variables, lowest precedence first (the runner lets later entries win).
    let mut vars: Vec<Value> =
        pipeline::predefined(app, &p, &pl.r#ref, pl.tag, &pl.sha, &pl.source, Some(pl.id))
            .into_iter()
            .map(|(k, v)| var(&k, v, true, false))
            .collect();
    vars.push(var("CI_JOB_ID", j.id.to_string(), true, false));
    vars.push(var("CI_JOB_NAME", j.name.clone(), true, false));
    vars.push(var("CI_JOB_STAGE", j.stage.clone(), true, false));
    vars.push(var("CI_JOB_TOKEN", token, false, true));
    if let Some(image) = crate::registry::image_prefix(app, &p) {
        vars.push(var("CI_REGISTRY", crate::registry::host(app), true, false));
        vars.push(var("CI_REGISTRY_IMAGE", image, true, false));
        vars.push(var("CI_REGISTRY_USER", "gitlab-ci-token", true, false));
        vars.push(var("CI_REGISTRY_PASSWORD", token, false, true));
    }
    vars.push(var("CI_REPOSITORY_URL", repo_url.clone(), false, false));
    let web = entities::project_url(app, &p);
    vars.push(var("CI_PIPELINE_IID", pl.iid.to_string(), true, false));
    vars.push(var(
        "CI_PIPELINE_URL",
        format!("{web}/-/pipelines/{}", pl.id),
        true,
        false,
    ));
    vars.push(var(
        "CI_JOB_URL",
        format!("{web}/-/jobs/{}", j.id),
        true,
        false,
    ));
    for (k, v) in pipeline::commit_vars(app, p.id, &pl.sha, &pl.before_sha).await {
        vars.push(var(&k, v, true, false));
    }
    if let Some(env) = def["environment"].as_object() {
        let name = env.get("name").and_then(Value::as_str).unwrap_or_default();
        vars.push(var("CI_ENVIRONMENT_NAME", name.to_string(), true, false));
        vars.push(var(
            "CI_ENVIRONMENT_SLUG",
            pipeline::slug(name, 24),
            true,
            false,
        ));
        if let Some(u) = env.get("url").and_then(Value::as_str) {
            vars.push(var("CI_ENVIRONMENT_URL", u.to_string(), true, false));
        }
        if let Some(t) = env.get("deployment_tier").and_then(Value::as_str) {
            vars.push(var("CI_ENVIRONMENT_TIER", t.to_string(), true, false));
        }
    }
    for scope in ["global_variables", "variables"] {
        for v in def[scope].as_array().into_iter().flatten() {
            vars.push(json!({"key": v["key"], "value": v["value"], "public": true, "masked": false, "file": false, "raw": v["raw"]}));
        }
    }
    for (k, v, file, masked, raw) in pipeline::project_variables(app, p.id, pl.protected).await? {
        vars.push(json!({"key": k, "value": v, "public": false, "masked": masked, "file": file, "raw": raw}));
    }
    for (k, v, t) in pipeline::variables(app, pl.id).await? {
        vars.push(json!({"key": k, "value": v, "public": false, "masked": false, "file": t == "file", "raw": false}));
    }
    let lines = |k: &str| def[k].as_array().cloned().unwrap_or_default();
    let mut script = lines("before_script");
    script.extend(lines("script"));
    let mut steps = vec![
        json!({"name": "script", "script": script, "timeout": timeout, "when": "on_success", "allow_failure": false}),
    ];
    let after = lines("after_script");
    if !after.is_empty() {
        steps.push(json!({"name": "after_script", "script": after, "timeout": timeout, "when": "always", "allow_failure": true}));
    }
    let mut artifacts: Vec<Value> = vec![];
    if let Some(a) = def["artifacts"].as_object() {
        if a.get("paths")
            .and_then(Value::as_array)
            .is_some_and(|p| !p.is_empty())
        {
            artifacts.push(json!({
                "name": a.get("name").and_then(Value::as_str).unwrap_or("artifacts"), "untracked": false,
                "paths": a.get("paths").cloned().unwrap_or(json!([])), "exclude": a.get("exclude").cloned().unwrap_or(json!([])),
                "when": a.get("when").and_then(Value::as_str).unwrap_or("on_success"), "artifact_type": "archive",
                "artifact_format": "zip", "expire_in": a.get("expire_in").cloned().unwrap_or(Value::Null),
            }));
        }
        // JUnit reports are uploaded even when the job fails, as their own gzip artifact (E5.2).
        if a.get("junit")
            .and_then(Value::as_array)
            .is_some_and(|p| !p.is_empty())
        {
            artifacts.push(json!({
                "name": "junit", "untracked": false, "paths": a["junit"], "exclude": [], "when": "always",
                "artifact_type": "junit", "artifact_format": "gzip", "expire_in": a.get("expire_in").cloned().unwrap_or(Value::Null),
            }));
        }
    }
    let refspecs = if pl.tag {
        vec![format!("+refs/tags/{0}:refs/tags/{0}", pl.r#ref)]
    } else if pl.r#ref.starts_with("refs/") {
        // MR pipelines run on refs/merge-requests/<iid>/head.
        vec![format!("+{0}:{0}", pl.r#ref)]
    } else {
        vec![format!("+refs/heads/{0}:refs/remotes/origin/{0}", pl.r#ref)]
    };
    Ok(json!({
        "id": j.id, "token": token, "allow_git_fetch": true,
        "job_info": {"id": j.id, "name": j.name, "stage": j.stage, "tag_list": j.tag_list(), "pipeline_id": pl.id, "project_id": p.id,
            "project_name": p.name, "project_full_path": p.full_path(), "user_id": j.user_id.unwrap_or(0),
            "namespace_id": p.namespace_id, "root_namespace_id": crate::models::traversal_ids(&p.namespace_traversal).first(), "organization_id": 1},
        "git_info": {"repo_url": repo_url, "ref": pl.r#ref, "sha": pl.sha, "before_sha": pl.before_sha,
            "ref_type": if pl.tag { "tag" } else { "branch" }, "refspecs": refspecs, "depth": 20,
            "repo_object_format": "sha1", "protected": pl.protected},
        "runner_info": {"timeout": timeout},
        "variables": vars, "steps": steps,
        "image": image_payload(&def["image"]),
        "services": def["services"].as_array().map(|s| s.iter().map(image_payload).collect::<Vec<_>>()).unwrap_or_default(),
        "artifacts": artifacts, "cache": caches(&def, pl.protected),
        "credentials": [], "dependencies": dependencies(app, j, token).await?,
        "features": {"trace_sections": true, "token_mask_prefixes": ["glpat-", "glcbt-", "glrt-", "gmcp-"],
            "failure_reasons": ["unknown_failure", "script_failure", "api_failure", "stuck_or_timeout_failure", "runner_system_failure",
                "missing_dependency_failure", "runner_unsupported", "job_execution_timeout", "data_integrity_failure",
                "runner_configuration_error", "image_pull_failure", "runner_external_dependency_failure", "runner_interrupted"]},
    }))
}

/// Artifacts this job receives: `needs` with artifacts, else `dependencies`, else all earlier stages.
async fn dependencies(app: &App, j: &JobRow, token: &str) -> ApiResult<Vec<Value>> {
    let def = j.def();
    let jobs = pipeline::latest_jobs(app, j.pipeline_id).await?;
    let selected: Vec<&JobRow> = if let Some(needs) = def["needs"].as_array() {
        needs
            .iter()
            .filter(|n| n["artifacts"].as_bool().unwrap_or(true))
            .filter_map(|n| {
                jobs.iter()
                    .find(|o| Some(o.name.as_str()) == n["job"].as_str())
            })
            .collect()
    } else if let Some(deps) = def["dependencies"].as_array() {
        deps.iter()
            .filter_map(|d| jobs.iter().find(|o| Some(o.name.as_str()) == d.as_str()))
            .collect()
    } else {
        jobs.iter().filter(|o| o.stage_idx < j.stage_idx).collect()
    };
    let mut out = vec![];
    for d in selected {
        let art: Option<(String, i64)> = sqlx::query_as(
            "SELECT filename, size FROM job_artifacts WHERE job_id = ? AND file_type = 'archive'",
        )
        .bind(d.id)
        .fetch_optional(&app.db)
        .await?;
        if let Some((filename, size)) = art {
            out.push(json!({"id": d.id, "token": token, "name": d.name, "artifacts_file": {"filename": filename, "size": size}}));
        }
    }
    Ok(out)
}

/// The job behind a JOB-TOKEN; it must be the one addressed and still running.
async fn job_for_token(
    app: &App,
    headers: &HeaderMap,
    body_token: Option<&str>,
    id: i64,
) -> ApiResult<Option<JobRow>> {
    let Some(token) = headers
        .get("job-token")
        .and_then(|v| v.to_str().ok())
        .or(body_token)
    else {
        return Ok(None);
    };
    let j: Option<JobRow> = sqlx::query_as("SELECT * FROM jobs WHERE token_hash = ?")
        .bind(crypto::hash_token(token))
        .fetch_optional(&app.db)
        .await?;
    Ok(j.filter(|j| j.id == id))
}

fn with_job_status(mut r: Response, status: &str) -> Response {
    let h = r.headers_mut();
    if let Ok(v) = HeaderValue::from_str(status) {
        h.insert("job-status", v);
    }
    h.insert(
        "x-gitlab-trace-update-interval",
        HeaderValue::from_static("5"),
    );
    r
}

async fn update_job(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    let exists = pipeline::job(&app, id).await?;
    let Some(j) = job_for_token(&app, &headers, body["token"].as_str(), id).await? else {
        return Ok(if exists.is_none() {
            StatusCode::NOT_FOUND.into_response()
        } else {
            forbidden()
        });
    };
    let now = db::now();
    sqlx::query("UPDATE jobs SET updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(j.id)
        .execute(&app.db)
        .await?;
    let state = body["state"].as_str().unwrap_or("");
    if !matches!(state, "success" | "failed") {
        return Ok(with_job_status(StatusCode::OK.into_response(), &j.status));
    }
    // Trace integrity: the final update carries the byte size and CRC32 of the whole log.
    if !j.trace_full {
        let size_ok = body["output"]["bytesize"]
            .as_i64()
            .is_none_or(|b| b == j.trace_size);
        let crc_ok = match body["output"]["checksum"].as_str() {
            Some(c) => {
                let data = tokio::fs::read(pipeline::log_path(&app, &j))
                    .await
                    .unwrap_or_default();
                c == format!("crc32:{:08x}", crc32fast::hash(&data))
            }
            None => true,
        };
        if !(size_ok && crc_ok) {
            // The runner resends the whole log from offset 0.
            let _lock = app.trace_lock.lock().await;
            tokio::fs::write(pipeline::log_path(&app, &j), b"").await?;
            sqlx::query("UPDATE jobs SET trace_size = 0 WHERE id = ?")
                .bind(j.id)
                .execute(&app.db)
                .await?;
            return Ok(with_job_status(
                StatusCode::PRECONDITION_FAILED.into_response(),
                &j.status,
            ));
        }
    }
    let reason = body["failure_reason"].as_str().filter(|s| !s.is_empty());
    let exit_code = body["exit_code"].as_i64();
    let final_status = if state == "success" {
        "success"
    } else if j.status == "canceling" || reason == Some("job_canceled") {
        "canceled"
    } else {
        "failed"
    };
    let reason = if final_status == "failed" {
        Some(reason.unwrap_or("unknown_failure"))
    } else {
        None
    };
    pipeline::finish_job(&app, &j, final_status, reason, exit_code).await?;
    Ok(with_job_status(
        StatusCode::OK.into_response(),
        final_status,
    ))
}

async fn patch_trace(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    let Some(j) = job_for_token(&app, &headers, None, id).await? else {
        return Ok(if pipeline::job(&app, id).await?.is_none() {
            StatusCode::NOT_FOUND.into_response()
        } else {
            forbidden()
        });
    };
    // Runners send about 1 MiB at a time; past the log limit nothing is kept anyway.
    let max = app.cfg.max_job_log_size.max(1 << 20) as usize + (1 << 20);
    let body = axum::body::to_bytes(body, max)
        .await
        .map_err(|_| ApiError::too_large("413 Request Entity Too Large"))?;
    let _lock = app.trace_lock.lock().await;
    let j = pipeline::job(&app, j.id)
        .await?
        .ok_or_else(|| ApiError::not_found("Job"))?;
    let current = j.trace_size;
    let range = |size: i64| format!("0-{size}");
    let start = headers
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .and_then(|r| r.split('-').next())
        .and_then(|s| s.trim().parse::<i64>().ok());
    if let Some(s) = start
        && s != current
    {
        let mut r = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
        r.headers_mut().insert(
            header::RANGE,
            HeaderValue::from_str(&range(current)).unwrap(),
        );
        return Ok(with_job_status(r, &j.status));
    }
    let new_size = current + body.len() as i64;
    let limit = app.cfg.max_job_log_size as i64;
    let mut full = j.trace_full;
    if !full {
        let path = pipeline::log_path(&app, &j);
        if let Some(d) = path.parent() {
            tokio::fs::create_dir_all(d).await?;
        }
        let mut f = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .await?;
        if new_size <= limit {
            f.write_all(&body).await?;
        } else {
            let keep = (limit - current).max(0) as usize;
            f.write_all(&body[..keep.min(body.len())]).await?;
            f.write_all(format!("\n\x1b[31;1mJob's log exceeded limit of {limit} bytes.\nJob execution will continue but no more output will be collected.\x1b[0;m\n").as_bytes()).await?;
            full = true;
        }
        f.flush().await?;
    }
    sqlx::query("UPDATE jobs SET trace_size = ?, trace_full = ?, updated_at = ? WHERE id = ?")
        .bind(new_size)
        .bind(full)
        .bind(db::now())
        .bind(j.id)
        .execute(&app.db)
        .await?;
    let mut r = StatusCode::ACCEPTED.into_response();
    r.headers_mut().insert(
        header::RANGE,
        HeaderValue::from_str(&range(new_size)).unwrap(),
    );
    Ok(with_job_status(r, &j.status))
}

#[derive(Deserialize)]
struct UploadQ {
    artifact_format: Option<String>,
    artifact_type: Option<String>,
    expire_in: Option<String>,
}

async fn upload_artifacts(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<UploadQ>,
    headers: HeaderMap,
    mut mp: Multipart,
) -> ApiResult<Response> {
    let Some(j) = job_for_token(&app, &headers, None, id).await? else {
        return Ok(forbidden());
    };
    let junit = match (q.artifact_type.as_deref(), q.artifact_format.as_deref()) {
        (None | Some("archive"), None | Some("zip")) => false,
        (Some("junit"), None | Some("gzip")) => true,
        _ => {
            return Err(ApiError::bad_request(
                "only artifact_type=archive (zip) and artifact_type=junit (gzip) are supported",
            ));
        }
    };
    let limit = if junit {
        app.cfg.max_junit_size
    } else {
        app.cfg.max_artifact_size
    };
    // Larger bodies are refused unread; smaller oversized ones are drained (params::drain_field).
    if let Some(len) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        && len > limit + crate::params::drain_cap(limit)
    {
        return Err(ApiError::too_large("413 Request Entity Too Large"));
    }
    let path = if junit {
        pipeline::junit_path(&app, j.project_id, j.id)
    } else {
        pipeline::artifact_path(&app, j.project_id, j.id)
    };
    if let Some(d) = path.parent() {
        tokio::fs::create_dir_all(d).await?;
    }
    let tmp = path.with_extension("part");
    let mut written: u64 = 0;
    let mut filename = "artifacts.zip".to_string();
    let mut got_file = false;
    while let Some(mut field) = mp
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?
    {
        if field.name() != Some("file") {
            continue;
        }
        if let Some(f) = field.file_name() {
            filename = f.rsplit('/').next().unwrap_or(f).to_string();
        }
        let mut out = tokio::fs::File::create(&tmp).await?;
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|e| ApiError::bad_request(e.to_string()))?
        {
            written += chunk.len() as u64;
            if written > limit {
                drop(out);
                let _ = tokio::fs::remove_file(&tmp).await;
                crate::params::drain_field(field, crate::params::drain_cap(limit)).await;
                return Err(ApiError::too_large("413 Request Entity Too Large"));
            }
            out.write_all(&chunk).await?;
        }
        out.flush().await?;
        got_file = true;
    }
    if !got_file {
        return Err(ApiError::param("file is missing"));
    }
    tokio::fs::rename(&tmp, &path).await?;
    let def = j.def();
    let expire_in = q
        .expire_in
        .or_else(|| def["artifacts"]["expire_in"].as_str().map(str::to_string));
    let expire_at = match expire_in.as_deref() {
        Some("never") => None,
        Some(e) => Some(
            super::config::parse_duration(e)
                .map(|s| db::in_secs(s as i64))
                .unwrap_or_else(|| db::in_secs(app.cfg.default_artifact_expiry as i64)),
        ),
        None => Some(db::in_secs(app.cfg.default_artifact_expiry as i64)),
    };
    sqlx::query(
        "INSERT INTO job_artifacts (job_id, project_id, file_type, file_format, filename, size, expire_at, created_at) VALUES (?,?,?,?,?,?,?,?) \
         ON CONFLICT(job_id, file_type) DO UPDATE SET filename = excluded.filename, size = excluded.size, expire_at = excluded.expire_at",
    )
    .bind(j.id)
    .bind(j.project_id)
    .bind(if junit { "junit" } else { "archive" })
    .bind(if junit { "gzip" } else { "zip" })
    .bind(&filename)
    .bind(written as i64)
    .bind(expire_at)
    .bind(db::now())
    .execute(&app.db)
    .await?;
    if junit {
        super::reports::summarize(&app, &j).await?;
    }
    Ok((StatusCode::CREATED, Json(json!({}))).into_response())
}

async fn download_artifacts(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let Some(token) = headers.get("job-token").and_then(|v| v.to_str().ok()) else {
        return Ok((
            StatusCode::UNAUTHORIZED,
            Json(json!({"message": "401 Unauthorized"})),
        )
            .into_response());
    };
    let Some((_, project_id, _)) = crate::auth::job_token(&app, token).await? else {
        return Ok((
            StatusCode::UNAUTHORIZED,
            Json(json!({"message": "401 Unauthorized"})),
        )
            .into_response());
    };
    let Some(dep) = pipeline::job(&app, id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    if dep.project_id != project_id {
        return Ok(forbidden());
    }
    serve_artifact(&app, &dep).await
}

pub async fn serve_artifact(app: &App, j: &JobRow) -> ApiResult<Response> {
    let art: Option<(String, i64)> = sqlx::query_as(
        "SELECT filename, size FROM job_artifacts WHERE job_id = ? AND file_type = 'archive'",
    )
    .bind(j.id)
    .fetch_optional(&app.db)
    .await?;
    let Some((filename, size)) = art else {
        return Err(ApiError::not_found("Artifact"));
    };
    let file = tokio::fs::File::open(pipeline::artifact_path(app, j.project_id, j.id))
        .await
        .map_err(|_| ApiError::not_found("Artifact"))?;
    let mut r = Response::new(Body::from_stream(tokio_util::io::ReaderStream::new(file)));
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(size as u64));
    let safe: String = filename
        .chars()
        .filter(|c| c.is_ascii_graphic() && *c != '"' && *c != '\\')
        .collect();
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{safe}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(r)
}

// ---- Runner management (API v4) ----

async fn runner_json(app: &App, r: &Runner, details: bool) -> ApiResult<Value> {
    let ip: Option<String> =
        sqlx::query_scalar("SELECT ip_address FROM runner_managers WHERE runner_id = ? ORDER BY contacted_at DESC LIMIT 1")
            .bind(r.id)
            .fetch_optional(&app.db)
            .await?
            .flatten();
    let created_by = match r.created_by_id {
        Some(id) => crate::auth::user_by_id(app, id).await?,
        None => None,
    };
    let busy: Option<(i64,)> = sqlx::query_as(
        "SELECT id FROM jobs WHERE runner_id = ? AND status IN ('running','canceling') LIMIT 1",
    )
    .bind(r.id)
    .fetch_optional(&app.db)
    .await?;
    let mut v = json!({
        "id": r.id, "description": r.description, "ip_address": ip, "active": !r.paused, "paused": r.paused,
        "is_shared": r.runner_type == "instance_type", "runner_type": r.runner_type, "name": "gitlab-runner", "online": online(r.contacted_at.as_deref()),
        "created_by": entities::user_opt(app, created_by.as_ref()), "created_at": r.created_at,
        "status": status(r.paused, r.contacted_at.as_deref()), "job_execution_status": if busy.is_some() { "active" } else { "idle" },
    });
    if details {
        type Manager = (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        );
        let m: Option<Manager> = sqlx::query_as(
            "SELECT version, revision, platform, architecture FROM runner_managers WHERE runner_id = ? ORDER BY contacted_at DESC LIMIT 1",
        )
        .bind(r.id)
        .fetch_optional(&app.db)
        .await?;
        let m = m.unwrap_or((None, None, None, None));
        let o = v.as_object_mut().unwrap();
        o.insert("tag_list".into(), json!(r.tags()));
        o.insert("run_untagged".into(), json!(r.run_untagged));
        o.insert("locked".into(), json!(r.locked));
        o.insert("maximum_timeout".into(), json!(r.maximum_timeout));
        o.insert("access_level".into(), json!(r.access_level));
        o.insert("token_expires_at".into(), Value::Null);
        o.insert("version".into(), json!(m.0));
        o.insert("revision".into(), json!(m.1));
        o.insert("platform".into(), json!(m.2));
        o.insert("architecture".into(), json!(m.3));
        o.insert("contacted_at".into(), json!(r.contacted_at));
        o.insert("maintenance_note".into(), json!(r.maintenance_note));
        o.insert("projects".into(), json!([]));
        o.insert("groups".into(), json!([]));
    }
    Ok(v)
}

async fn admin_list(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    auth.admin()?;
    let page = p.page()?;
    let runners: Vec<Runner> = sqlx::query_as("SELECT * FROM runners ORDER BY id LIMIT ? OFFSET ?")
        .bind(page.limit())
        .bind(page.offset())
        .fetch_all(&app.db)
        .await?;
    let (total,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM runners")
        .fetch_one(&app.db)
        .await?;
    let mut items = vec![];
    for r in &runners {
        let mut v = runner_json(&app, r, false).await?;
        v["uuid"] = Value::Null;
        items.push(v);
    }
    // `paused`, `status`, `tag_list` filters are applied after paging; instances have few runners.
    if let Some(s) = p.str("status") {
        items.retain(|v| v["status"] == s.as_str());
    }
    if let Some(t) = p.list("tag_list") {
        items.retain(|v| {
            let id = v["id"].as_i64();
            runners
                .iter()
                .find(|r| Some(r.id) == id)
                .is_some_and(|r| t.iter().all(|x| r.tags().contains(x)))
        });
    }
    Ok(crate::params::paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

async fn load_runner(app: &App, id: i64) -> ApiResult<Runner> {
    sqlx::query_as("SELECT * FROM runners WHERE id = ?")
        .bind(id)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Runner"))
}

async fn admin_get(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let r = managed_runner(&app, &auth, id).await?;
    Ok(Json(runner_json(&app, &r, true).await?))
}

/// Who manages a runner: administrators; the Owners of its group; the Maintainers of every project
/// it serves (a Maintainer of only some can stop it serving theirs).
async fn managed_runner(app: &App, auth: &Auth, id: i64) -> ApiResult<Runner> {
    let user = auth.user()?;
    if user.is_admin {
        auth.admin()?;
        return load_runner(app, id).await;
    }
    let r = load_runner(app, id)
        .await
        .map_err(|_| ApiError::forbidden())?;
    let mut scopes = 0;
    if r.runner_type == "project_type" {
        let served: Vec<i64> =
            sqlx::query_scalar("SELECT project_id FROM runner_projects WHERE runner_id = ?")
                .bind(id)
                .fetch_all(&app.db)
                .await?;
        for pid in served {
            let ctx = perm::project_ctx(app, auth, &pid.to_string())
                .await
                .map_err(|_| ApiError::forbidden())?;
            ctx.require(crate::models::MAINTAINER)?;
            scopes += 1;
        }
    } else if r.runner_type == "group_type" {
        let groups: Vec<i64> =
            sqlx::query_scalar("SELECT namespace_id FROM runner_namespaces WHERE runner_id = ?")
                .bind(id)
                .fetch_all(&app.db)
                .await?;
        for g in groups {
            let ctx = perm::group_ctx(app, auth, &g.to_string())
                .await
                .map_err(|_| ApiError::forbidden())?;
            ctx.require(crate::models::OWNER)?;
            scopes += 1;
        }
    }
    if scopes == 0 {
        return Err(ApiError::forbidden());
    }
    Ok(r)
}

/// `POST /runners/:id/reset_authentication_token`: a new token, which only the caller knows; the
/// caller now answers for the runner.
async fn reset_token(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    managed_runner(&app, &auth, id).await?;
    let user = auth.user()?;
    let token = crypto::new_token("glrt-");
    let mut tx = app.db.begin().await?;
    sqlx::query("UPDATE runners SET token_hash = ?, created_by_id = ? WHERE id = ?")
        .bind(crypto::hash_token(&token))
        .bind(user.id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for sql in [
        "UPDATE runner_projects SET created_by_id = ? WHERE runner_id = ?",
        "UPDATE runner_namespaces SET created_by_id = ? WHERE runner_id = ?",
    ] {
        sqlx::query(sql)
            .bind(user.id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    end_jobs(&app, id, None).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"token": token, "token_expires_at": null})),
    )
        .into_response())
}

fn tag_list(p: &Params) -> Option<Vec<String>> {
    p.list("tag_list")
}

async fn admin_update(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let r = managed_runner(&app, &auth, id).await?;
    let paused = match (p.bool("paused")?, p.bool("active")?) {
        (Some(x), _) => x,
        (None, Some(a)) => !a,
        _ => r.paused,
    };
    let access = p.str("access_level").unwrap_or(r.access_level.clone());
    if !matches!(access.as_str(), "not_protected" | "ref_protected") {
        return Err(ApiError::param("access_level does not have a valid value"));
    }
    sqlx::query("UPDATE runners SET description = ?, tag_list = ?, run_untagged = ?, paused = ?, locked = ?, access_level = ?, maximum_timeout = ?, maintenance_note = ? WHERE id = ?")
        .bind(p.str("description").unwrap_or(r.description.clone()))
        .bind(serde_json::to_string(&tag_list(&p).unwrap_or(r.tags())).unwrap())
        .bind(p.bool("run_untagged")?.unwrap_or(r.run_untagged))
        .bind(paused)
        .bind(p.bool("locked")?.unwrap_or(r.locked))
        .bind(access)
        .bind(if p.has("maximum_timeout") { p.i64("maximum_timeout")? } else { r.maximum_timeout })
        .bind(p.str("maintenance_note").or(r.maintenance_note.clone()))
        .bind(id)
        .execute(&app.db)
        .await?;
    let r = load_runner(&app, id).await?;
    Ok(Json(runner_json(&app, &r, true).await?))
}

async fn admin_delete(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    managed_runner(&app, &auth, id).await?;
    end_jobs(&app, id, None).await?;
    sqlx::query("DELETE FROM runners WHERE id = ?")
        .bind(id)
        .execute(&app.db)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /user/runners`: instance runners (administrators), project runners (`project_id`,
/// Maintainer of that project, E5.5) or group runners (`group_id`, Owner of that group, E6.1).
async fn admin_create(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    let (admin, kind, project, group) = match p.str("runner_type").as_deref() {
        Some("instance_type") | None => (auth.admin()?.clone(), "instance_type", None, None),
        Some("project_type") => {
            let pid = p
                .i64("project_id")?
                .ok_or_else(|| ApiError::param("project_id is missing"))?;
            let ctx = crate::perm::project_ctx(&app, &auth, &pid.to_string()).await?;
            ctx.require(crate::models::MAINTAINER)?;
            (ctx.user()?.clone(), "project_type", Some(pid), None)
        }
        Some("group_type") => {
            let gid = p
                .i64("group_id")?
                .ok_or_else(|| ApiError::param("group_id is missing"))?;
            let ctx = crate::perm::group_ctx(&app, &auth, &gid.to_string()).await?;
            ctx.require(crate::models::OWNER)?;
            (auth.user()?.clone(), "group_type", None, Some(gid))
        }
        Some(_) => return Err(ApiError::param("runner_type does not have a valid value")),
    };
    let token = crypto::new_token("glrt-");
    let access = p
        .str("access_level")
        .unwrap_or_else(|| "not_protected".into());
    if !matches!(access.as_str(), "not_protected" | "ref_protected") {
        return Err(ApiError::param("access_level does not have a valid value"));
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO runners (token_hash, description, tag_list, run_untagged, paused, locked, access_level, maximum_timeout, maintenance_note, created_by_id, created_at, runner_type) \
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(crypto::hash_token(&token))
    .bind(p.str("description").unwrap_or_default())
    .bind(serde_json::to_string(&tag_list(&p).unwrap_or_default()).unwrap())
    .bind(p.bool("run_untagged")?.unwrap_or(true))
    .bind(p.flag("paused")?)
    .bind(p.flag("locked")?)
    .bind(access)
    .bind(p.i64("maximum_timeout")?)
    .bind(p.str("maintenance_note"))
    .bind(admin.id)
    .bind(db::now())
    .bind(kind)
    .fetch_one(&app.db)
    .await?;
    if let Some(pid) = project {
        sqlx::query(
            "INSERT INTO runner_projects (runner_id, project_id, created_at, created_by_id, via_project_id) VALUES (?1,?2,?3,?4,?2)",
        )
        .bind(id)
        .bind(pid)
        .bind(db::now())
        .bind(admin.id)
        .execute(&app.db)
        .await?;
    }
    if let Some(gid) = group {
        sqlx::query(
            "INSERT INTO runner_namespaces (runner_id, namespace_id, created_at, created_by_id) VALUES (?,?,?,?)",
        )
        .bind(id)
        .bind(gid)
        .bind(db::now())
        .bind(admin.id)
        .execute(&app.db)
        .await?;
    }
    Ok((
        StatusCode::CREATED,
        Json(json!({"id": id, "token": token, "token_expires_at": null})),
    )
        .into_response())
}
