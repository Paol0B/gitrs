//! Trigger jobs (bridges, SPEC-EVOLUTIVA E5.4): child pipelines in the same project and
//! multi-project pipelines. A bridge never reaches a runner: when it would be queued it is marked
//! `running` and a `bridge` background job creates the downstream pipeline. With
//! `strategy: depend` the bridge ends with the downstream pipeline (`bridge_done` job).

use serde_json::{Value, json};

use super::pipeline::{self, CreateError, JobRow};
use crate::auth::Auth;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::state::App;

/// Child pipelines nest at most this deep; the same bound stops multi-project trigger loops.
const MAX_DEPTH: usize = 2;

pub fn is_bridge(def: &Value) -> bool {
    def["trigger"].is_object()
}

/// Queues the creation of the downstream pipeline of a bridge that was just marked `running`.
pub async fn queue(app: &App, job_id: i64) -> ApiResult<()> {
    crate::queue::enqueue(app, "bridge", json!({"job_id": job_id}), 0).await
}

async fn fail(app: &App, j: &JobRow, msg: &str) -> ApiResult<()> {
    let log = pipeline::log_path(app, j);
    if let Some(d) = log.parent() {
        tokio::fs::create_dir_all(d).await?;
    }
    let text = format!("Downstream pipeline creation failed: {msg}\n");
    tokio::fs::write(&log, &text).await?;
    sqlx::query("UPDATE jobs SET trace_size = ?, trace_full = 1 WHERE id = ?")
        .bind(text.len() as i64)
        .bind(j.id)
        .execute(&app.db)
        .await?;
    pipeline::finish_job(
        app,
        j,
        "failed",
        Some("downstream_pipeline_creation_failed"),
        None,
    )
    .await
}

/// The YAML of a child pipeline: the artifact file named by an `artifact` include, else the
/// includes themselves (JSON is YAML).
async fn child_yaml(app: &App, j: &JobRow, includes: &[Value]) -> Result<String, String> {
    let Some(art) = includes.iter().find(|i| i.get("artifact").is_some()) else {
        return Ok(json!({"include": includes}).to_string());
    };
    if includes.len() > 1 {
        return Err("an artifact include must be the only include of trigger:include".into());
    }
    let (path, job) = (
        art["artifact"].as_str().unwrap_or_default().to_string(),
        art["job"].as_str().unwrap_or_default().to_string(),
    );
    let src: Option<i64> = sqlx::query_scalar("SELECT id FROM jobs WHERE pipeline_id = ? AND name = ? AND retried = 0 ORDER BY id DESC LIMIT 1")
        .bind(j.pipeline_id)
        .bind(&job)
        .fetch_optional(&app.db)
        .await
        .map_err(|e| e.to_string())?;
    let src = src.ok_or_else(|| format!("job {job} not found"))?;
    let zip = pipeline::artifact_path(app, j.project_id, src);
    let path = path.trim_start_matches("./").to_string();
    let max = 1 << 20; // the size limit of any CI file
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        if !zip.exists() {
            return Err(format!("job {job} has no artifacts"));
        }
        let mut z = super::reports::open_zip(&zip)?;
        let e = z
            .by_name(&path)
            .map_err(|_| format!("{path} is not in the artifacts of {job}"))?;
        let mut s = String::new();
        e.take(max as u64 + 1)
            .read_to_string(&mut s)
            .map_err(|e| e.to_string())?;
        if s.len() > max {
            return Err(format!("{path} is too large"));
        }
        Ok(s)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Variables passed down: the bridge's YAML variables (`forward:yaml_variables`, default true)
/// and the upstream pipeline's variables (`forward:pipeline_variables`, default false).
async fn forwarded(app: &App, j: &JobRow, def: &Value) -> ApiResult<Vec<(String, String, String)>> {
    let fwd = &def["trigger"]["forward"];
    let mut out: Vec<(String, String, String)> = vec![];
    let mut put = |k: &str, v: &str, t: &str| {
        out.retain(|(x, _, _)| x != k);
        out.push((k.to_string(), v.to_string(), t.to_string()));
    };
    if fwd["yaml_variables"].as_bool().unwrap_or(true) {
        for list in [&def["global_variables"], &def["variables"]] {
            for v in list.as_array().into_iter().flatten() {
                put(
                    v["key"].as_str().unwrap_or_default(),
                    v["value"].as_str().unwrap_or_default(),
                    "env_var",
                );
            }
        }
    }
    if fwd["pipeline_variables"].as_bool().unwrap_or(false) {
        for (k, v, t) in pipeline::variables(app, j.pipeline_id).await? {
            put(&k, &v, &t);
        }
    }
    Ok(out)
}

/// The `bridge` background job.
pub async fn run_job(app: &App, payload: &Value) -> Result<(), String> {
    run(app, payload["job_id"].as_i64().unwrap_or(0))
        .await
        .map_err(|e| format!("{:?}", e.body))
}

async fn run(app: &App, job_id: i64) -> ApiResult<()> {
    let Some(j) = pipeline::job(app, job_id).await? else {
        return Ok(());
    };
    if j.status != "running" || j.downstream_pipeline_id.is_some() || !is_bridge(&j.def()) {
        return Ok(());
    }
    let def = j.def();
    let trig = &def["trigger"];
    let up = pipeline::pipeline(app, j.pipeline_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Pipeline"))?;
    let mut depth = 0;
    let mut cur = up.parent_pipeline_id;
    while let Some(id) = cur {
        depth += 1;
        cur = pipeline::pipeline(app, id)
            .await?
            .and_then(|p| p.parent_pipeline_id);
        if depth > MAX_DEPTH {
            break;
        }
    }
    if depth >= MAX_DEPTH {
        return fail(
            app,
            &j,
            &format!("downstream pipelines can be nested at most {MAX_DEPTH} levels deep"),
        )
        .await;
    }
    let user = match j.user_id {
        Some(id) if pipeline::may_run(app, j.project_id, Some(id)).await? => {
            crate::auth::user_by_id(app, id).await?
        }
        _ => None,
    };
    let Some(user) = user else {
        return fail(app, &j, "the pipeline has no user who can run it").await;
    };
    let vars = forwarded(app, &j, &def).await?;
    let created = if let Some(includes) = trig["include"].as_array() {
        let Some(p) = crate::events::load_project(app, j.project_id).await? else {
            return Ok(());
        };
        let yaml = match child_yaml(app, &j, includes).await {
            Ok(y) => y,
            Err(e) => return fail(app, &j, &e).await,
        };
        pipeline::create_inner(
            app,
            &p,
            &up.r#ref,
            up.tag,
            &up.sha,
            &up.before_sha,
            "parent_pipeline",
            Some(&user),
            vars,
            Some(yaml),
            Some(up.id),
        )
        .await?
    } else {
        let path = trig["project"].as_str().unwrap_or_default();
        let auth = Auth {
            user: Some(user.clone()),
            via: crate::mcp::via(crate::mcp::narrow(
                crate::mcp::perimeter(),
                crate::mcp::stored_perimeter(up.mcp_projects.as_deref()),
            )),
        };
        let Ok(ctx) = crate::perm::project_ctx(app, &auth, path).await else {
            return fail(
                app,
                &j,
                &format!("project {path} not found or access denied"),
            )
            .await;
        };
        let branch = trig["branch"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| {
                ctx.project
                    .default_branch
                    .clone()
                    .unwrap_or_else(|| "main".into())
            });
        if !crate::api::mr_ops::can_push(app, &ctx, &branch).await? {
            return fail(
                app,
                &j,
                &format!("{} may not run pipelines on {path}:{branch}", user.username),
            )
            .await;
        }
        let b = branch.clone();
        let sha = app
            .repos
            .with(app.cfg.repo_path(ctx.id()), move |r| {
                Ok(crate::git::repo::resolve_commit(
                    r,
                    &format!("refs/heads/{b}"),
                ))
            })
            .await?;
        let Some(sha) = sha else {
            return fail(app, &j, &format!("branch {branch} not found in {path}")).await;
        };
        pipeline::create_inner(
            app,
            &ctx.project,
            &branch,
            false,
            &sha.to_string(),
            "",
            "pipeline",
            Some(&user),
            vars,
            None,
            Some(up.id),
        )
        .await?
    };
    let pid = match created {
        Ok(pid) | Err(CreateError::Invalid(pid, _)) => pid,
        Err(CreateError::NoConfig) => {
            return fail(app, &j, "the downstream project has no CI configuration").await;
        }
        Err(CreateError::Filtered) => {
            return fail(
                app,
                &j,
                "no jobs in the downstream pipeline matched its rules",
            )
            .await;
        }
    };
    sqlx::query("UPDATE jobs SET downstream_pipeline_id = ?, updated_at = ? WHERE id = ?")
        .bind(pid)
        .bind(db::now())
        .bind(j.id)
        .execute(&app.db)
        .await?;
    if trig["strategy"].as_str() != Some("depend") {
        return pipeline::finish_job(app, &j, "success", None, None).await;
    }
    downstream_done(app, pid).await
}

/// The `bridge_done` background job, queued when a downstream pipeline finishes.
pub async fn done_job(app: &App, payload: &Value) -> Result<(), String> {
    downstream_done(app, payload["pipeline_id"].as_i64().unwrap_or(0))
        .await
        .map_err(|e| format!("{:?}", e.body))
}

/// A `strategy: depend` bridge takes the status of its finished downstream pipeline.
async fn downstream_done(app: &App, pipeline_id: i64) -> ApiResult<()> {
    let Some(down) = pipeline::pipeline(app, pipeline_id).await? else {
        return Ok(());
    };
    if !matches!(
        down.status.as_str(),
        "success" | "failed" | "canceled" | "skipped"
    ) {
        return Ok(());
    }
    let bridges: Vec<JobRow> = sqlx::query_as(
        "SELECT * FROM jobs WHERE downstream_pipeline_id = ? AND pipeline_id = ? AND status = 'running'",
    )
    .bind(pipeline_id)
    .bind(down.parent_pipeline_id)
    .fetch_all(&app.db)
    .await?;
    for b in bridges {
        pipeline::finish_job(app, &b, &down.status, None, None).await?;
    }
    Ok(())
}
