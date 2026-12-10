//! Releases and release links.

use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

use super::created;
use crate::auth::Auth;
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::models::{DEVELOPER, MAINTAINER};
use crate::params::{Params, paginated};
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    let r = "/api/v4/projects/{id}/releases";
    Router::new()
        .route(r, get(list).post(create))
        .route(
            &format!("{r}/{{tag}}"),
            get(show).put(update).delete(remove),
        )
        .route(
            &format!("{r}/{{tag}}/assets/links"),
            get(list_links).post(create_link),
        )
        .route(
            &format!("{r}/{{tag}}/assets/links/{{link_id}}"),
            get(get_link).put(update_link).delete(delete_link),
        )
}

#[derive(sqlx::FromRow, Clone)]
struct ReleaseRow {
    id: i64,
    tag_name: String,
    name: String,
    description: String,
    author_id: Option<i64>,
    created_at: String,
    released_at: String,
}

#[derive(sqlx::FromRow, Clone)]
struct LinkRow {
    id: i64,
    name: String,
    url: String,
    filepath: Option<String>,
    link_type: String,
}

fn link_json(app: &App, ctx: &ProjectCtx, tag: &str, l: &LinkRow) -> Value {
    let direct = match &l.filepath {
        Some(fp) => format!(
            "{}/-/releases/{tag}/downloads{fp}",
            entities::project_url(app, &ctx.project)
        ),
        None => l.url.clone(),
    };
    json!({"id": l.id, "name": l.name, "url": l.url, "direct_asset_url": direct, "link_type": l.link_type})
}

async fn links(app: &App, release_id: i64) -> ApiResult<Vec<LinkRow>> {
    Ok(sqlx::query_as("SELECT id, name, url, filepath, link_type FROM release_links WHERE release_id = ? ORDER BY id")
        .bind(release_id)
        .fetch_all(&app.db)
        .await?)
}

async fn release_json(app: &App, ctx: &ProjectCtx, r: &ReleaseRow) -> ApiResult<Value> {
    let p = &ctx.project;
    let author = match r.author_id {
        Some(id) => crate::auth::user_by_id(app, id).await?,
        None => None,
    };
    let tag = super::repository::find_tag(app, ctx, &r.tag_name).await?;
    let commit = match &tag {
        Some(t) => Some(
            super::repository::commit_info(app, p.id, super::repository::oid(&t.target)?).await?,
        ),
        None => None,
    };
    let ls = links(app, r.id).await?;
    let ms: Vec<entities::MilestoneRow> =
        sqlx::query_as("SELECT m.* FROM milestones m JOIN release_milestones rm ON rm.milestone_id = m.id WHERE rm.release_id = ?")
            .bind(r.id)
            .fetch_all(&app.db)
            .await?;
    let web = entities::project_url(app, p);
    let api = format!(
        "{}/api/v4/projects/{}/repository/archive",
        app.cfg.external_url, p.id
    );
    let sources: Vec<Value> = ["zip", "tar.gz", "tar"]
        .iter()
        .map(|f| json!({"format": f, "url": format!("{api}.{f}?sha={}", r.tag_name)}))
        .collect();
    let can_read_code = ctx.can_read_code();
    Ok(json!({
        "name": r.name, "tag_name": r.tag_name, "description": r.description, "created_at": r.created_at,
        "released_at": r.released_at, "upcoming_release": r.released_at > db::now(),
        "description_html": crate::markdown::render(&r.description, Some(p)),
        "author": entities::user_opt(app, author.as_ref()),
        "commit": if can_read_code { commit.as_ref().map(|c| entities::commit(app, p, c)) } else { None },
        "milestones": ms.iter().map(|m| entities::milestone(app, p, m)).collect::<Vec<_>>(),
        "commit_path": commit.as_ref().filter(|_| can_read_code).map(|c| format!("/{}/-/commit/{}", p.full_path(), c.id)),
        "tag_path": format!("/{}/-/tags/{}", p.full_path(), r.tag_name),
        "assets": {"count": ls.len() + if can_read_code { sources.len() } else { 0 },
            "sources": if can_read_code { sources } else { vec![] },
            "links": ls.iter().map(|l| link_json(app, ctx, &r.tag_name, l)).collect::<Vec<_>>()},
        "evidences": [],
        "_links": {"self": format!("{web}/-/releases/{}", r.tag_name), "edit_url": format!("{web}/-/releases/{}/edit", r.tag_name)},
    }))
}

async fn find(app: &App, ctx: &ProjectCtx, tag: &str) -> ApiResult<ReleaseRow> {
    sqlx::query_as("SELECT id, tag_name, name, description, author_id, created_at, released_at FROM releases WHERE project_id = ? AND tag_name = ?")
        .bind(ctx.id())
        .bind(tag)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Release"))
}

async fn list(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let page = p.page()?;
    let (col, dir) = p.order(
        &[("released_at", "released_at"), ("created_at", "created_at")],
        "released_at",
    )?;
    let rows: Vec<ReleaseRow> = sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
        "SELECT id, tag_name, name, description, author_id, created_at, released_at FROM releases WHERE project_id = ? ORDER BY {col} {dir}, id {dir} LIMIT ? OFFSET ?"
    )))
    .bind(ctx.id())
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let (total,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM releases WHERE project_id = ?")
        .bind(ctx.id())
        .fetch_one(&app.db)
        .await?;
    let mut items = vec![];
    for r in &rows {
        items.push(release_json(&app, &ctx, r).await?);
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
    Path((id, tag)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let r = find(&app, &ctx, &tag).await?;
    Ok(Json(release_json(&app, &ctx, &r).await?))
}

async fn set_milestones(
    app: &App,
    ctx: &ProjectCtx,
    release_id: i64,
    titles: &[String],
) -> ApiResult<()> {
    sqlx::query("DELETE FROM release_milestones WHERE release_id = ?")
        .bind(release_id)
        .execute(&app.db)
        .await?;
    for t in titles {
        let mid: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT id FROM milestones WHERE {} AND title = ? ORDER BY project_id IS NULL LIMIT 1",
            ctx.project.scope_sql("")
        )))
        .bind(t)
        .fetch_optional(&app.db)
        .await?;
        let mid =
            mid.ok_or_else(|| ApiError::bad_request(format!("Milestone {t} does not exist")))?;
        sqlx::query("INSERT INTO release_milestones (release_id, milestone_id) VALUES (?,?)")
            .bind(release_id)
            .bind(mid)
            .execute(&app.db)
            .await?;
    }
    Ok(())
}

fn link_type(p: &Params) -> ApiResult<String> {
    let t = p.str("link_type").unwrap_or_else(|| "other".into());
    if !matches!(t.as_str(), "other" | "runbook" | "image" | "package") {
        return Err(ApiError::param("link_type does not have a valid value"));
    }
    Ok(t)
}

fn check_link(url: &str, filepath: Option<&str>) -> ApiResult<()> {
    match url::Url::parse(url) {
        Ok(u) if matches!(u.scheme(), "http" | "https" | "ftp") => {}
        _ => {
            return Err(ApiError::validation(
                "url",
                "is blocked: Only allowed schemes are http, https, ftp",
            ));
        }
    }
    if filepath.is_some_and(|f| !f.starts_with('/') || f.contains("..")) {
        return Err(ApiError::validation("filepath", "is in an invalid format"));
    }
    Ok(())
}

async fn insert_link(
    app: &App,
    release_id: i64,
    name: &str,
    url: &str,
    filepath: Option<String>,
    kind: &str,
) -> ApiResult<i64> {
    check_link(url, filepath.as_deref())?;
    sqlx::query_scalar("INSERT INTO release_links (release_id, name, url, filepath, link_type, created_at) VALUES (?,?,?,?,?,?) RETURNING id")
        .bind(release_id)
        .bind(name)
        .bind(url)
        .bind(filepath)
        .bind(kind)
        .bind(db::now())
        .fetch_one(&app.db)
        .await
        .map_err(|e| match ApiError::from(e) {
            e if e.status == axum::http::StatusCode::CONFLICT => ApiError::validation("name", "has already been taken"),
            e => e,
        })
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
    let tag = p.req("tag_name")?;
    if super::repository::find_tag(&app, &ctx, &tag)
        .await?
        .is_none()
    {
        let r = p
            .text("ref")
            .ok_or_else(|| ApiError::bad_request("Ref is not specified"))?;
        super::repository::make_tag(&app, &ctx, &tag, &r, p.str("tag_message").as_deref()).await?;
    }
    let now = db::now();
    let released_at = match p.text("released_at") {
        Some(r) => db::parse_time(&r)
            .map(db::fmt_time)
            .ok_or_else(|| ApiError::param("released_at is invalid"))?,
        None => now.clone(),
    };
    let rid: i64 = sqlx::query_scalar(
        "INSERT INTO releases (project_id, tag_name, name, description, author_id, created_at, released_at) VALUES (?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(ctx.id())
    .bind(&tag)
    .bind(p.text("name").unwrap_or(tag.clone()))
    .bind(p.str("description").unwrap_or_default())
    .bind(user.id)
    .bind(&now)
    .bind(&released_at)
    .fetch_one(&app.db)
    .await
    .map_err(|e| match ApiError::from(e) {
        e if e.status == axum::http::StatusCode::CONFLICT => ApiError::conflict("Release already exists"),
        e => e,
    })?;
    if let Some(ms) = p.list("milestones") {
        set_milestones(&app, &ctx, rid, &ms).await?;
    }
    if let Some(Value::Object(assets)) = p.value("assets")
        && let Some(Value::Array(list)) = assets.get("links")
    {
        for l in list {
            let lp = Params::from_map(l.as_object().cloned().unwrap_or_default());
            insert_link(
                &app,
                rid,
                &lp.req("name")?,
                &lp.req("url")?,
                lp.text("filepath").or(lp.text("direct_asset_path")),
                &link_type(&lp)?,
            )
            .await?;
        }
    }
    let r = find(&app, &ctx, &tag).await?;
    let v = release_json(&app, &ctx, &r).await?;
    crate::webhooks::release_event(&app, &ctx.project, v.clone(), "create").await?;
    Ok(created(v))
}

async fn update(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, tag)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let r = find(&app, &ctx, &tag).await?;
    let released_at = match p.text("released_at") {
        Some(x) => db::parse_time(&x)
            .map(db::fmt_time)
            .ok_or_else(|| ApiError::param("released_at is invalid"))?,
        None => r.released_at.clone(),
    };
    sqlx::query("UPDATE releases SET name = ?, description = ?, released_at = ? WHERE id = ?")
        .bind(p.text("name").unwrap_or(r.name.clone()))
        .bind(p.str("description").unwrap_or(r.description.clone()))
        .bind(released_at)
        .bind(r.id)
        .execute(&app.db)
        .await?;
    if let Some(ms) = p.list("milestones") {
        set_milestones(&app, &ctx, r.id, &ms).await?;
    }
    let r = find(&app, &ctx, &tag).await?;
    let v = release_json(&app, &ctx, &r).await?;
    crate::webhooks::release_event(&app, &ctx.project, v.clone(), "update").await?;
    Ok(Json(v))
}

async fn remove(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, tag)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let r = find(&app, &ctx, &tag).await?;
    let v = release_json(&app, &ctx, &r).await?;
    sqlx::query("DELETE FROM releases WHERE id = ?")
        .bind(r.id)
        .execute(&app.db)
        .await?;
    crate::webhooks::release_event(&app, &ctx.project, v.clone(), "delete").await?;
    Ok(Json(v))
}

async fn list_links(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, tag)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let page = p.page()?;
    let r = find(&app, &ctx, &tag).await?;
    let ls = links(&app, r.id).await?;
    let total = ls.len() as i64;
    let items = ls
        .iter()
        .skip(page.offset() as usize)
        .take(page.limit() as usize)
        .map(|l| link_json(&app, &ctx, &tag, l))
        .collect();
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

async fn find_link(app: &App, release_id: i64, link_id: i64) -> ApiResult<LinkRow> {
    sqlx::query_as("SELECT id, name, url, filepath, link_type FROM release_links WHERE id = ? AND release_id = ?")
        .bind(link_id)
        .bind(release_id)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Link"))
}

async fn create_link(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, tag)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let r = find(&app, &ctx, &tag).await?;
    let lid = insert_link(
        &app,
        r.id,
        &p.req("name")?,
        &p.req("url")?,
        p.text("filepath").or(p.text("direct_asset_path")),
        &link_type(&p)?,
    )
    .await?;
    let l = find_link(&app, r.id, lid).await?;
    Ok(created(link_json(&app, &ctx, &tag, &l)))
}

async fn get_link(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, tag, lid)): Path<(String, String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let r = find(&app, &ctx, &tag).await?;
    Ok(Json(link_json(
        &app,
        &ctx,
        &tag,
        &find_link(&app, r.id, lid).await?,
    )))
}

async fn update_link(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, tag, lid)): Path<(String, String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let r = find(&app, &ctx, &tag).await?;
    let l = find_link(&app, r.id, lid).await?;
    let url = p.text("url").unwrap_or(l.url.clone());
    let fp = if p.has("filepath") || p.has("direct_asset_path") {
        p.text("filepath").or(p.text("direct_asset_path"))
    } else {
        l.filepath.clone()
    };
    check_link(&url, fp.as_deref())?;
    let kind = if p.has("link_type") {
        link_type(&p)?
    } else {
        l.link_type.clone()
    };
    sqlx::query(
        "UPDATE release_links SET name = ?, url = ?, filepath = ?, link_type = ? WHERE id = ?",
    )
    .bind(p.text("name").unwrap_or(l.name.clone()))
    .bind(&url)
    .bind(fp)
    .bind(kind)
    .bind(l.id)
    .execute(&app.db)
    .await?;
    Ok(Json(link_json(
        &app,
        &ctx,
        &tag,
        &find_link(&app, r.id, lid).await?,
    )))
}

async fn delete_link(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, tag, lid)): Path<(String, String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let r = find(&app, &ctx, &tag).await?;
    let l = find_link(&app, r.id, lid).await?;
    let v = link_json(&app, &ctx, &tag, &l);
    sqlx::query("DELETE FROM release_links WHERE id = ?")
        .bind(l.id)
        .execute(&app.db)
        .await?;
    Ok(Json(v))
}
