//! Project runners (SPEC-EVOLUTIVA E5.5): `GET, POST P/runners`, `DELETE P/runners/:runner_id`.

use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::{delete, get};
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::auth::Auth;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::models::MAINTAINER;
use crate::params::Params;
use crate::perm;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v4/projects/{id}/runners", get(list).post(enable))
        .route("/api/v4/projects/{id}/runners/{rid}", delete(disable))
}

pub(super) async fn row(app: &crate::state::App, id: i64) -> ApiResult<Value> {
    let (desc, kind, paused, contacted, tags): (String, String, bool, Option<String>, String) =
        sqlx::query_as("SELECT description, runner_type, paused, contacted_at, tag_list FROM runners WHERE id = ?")
            .bind(id)
            .fetch_one(&app.db)
            .await?;
    Ok(json!({
        "id": id, "description": desc, "runner_type": kind, "is_shared": kind == "instance_type", "paused": paused,
        "active": !paused, "online": crate::ci::runner::online(contacted.as_deref()),
        "status": crate::ci::runner::status(paused, contacted.as_deref()), "name": "gitlab-runner",
        "tag_list": serde_json::from_str::<Value>(&tags).unwrap_or(json!([])),
    }))
}

/// The runners that can take this project's jobs: its project runners, the group runners of the
/// groups above it, and instance runners if `shared_runners_enabled`.
async fn list(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let kind = p.str("type");
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM runners WHERE (runner_type = 'project_type' AND id IN (SELECT runner_id FROM runner_projects WHERE project_id = ?1)) \
         OR (runner_type = 'group_type' AND id IN (SELECT runner_id FROM runner_namespaces WHERE instr(?3, '/' || namespace_id || '/') > 0)) \
         OR (runner_type = 'instance_type' AND ?2) ORDER BY id",
    )
    .bind(ctx.id())
    .bind(ctx.project.shared_runners_enabled)
    .bind(&ctx.project.namespace_traversal)
    .fetch_all(&app.db)
    .await?;
    let mut out = vec![];
    for i in ids {
        let v = row(&app, i).await?;
        if kind.as_deref().is_none_or(|k| v["runner_type"] == k) {
            out.push(v);
        }
    }
    Ok(Json(Value::Array(out)))
}

/// `POST P/runners {runner_id}`: enables one of the caller's project runners here (the caller
/// must be Maintainer of a project the runner already serves), who answers for it from then on.
async fn enable(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let rid = p
        .i64("runner_id")?
        .ok_or_else(|| ApiError::param("runner_id is missing"))?;
    let found: Option<(String, bool, Option<i64>)> =
        sqlx::query_as("SELECT runner_type, locked, created_by_id FROM runners WHERE id = ?")
            .bind(rid)
            .fetch_optional(&app.db)
            .await?;
    let Some((_, locked, holder)) = found.filter(|(k, _, _)| k == "project_type") else {
        return Err(ApiError::not_found("Runner"));
    };
    let served: Vec<i64> = sqlx::query_scalar(
        "SELECT project_id FROM runner_projects WHERE runner_id = ? ORDER BY created_at, rowid",
    )
    .bind(rid)
    .fetch_all(&app.db)
    .await?;
    let mut allowed = auth.user.as_ref().is_some_and(|u| u.is_admin);
    if locked && !allowed && !served.contains(&ctx.id()) {
        return Err(ApiError::forbidden_msg(
            "The runner is locked to its projects",
        ));
    }
    // The project through which the caller has the runner; best one where its holder has a role too.
    let mut via = None;
    for pid in served {
        if let Ok(c) = perm::project_ctx(&app, &auth, &pid.to_string()).await
            && c.access >= MAINTAINER
        {
            allowed = true;
            if crate::ci::runner::maintains(&app, holder, pid).await? {
                via = via.or(Some(pid));
            }
        }
    }
    if !allowed {
        return Err(ApiError::forbidden());
    }
    sqlx::query(
        "INSERT INTO runner_projects (runner_id, project_id, created_at, created_by_id, via_project_id) VALUES (?,?,?,?,?) \
         ON CONFLICT (runner_id, project_id) DO UPDATE SET created_by_id = excluded.created_by_id, via_project_id = excluded.via_project_id",
    )
    .bind(rid)
    .bind(ctx.id())
    .bind(db::now())
    .bind(ctx.user()?.id)
    .bind(via)
    .execute(&app.db)
    .await?;
    Ok(super::created(row(&app, rid).await?))
}

/// `DELETE P/runners/:runner_id`: the runner stops serving this project.
async fn disable(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, rid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let n = sqlx::query("DELETE FROM runner_projects WHERE runner_id = ? AND project_id = ?")
        .bind(rid)
        .bind(ctx.id())
        .execute(&app.db)
        .await?;
    if n.rows_affected() == 0 {
        return Err(ApiError::not_found("Runner"));
    }
    Ok(super::no_content())
}
