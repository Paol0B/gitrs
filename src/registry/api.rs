//! Container registry REST API (GitLab's): `GET P/registry/repositories`,
//! `DELETE …/:repository_id`, `GET …/:repository_id/tags`, `GET, DELETE …/tags/:tag_name`.
//! Reading needs pull access (Reporter, or a non-private project); deleting needs Maintainer.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get};
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::auth::Auth;
use crate::error::{ApiError, ApiResult};
use crate::models::MAINTAINER;
use crate::params::{Params, paginated};
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v4/projects/{id}/registry/repositories", get(list))
        .route(
            "/api/v4/projects/{id}/registry/repositories/{rid}",
            delete(remove),
        )
        .route(
            "/api/v4/projects/{id}/registry/repositories/{rid}/tags",
            get(tags),
        )
        .route(
            "/api/v4/projects/{id}/registry/repositories/{rid}/tags/{tag}",
            get(tag).delete(delete_tag),
        )
}

async fn ctx(app: &App, auth: &Auth, id: &str) -> ApiResult<ProjectCtx> {
    if !app.cfg.registry_enabled {
        return Err(ApiError::not_found("Container registry"));
    }
    let ctx = perm::project_ctx(app, auth, id).await?;
    ctx.require_code()?;
    Ok(ctx)
}

/// (id, image path) of a repository of the project.
async fn repo(app: &App, ctx: &ProjectCtx, rid: i64) -> ApiResult<(i64, String)> {
    let name: String = sqlx::query_scalar(
        "SELECT name FROM registry_repositories WHERE id = ? AND project_id = ?",
    )
    .bind(rid)
    .bind(ctx.id())
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found("Repository"))?;
    Ok((rid, image_path(ctx, &name)))
}

fn image_path(ctx: &ProjectCtx, name: &str) -> String {
    let p = ctx.project.full_path().to_lowercase();
    if name.is_empty() {
        p
    } else {
        format!("{p}/{name}")
    }
}

fn tag_json(app: &App, path: &str, tag: &str) -> Value {
    json!({"name": tag, "path": format!("{path}:{tag}"), "location": format!("{}/{path}:{tag}", super::host(app))})
}

async fn tag_names(app: &App, rid: i64) -> ApiResult<Vec<String>> {
    Ok(
        sqlx::query_scalar("SELECT name FROM registry_tags WHERE repository_id = ? ORDER BY name")
            .bind(rid)
            .fetch_all(&app.db)
            .await?,
    )
}

/// `GET P/registry/repositories[?tags=true&tags_count=true]`.
async fn list(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = ctx(&app, &auth, &id).await?;
    let page = p.page()?;
    let rows: Vec<(i64, String, String)> = sqlx::query_as("SELECT id, name, created_at FROM registry_repositories WHERE project_id = ? ORDER BY id LIMIT ? OFFSET ?")
        .bind(ctx.id())
        .bind(page.limit())
        .bind(page.offset())
        .fetch_all(&app.db)
        .await?;
    let total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM registry_repositories WHERE project_id = ?")
            .bind(ctx.id())
            .fetch_one(&app.db)
            .await?;
    let (with_tags, with_count) = (
        p.bool("tags")?.unwrap_or(false),
        p.bool("tags_count")?.unwrap_or(false),
    );
    let mut items = vec![];
    for (rid, name, created_at) in rows {
        let path = image_path(&ctx, &name);
        let mut v = json!({
            "id": rid, "name": name, "path": path, "project_id": ctx.id(),
            "location": format!("{}/{path}", super::host(&app)), "created_at": created_at,
            "cleanup_policy_started_at": null, "status": null,
        });
        if with_tags || with_count {
            let names = tag_names(&app, rid).await?;
            if with_count {
                v["tags_count"] = json!(names.len());
            }
            if with_tags {
                v["tags"] = names.iter().map(|t| tag_json(&app, &path, t)).collect();
            }
        }
        items.push(v);
    }
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

/// `DELETE P/registry/repositories/:repository_id`: the blobs become candidates for the cleanup.
async fn remove(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, rid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let (rid, _) = repo(&app, &ctx, rid).await?;
    sqlx::query("DELETE FROM registry_repositories WHERE id = ?")
        .bind(rid)
        .execute(&app.db)
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"message": "202 Accepted"})),
    )
        .into_response())
}

/// `GET P/registry/repositories/:repository_id/tags`.
async fn tags(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, rid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = ctx(&app, &auth, &id).await?;
    let (rid, path) = repo(&app, &ctx, rid).await?;
    let page = p.page()?;
    let names = tag_names(&app, rid).await?;
    let total = names.len() as i64;
    let items = names
        .iter()
        .skip(page.offset() as usize)
        .take(page.limit() as usize)
        .map(|t| tag_json(&app, &path, t))
        .collect();
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

/// `GET P/registry/repositories/:repository_id/tags/:tag_name`: `revision` is the image (config)
/// digest without the algorithm, as in GitLab; `digest` is the manifest digest.
async fn tag(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, rid, tag)): Path<(String, i64, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = ctx(&app, &auth, &id).await?;
    let (rid, path) = repo(&app, &ctx, rid).await?;
    let (digest, content, total_size, created_at): (String, Vec<u8>, i64, String) = sqlx::query_as(
        "SELECT m.digest, m.content, m.total_size, t.updated_at FROM registry_tags t JOIN registry_manifests m ON m.id = t.manifest_id WHERE t.repository_id = ? AND t.name = ?",
    )
    .bind(rid)
    .bind(&tag)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found("Tag"))?;
    let m: Value = serde_json::from_slice(&content).unwrap_or_default();
    let revision = m["config"]["digest"]
        .as_str()
        .unwrap_or(&digest)
        .trim_start_matches("sha256:")
        .to_string();
    let mut v = tag_json(&app, &path, &tag);
    v["revision"] = json!(revision);
    v["short_revision"] = json!(revision.chars().take(9).collect::<String>());
    v["digest"] = json!(digest);
    v["created_at"] = json!(created_at);
    v["total_size"] = json!(total_size);
    Ok(Json(v))
}

/// `DELETE P/registry/repositories/:repository_id/tags/:tag_name`.
async fn delete_tag(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, rid, tag)): Path<(String, i64, String)>,
) -> ApiResult<StatusCode> {
    let ctx = ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let (rid, _) = repo(&app, &ctx, rid).await?;
    if !super::drop_tag(&app, rid, &tag).await? {
        return Err(ApiError::not_found("Tag"));
    }
    Ok(StatusCode::OK)
}
