//! Snippets (SPEC-EVOLUTIVA E6.3): personal (`/snippets`) and project (`P/snippets`) snippets
//! with several files, kept in the database (at most 10 files of 1 MiB): no repository, so
//! `http_url_to_repo` is null.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

use super::{created, no_content};
use crate::auth::Auth;
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::models::{MAINTAINER, REPORTER, User, visibility_rank};
use crate::params::{Params, paginated};
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

const MAX_FILES: usize = 10;
const MAX_FILE_SIZE: usize = 1 << 20;

pub fn router() -> Router<AppState> {
    let p = "/api/v4/projects/{id}/snippets";
    Router::new()
        .route("/api/v4/snippets", get(list_mine).post(create_personal))
        .route("/api/v4/snippets/public", get(list_public))
        .route(
            "/api/v4/snippets/{sid}",
            get(show_personal)
                .put(update_personal)
                .delete(delete_personal),
        )
        .route("/api/v4/snippets/{sid}/raw", get(raw_personal))
        .route(
            "/api/v4/snippets/{sid}/files/{ref}/{*path}",
            get(file_personal),
        )
        .route(p, get(list_project).post(create_project))
        .route(
            &format!("{p}/{{sid}}"),
            get(show_project).put(update_project).delete(delete_project),
        )
        .route(&format!("{p}/{{sid}}/raw"), get(raw_project))
        .route(
            &format!("{p}/{{sid}}/files/{{ref}}/{{*path}}"),
            get(file_project),
        )
}

#[derive(sqlx::FromRow, Clone)]
struct SnippetRow {
    id: i64,
    project_id: Option<i64>,
    author_id: i64,
    title: String,
    description: String,
    visibility: String,
    created_at: String,
    updated_at: String,
}

async fn files(app: &App, sid: i64) -> ApiResult<Vec<(String, Vec<u8>)>> {
    Ok(sqlx::query_as(
        "SELECT path, content FROM snippet_files WHERE snippet_id = ? ORDER BY position, path",
    )
    .bind(sid)
    .fetch_all(&app.db)
    .await?)
}

async fn snippet_json(app: &App, s: &SnippetRow, project: Option<&ProjectCtx>) -> ApiResult<Value> {
    let author = crate::auth::user_by_id(app, s.author_id).await?;
    let web = match project {
        Some(c) => format!(
            "{}/-/snippets/{}",
            entities::project_url(app, &c.project),
            s.id
        ),
        None => app.url(&format!("/-/snippets/{}", s.id)),
    };
    let api = match project {
        Some(c) => app.url(&format!("/api/v4/projects/{}/snippets/{}", c.id(), s.id)),
        None => app.url(&format!("/api/v4/snippets/{}", s.id)),
    };
    let names: Vec<String> = files(app, s.id)
        .await?
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    let file_list: Vec<Value> = names
        .iter()
        .map(|n| json!({"path": n, "raw_url": format!("{api}/files/main/{}/raw", percent_encoding::utf8_percent_encode(n, percent_encoding::NON_ALPHANUMERIC))}))
        .collect();
    Ok(json!({
        "id": s.id, "title": s.title, "description": s.description, "visibility": s.visibility,
        "author": author.as_ref().map(|u| entities::user_basic(app, u)), "updated_at": s.updated_at, "created_at": s.created_at,
        "project_id": s.project_id, "web_url": web, "raw_url": format!("{api}/raw"), "ssh_url_to_repo": null,
        "http_url_to_repo": null, "file_name": names.first(), "files": file_list, "imported": false, "imported_from": "none",
    }))
}

/// Can `user` see a personal snippet?
fn personal_visible(s: &SnippetRow, user: Option<&User>) -> bool {
    match s.visibility.as_str() {
        "public" => true,
        "internal" => user.is_some(),
        _ => user.is_some_and(|u| u.id == s.author_id || u.is_admin),
    }
}

/// Can the caller see a snippet of a project they can see? Private ones need a member, also for
/// their author: what is in a project stays with it.
fn project_visible(s: &SnippetRow, ctx: &ProjectCtx) -> bool {
    match s.visibility.as_str() {
        "public" => true,
        "internal" => ctx.user.is_some(),
        _ => ctx.member_level.is_some(),
    }
}

async fn load(app: &App, sid: i64, project_id: Option<i64>) -> ApiResult<SnippetRow> {
    sqlx::query_as("SELECT * FROM snippets WHERE id = ? AND project_id IS ?")
        .bind(sid)
        .bind(project_id)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Snippet"))
}

fn visibility(p: &Params, default: &str) -> ApiResult<String> {
    let v = p.str("visibility").unwrap_or_else(|| default.to_string());
    if !matches!(v.as_str(), "private" | "internal" | "public") {
        return Err(ApiError::param("visibility does not have a valid value"));
    }
    Ok(v)
}

fn valid_file_path(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 255
        && !p.split('/').any(|s| s.is_empty() || s == "." || s == "..")
        && !p.chars().any(char::is_control)
}

/// The files of a create: `files: [{file_path, content}]`, or the old `file_name` + `content`.
fn new_files(p: &Params) -> ApiResult<Vec<(String, Vec<u8>)>> {
    let mut out = vec![];
    if let Some(list) = p.value("files").and_then(Value::as_array) {
        for f in list {
            let path = f["file_path"].as_str().unwrap_or_default().to_string();
            let content = f["content"]
                .as_str()
                .ok_or_else(|| ApiError::param("files[content] is missing"))?;
            out.push((path, content.as_bytes().to_vec()));
        }
    } else {
        let content = p
            .str("content")
            .ok_or_else(|| ApiError::param("files is missing"))?;
        out.push((
            p.text("file_name")
                .unwrap_or_else(|| "snippetfile1.txt".into()),
            content.into_bytes(),
        ));
    }
    Ok(out)
}

fn check_files(files: &[(String, Vec<u8>)]) -> ApiResult<()> {
    if files.is_empty() {
        return Err(ApiError::param("files is missing"));
    }
    if files.len() > MAX_FILES {
        return Err(ApiError::validation(
            "files",
            format!("are limited to {MAX_FILES}"),
        ));
    }
    for (i, (path, content)) in files.iter().enumerate() {
        if !valid_file_path(path) {
            return Err(ApiError::validation(
                "files",
                format!("{path:?} is not a valid file path"),
            ));
        }
        if files[..i].iter().any(|(p, _)| p == path) {
            return Err(ApiError::validation(
                "files",
                format!("{path} is given twice"),
            ));
        }
        if content.len() > MAX_FILE_SIZE {
            return Err(ApiError::validation(
                "files",
                format!("{path} is larger than 1 MiB"),
            ));
        }
    }
    Ok(())
}

async fn insert(
    app: &App,
    project_id: Option<i64>,
    author: &User,
    p: &Params,
    vis: &str,
) -> ApiResult<i64> {
    let title = p.req("title")?;
    let fs = new_files(p)?;
    check_files(&fs)?;
    let now = db::now();
    let mut tx = app.db.begin().await?;
    let sid: i64 = sqlx::query_scalar(
        "INSERT INTO snippets (project_id, author_id, title, description, visibility, created_at, updated_at) VALUES (?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(project_id)
    .bind(author.id)
    .bind(title.chars().take(255).collect::<String>())
    .bind(p.str("description").unwrap_or_default())
    .bind(vis)
    .bind(&now)
    .bind(&now)
    .fetch_one(&mut *tx)
    .await?;
    for (i, (path, content)) in fs.iter().enumerate() {
        sqlx::query(
            "INSERT INTO snippet_files (snippet_id, position, path, content) VALUES (?,?,?,?)",
        )
        .bind(sid)
        .bind(i as i64)
        .bind(path)
        .bind(content)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(sid)
}

/// Updates title, description, visibility and files (`files: [{action, file_path, previous_path,
/// content}]` with create/update/delete/move, or the old `file_name` + `content`), validated
/// before anything is written.
async fn change(app: &App, s: &SnippetRow, p: &Params, vis: &str) -> ApiResult<()> {
    let mut fs = files(app, s.id).await?;
    if let Some(list) = p.value("files").and_then(Value::as_array) {
        for f in list {
            let path = f["file_path"].as_str().unwrap_or_default().to_string();
            let prev = f["previous_path"].as_str().map(str::to_string);
            let content = f["content"].as_str().map(|c| c.as_bytes().to_vec());
            let find =
                |fs: &Vec<(String, Vec<u8>)>, name: &str| fs.iter().position(|(p, _)| p == name);
            match f["action"].as_str().unwrap_or_default() {
                "create" => {
                    if find(&fs, &path).is_some() {
                        return Err(ApiError::validation(
                            "files",
                            format!("{path} already exists"),
                        ));
                    }
                    fs.push((
                        path,
                        content.ok_or_else(|| ApiError::param("files[content] is missing"))?,
                    ));
                }
                "update" => {
                    let i = find(&fs, &path).ok_or_else(|| {
                        ApiError::validation("files", format!("{path} does not exist"))
                    })?;
                    fs[i].1 =
                        content.ok_or_else(|| ApiError::param("files[content] is missing"))?;
                }
                "delete" => {
                    let i = find(&fs, &path).ok_or_else(|| {
                        ApiError::validation("files", format!("{path} does not exist"))
                    })?;
                    fs.remove(i);
                }
                "move" => {
                    let from =
                        prev.ok_or_else(|| ApiError::param("files[previous_path] is missing"))?;
                    let i = find(&fs, &from).ok_or_else(|| {
                        ApiError::validation("files", format!("{from} does not exist"))
                    })?;
                    if path != from && find(&fs, &path).is_some() {
                        return Err(ApiError::validation(
                            "files",
                            format!("{path} already exists"),
                        ));
                    }
                    fs[i].0 = path;
                    if let Some(c) = content {
                        fs[i].1 = c;
                    }
                }
                _ => return Err(ApiError::param("files[action] does not have a valid value")),
            }
        }
    } else if p.has("content") || p.has("file_name") {
        let first = fs
            .first()
            .cloned()
            .unwrap_or_else(|| ("snippetfile1.txt".into(), vec![]));
        fs = vec![(
            p.text("file_name").unwrap_or(first.0),
            p.str("content").map(String::into_bytes).unwrap_or(first.1),
        )];
    }
    check_files(&fs)?;
    let mut tx = app.db.begin().await?;
    sqlx::query("UPDATE snippets SET title = ?, description = ?, visibility = ?, updated_at = ? WHERE id = ?")
        .bind(p.text("title").unwrap_or(s.title.clone()))
        .bind(if p.has("description") { p.str("description").unwrap_or_default() } else { s.description.clone() })
        .bind(vis)
        .bind(db::now())
        .bind(s.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM snippet_files WHERE snippet_id = ?")
        .bind(s.id)
        .execute(&mut *tx)
        .await?;
    for (i, (path, content)) in fs.iter().enumerate() {
        sqlx::query(
            "INSERT INTO snippet_files (snippet_id, position, path, content) VALUES (?,?,?,?)",
        )
        .bind(s.id)
        .bind(i as i64)
        .bind(path)
        .bind(content)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// A snippet file as plain text, never rendered by the browser.
fn raw_response(name: &str, content: Vec<u8>) -> Response {
    let mut r = Body::from(content).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    let name = name.rsplit('/').next().unwrap_or(name).replace('"', "");
    if let Ok(v) = HeaderValue::from_str(&format!("inline; filename=\"{name}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    r
}

async fn page(
    app: &App,
    p: &Params,
    where_: &str,
    project: Option<&ProjectCtx>,
) -> ApiResult<Response> {
    let page = p.page()?;
    let rows: Vec<SnippetRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT * FROM snippets WHERE {where_} ORDER BY id DESC LIMIT {} OFFSET {}",
        page.limit(),
        page.offset()
    )))
    .fetch_all(&app.db)
    .await?;
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM snippets WHERE {where_}"
    )))
    .fetch_one(&app.db)
    .await?;
    let mut items = vec![];
    for s in &rows {
        items.push(snippet_json(app, s, project).await?);
    }
    Ok(paginated(
        &app.cfg.external_url,
        p,
        page,
        items,
        Some(total),
    ))
}

// ---- Personal ----

async fn list_mine(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    let u = auth.user()?;
    page(
        &app,
        &p,
        &format!("project_id IS NULL AND author_id = {}", u.id),
        None,
    )
    .await
}

async fn list_public(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    auth.user()?;
    page(
        &app,
        &p,
        "project_id IS NULL AND visibility = 'public'",
        None,
    )
    .await
}

async fn create_personal(
    State(app): State<AppState>,
    auth: Auth,
    p: Params,
) -> ApiResult<Response> {
    let u = auth.user()?.clone();
    let vis = visibility(&p, "private")?;
    let sid = insert(&app, None, &u, &p, &vis).await?;
    Ok(created(
        snippet_json(&app, &load(&app, sid, None).await?, None).await?,
    ))
}

async fn personal(app: &App, auth: &Auth, sid: i64) -> ApiResult<SnippetRow> {
    let s = load(app, sid, None).await?;
    if !personal_visible(&s, auth.user.as_ref()) {
        return Err(ApiError::not_found("Snippet"));
    }
    Ok(s)
}

fn own(auth: &Auth, s: &SnippetRow) -> ApiResult<()> {
    let u = auth.user()?;
    if u.id == s.author_id || u.is_admin {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

async fn show_personal(
    State(app): State<AppState>,
    auth: Auth,
    Path(sid): Path<i64>,
) -> ApiResult<Json<Value>> {
    let s = personal(&app, &auth, sid).await?;
    Ok(Json(snippet_json(&app, &s, None).await?))
}

async fn update_personal(
    State(app): State<AppState>,
    auth: Auth,
    Path(sid): Path<i64>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let s = personal(&app, &auth, sid).await?;
    own(&auth, &s)?;
    let vis = visibility(&p, &s.visibility)?;
    change(&app, &s, &p, &vis).await?;
    Ok(Json(
        snippet_json(&app, &load(&app, sid, None).await?, None).await?,
    ))
}

async fn delete_personal(
    State(app): State<AppState>,
    auth: Auth,
    Path(sid): Path<i64>,
) -> ApiResult<Response> {
    let s = personal(&app, &auth, sid).await?;
    own(&auth, &s)?;
    sqlx::query("DELETE FROM snippets WHERE id = ?")
        .bind(sid)
        .execute(&app.db)
        .await?;
    Ok(no_content())
}

async fn raw_personal(
    State(app): State<AppState>,
    auth: Auth,
    Path(sid): Path<i64>,
) -> ApiResult<Response> {
    let s = personal(&app, &auth, sid).await?;
    let (name, content) = files(&app, s.id)
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::not_found("File"))?;
    Ok(raw_response(&name, content))
}

async fn file_personal(
    State(app): State<AppState>,
    auth: Auth,
    Path((sid, _r, path)): Path<(i64, String, String)>,
) -> ApiResult<Response> {
    let s = personal(&app, &auth, sid).await?;
    file(&app, &s, &path).await
}

async fn file(app: &App, s: &SnippetRow, path: &str) -> ApiResult<Response> {
    let path = path.strip_suffix("/raw").unwrap_or(path);
    let (name, content) = files(app, s.id)
        .await?
        .into_iter()
        .find(|(p, _)| p == path)
        .ok_or_else(|| ApiError::not_found("File"))?;
    Ok(raw_response(&name, content))
}

// ---- Project ----

/// Snippets of the project the caller may see.
fn project_filter(ctx: &ProjectCtx) -> String {
    let mut f = format!("project_id = {}", ctx.id());
    if ctx.member_level.is_none() && !ctx.user.as_ref().is_some_and(|u| u.is_admin) {
        // Members only, also for a former member's own (as `load_snippet`).
        f.push_str(if ctx.user.is_some() {
            " AND visibility != 'private'"
        } else {
            " AND visibility = 'public'"
        });
    }
    f
}

async fn list_project(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    page(&app, &p, &project_filter(&ctx), Some(&ctx)).await
}

/// Project snippets: Reporters create them, never more visible than the project.
async fn create_project(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let u = ctx.user()?.clone();
    let vis = visibility(&p, "private")?;
    if visibility_rank(&vis) > visibility_rank(&ctx.project.visibility) {
        return Err(ApiError::validation(
            "visibility_level",
            "can not be more permissive than the project",
        ));
    }
    let sid = insert(&app, Some(ctx.id()), &u, &p, &vis).await?;
    Ok(created(
        snippet_json(&app, &load(&app, sid, Some(ctx.id())).await?, Some(&ctx)).await?,
    ))
}

async fn project_snippet(
    app: &App,
    auth: &Auth,
    id: &str,
    sid: i64,
) -> ApiResult<(ProjectCtx, SnippetRow)> {
    let ctx = perm::project_ctx(app, auth, id).await?;
    let s = load(app, sid, Some(ctx.id())).await?;
    let admin = ctx.user.as_ref().is_some_and(|u| u.is_admin);
    if !admin && !project_visible(&s, &ctx) {
        return Err(ApiError::not_found("Snippet"));
    }
    Ok((ctx, s))
}

/// The author (while they may still create snippets there) or a Maintainer edits and deletes a
/// project snippet.
fn may_edit(ctx: &ProjectCtx, s: &SnippetRow) -> ApiResult<()> {
    let u = ctx.user()?;
    if (u.id == s.author_id && ctx.access >= REPORTER) || ctx.access >= MAINTAINER {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

async fn show_project(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let (ctx, s) = project_snippet(&app, &auth, &id, sid).await?;
    Ok(Json(snippet_json(&app, &s, Some(&ctx)).await?))
}

async fn update_project(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let (ctx, s) = project_snippet(&app, &auth, &id, sid).await?;
    may_edit(&ctx, &s)?;
    let vis = visibility(&p, &s.visibility)?;
    if visibility_rank(&vis) > visibility_rank(&ctx.project.visibility) {
        return Err(ApiError::validation(
            "visibility_level",
            "can not be more permissive than the project",
        ));
    }
    change(&app, &s, &p, &vis).await?;
    Ok(Json(
        snippet_json(&app, &load(&app, sid, Some(ctx.id())).await?, Some(&ctx)).await?,
    ))
}

async fn delete_project(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let (ctx, s) = project_snippet(&app, &auth, &id, sid).await?;
    may_edit(&ctx, &s)?;
    sqlx::query("DELETE FROM snippets WHERE id = ?")
        .bind(sid)
        .execute(&app.db)
        .await?;
    Ok(no_content())
}

async fn raw_project(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let (_ctx, s) = project_snippet(&app, &auth, &id, sid).await?;
    let (name, content) = files(&app, s.id)
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::not_found("File"))?;
    Ok(raw_response(&name, content))
}

async fn file_project(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sid, _r, path)): Path<(String, i64, String, String)>,
) -> ApiResult<Response> {
    let (_ctx, s) = project_snippet(&app, &auth, &id, sid).await?;
    file(&app, &s, &path).await
}
