//! Forks (SPEC-EVOLUTIVA E4.3): a copy in the user's namespace, made by a queued
//! `git fetch` of every branch and tag; LFS objects are shared, not copied.

use axum::Router;
use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::{get, post};
use serde_json::{Value, json};

use crate::auth::Auth;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::git::cmd;
use crate::models::OWNER;
use crate::params::Params;
use crate::perm;
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v4/projects/{id}/fork", post(fork).delete(unfork))
        .route("/api/v4/projects/{id}/forks", get(forks))
}

fn rank(v: &str) -> u8 {
    match v {
        "public" => 2,
        "internal" => 1,
        _ => 0,
    }
}

/// `POST P/fork` (`name`, `path`, `visibility`, `description`): 201 with `import_status`
/// `scheduled`; the copy runs in the background.
async fn fork(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let src = perm::project_ctx(&app, &auth, &id).await?;
    src.require_code()?;
    let user = src.user()?.clone();
    if src.job_id.is_some() {
        return Err(ApiError::forbidden());
    }
    // A fork is never more visible than its origin.
    let visibility = p
        .str("visibility")
        .unwrap_or_else(|| src.project.visibility.clone());
    if !matches!(visibility.as_str(), "private" | "internal" | "public") {
        return Err(ApiError::param("visibility does not have a valid value"));
    }
    if rank(&visibility) > rank(&src.project.visibility) {
        return Err(ApiError::validation(
            "visibility_level",
            "can not be more permissive than the source project",
        ));
    }
    let path = p.text("path").unwrap_or_else(|| src.project.path.clone());
    let name = p.text("name").unwrap_or_else(|| src.project.name.clone());
    let ns =
        super::projects::target_namespace(&app, &auth, &p, "namespace_id", &visibility).await?;
    let project = super::projects::create_project(
        &app,
        &ns,
        &user,
        &name,
        &path,
        &p.str("description")
            .unwrap_or_else(|| src.project.description.clone()),
        &visibility,
        src.project.default_branch.as_deref(),
    )
    .await?;
    let now = db::now();
    sqlx::query("UPDATE projects SET forked_from_id = ?, import_status = 'scheduled', merge_method = ?, squash_option = ? WHERE id = ?")
        .bind(src.id())
        .bind(&src.project.merge_method)
        .bind(&src.project.squash_option)
        .bind(project.id)
        .execute(&app.db)
        .await?;
    sqlx::query("INSERT OR IGNORE INTO lfs_objects_projects (project_id, oid, created_at) SELECT ?, oid, ? FROM lfs_objects_projects WHERE project_id = ?")
        .bind(project.id)
        .bind(&now)
        .bind(src.id())
        .execute(&app.db)
        .await?;
    crate::queue::enqueue(
        &app,
        "fork",
        json!({"project_id": project.id, "source_id": src.id()}),
        0,
    )
    .await?;
    let project = crate::events::load_project(&app, project.id)
        .await?
        .ok_or_else(|| ApiError::internal("project vanished"))?;
    let ctx = perm::ctx_for(&app, &auth, project).await?;
    Ok(super::created(
        super::projects::project_json(&app, &ctx).await?,
    ))
}

/// The `fork` job: copies branches and tags from the origin, then marks the import finished.
pub async fn fork_job(app: &App, payload: &Value) -> Result<(), String> {
    let pid = payload["project_id"].as_i64().unwrap_or(0);
    let sid = payload["source_id"].as_i64().unwrap_or(0);
    let set = |status: &'static str, err: Option<String>| async move {
        sqlx::query("UPDATE projects SET import_status = ?, import_error = ? WHERE id = ?")
            .bind(status)
            .bind(err)
            .bind(pid)
            .execute(&app.db)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    // The origin is read for whoever asked for the fork, with the access they have now.
    let e = |e: ApiError| format!("{:?}", e.body);
    let fork = crate::events::load_project(app, pid).await.map_err(e)?;
    let user = match fork.and_then(|f| f.created_by_id) {
        Some(u) => crate::auth::user_by_id(app, u).await.map_err(e)?,
        None => None,
    };
    let readable: bool = match user.filter(|u| u.active()) {
        Some(u) => sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT EXISTS (SELECT 1 FROM projects p WHERE p.id = ? AND {})",
            perm::code_filter(Some(&u))
        )))
        .bind(sid)
        .fetch_one(&app.db)
        .await
        .map_err(|e| e.to_string())?,
        None => false,
    };
    if !readable {
        return set("failed", Some("The origin is no longer accessible".into())).await;
    }
    set("started", None).await?;
    let src = app.cfg.repo_path(sid).display().to_string();
    let res = cmd::run(
        app,
        &app.cfg.repo_path(pid),
        &[
            "fetch",
            "--quiet",
            "--no-tags",
            &src,
            "+refs/heads/*:refs/heads/*",
            "+refs/tags/*:refs/tags/*",
        ],
        None,
        &[],
    )
    .await;
    app.repos.forget(&app.cfg.repo_path(pid));
    match res {
        Ok(out) if out.ok() => set("finished", None).await,
        Ok(out) => set("failed", Some(out.stderr.trim().to_string())).await,
        Err(e) => set("failed", Some(format!("{:?}", e.body))).await,
    }
}

/// `GET P/forks`: the forks the caller can see.
async fn forks(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let mut map = p.map.clone();
    map.insert("__forked_from".into(), json!(ctx.id()));
    super::project_list(&app, &auth, &Params::from_map(map), None).await
}

/// `DELETE P/fork`: forgets the fork relationship (Owner).
async fn unfork(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(OWNER)?;
    if ctx.project.forked_from_id.is_none() {
        return Err(ApiError::new(
            axum::http::StatusCode::NOT_MODIFIED,
            "304 Not Modified",
        ));
    }
    sqlx::query("UPDATE projects SET forked_from_id = NULL WHERE id = ?")
        .bind(ctx.id())
        .execute(&app.db)
        .await?;
    Ok(super::no_content())
}
