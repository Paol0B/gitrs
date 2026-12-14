//! Shared extras of issues and merge requests: description history (E1.5), clickable task boxes
//! (E1.8) and description templates (E1.10).

use axum::extract::{Path, State};
use axum::http::Uri;
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::auth::Auth;
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::git::repo;
use crate::models::{DEVELOPER, REPORTER};
use crate::params::Params;
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

/// Versions kept per issue / MR.
const MAX_VERSIONS: i64 = 20;

pub fn router() -> Router<AppState> {
    let mut r = Router::new()
        .route("/api/v4/projects/{id}/templates/{kind}", get(templates))
        .route(
            "/api/v4/projects/{id}/templates/{kind}/{name}",
            get(template),
        );
    for kind in ["issues", "merge_requests"] {
        let base = format!("/-/projects/{{id}}/{kind}/{{iid}}");
        r = r
            .route(&format!("{base}/description_versions"), get(versions))
            .route(&format!("{base}/toggle_task"), post(toggle_task));
    }
    r
}

fn kind_of(uri: &Uri) -> &'static str {
    if uri.path().contains("/merge_requests/") {
        "MergeRequest"
    } else {
        "Issue"
    }
}

fn table(kind: &str) -> &'static str {
    if kind == "Issue" {
        "issues"
    } else {
        "merge_requests"
    }
}

/// Stores the description before a change (inside the change's transaction), keeping the last 20.
pub async fn save_version(
    tx: &mut sqlx::SqliteConnection,
    project_id: i64,
    kind: &str,
    target_id: i64,
    author_id: i64,
    old: &str,
    note_id: i64,
) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO description_versions (project_id, target_type, target_id, author_id, note_id, description, created_at) VALUES (?,?,?,?,?,?,?)",
    )
    .bind(project_id)
    .bind(kind)
    .bind(target_id)
    .bind(author_id)
    .bind(note_id)
    .bind(old)
    .bind(db::now())
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM description_versions WHERE target_type = ?1 AND target_id = ?2 AND id NOT IN \
         (SELECT id FROM description_versions WHERE target_type = ?1 AND target_id = ?2 ORDER BY id DESC LIMIT ?3)",
    )
    .bind(kind)
    .bind(target_id)
    .bind(MAX_VERSIONS)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct VersionRow {
    id: i64,
    author_id: Option<i64>,
    note_id: Option<i64>,
    description: String,
    created_at: String,
}

/// `GET /-/projects/:id/{issues,merge_requests}/:iid/description_versions`: newest first, each with
/// the unified diff from that version to the next one (or to the current description).
async fn versions(
    State(app): State<AppState>,
    auth: Auth,
    uri: Uri,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let kind = kind_of(&uri);
    let (_ctx, nid) = super::notes::target(&app, &auth, &id, iid, kind).await?;
    let current: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT description FROM {} WHERE id = ?",
        table(kind)
    )))
    .bind(nid)
    .fetch_one(&app.db)
    .await?;
    let rows: Vec<VersionRow> = sqlx::query_as(
        "SELECT id, author_id, note_id, description, created_at FROM description_versions WHERE target_type = ? AND target_id = ? ORDER BY id DESC",
    )
    .bind(kind)
    .bind(nid)
    .fetch_all(&app.db)
    .await?;
    let users = entities::users_by_ids(
        &app,
        &rows.iter().filter_map(|r| r.author_id).collect::<Vec<_>>(),
    )
    .await?;
    let mut next = current;
    let mut out = vec![];
    for r in &rows {
        let (diff, _, _) = repo::unified(&with_newline(&r.description), &with_newline(&next));
        out.push(json!({
            "id": r.id, "note_id": r.note_id, "created_at": r.created_at, "description": r.description,
            "author": entities::user_opt(&app, r.author_id.and_then(|a| users.get(&a))), "diff": diff,
        }));
        next = r.description.clone();
    }
    Ok(Json(Value::Array(out)))
}

fn with_newline(s: &str) -> String {
    if s.ends_with('\n') || s.is_empty() {
        s.to_string()
    } else {
        format!("{s}\n")
    }
}

/// Who may edit an issue / MR description: its author, Reporter+ (issues) or Developer+ (MRs).
pub fn can_edit(ctx: &ProjectCtx, kind: &str, author_id: i64) -> bool {
    let level = if kind == "Issue" { REPORTER } else { DEVELOPER };
    ctx.access >= level || ctx.user.as_ref().is_some_and(|u| u.id == author_id)
}

/// `POST /-/projects/:id/{issues,merge_requests}/:iid/toggle_task` with `index`, `checked` and an
/// optional `note_id`: sets the `index`-th box of the description (or comment) on the server, so
/// two concurrent clicks never overwrite each other's text.
async fn toggle_task(
    State(app): State<AppState>,
    auth: Auth,
    uri: Uri,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    let kind = kind_of(&uri);
    let (ctx, nid) = super::notes::target(&app, &auth, &id, iid, kind).await?;
    ctx.require_participate()?;
    let user = ctx.user()?.clone();
    let index = p
        .i64("index")?
        .filter(|i| *i >= 0)
        .ok_or_else(|| ApiError::param("index is missing"))? as usize;
    let checked = p
        .bool("checked")?
        .ok_or_else(|| ApiError::param("checked is missing"))?;
    let now = db::now();
    if let Some(note_id) = p.i64("note_id")? {
        let (author, body): (i64, String) = sqlx::query_as(
            "SELECT author_id, body FROM notes WHERE id = ? AND noteable_type = ? AND noteable_id = ? AND system = 0",
        )
        .bind(note_id)
        .bind(kind)
        .bind(nid)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Note"))?;
        if author != user.id {
            return Err(ApiError::forbidden());
        }
        let (text, _) = crate::markdown::set_task(&body, index, checked)
            .ok_or_else(|| ApiError::not_found("Task"))?;
        sqlx::query("UPDATE notes SET body = ?, updated_at = ? WHERE id = ?")
            .bind(&text)
            .bind(&now)
            .bind(note_id)
            .execute(&app.db)
            .await?;
        return Ok(super::created(json!({"id": note_id, "body": text})));
    }
    let (author, desc): (i64, String) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT author_id, description FROM {} WHERE id = ?",
        table(kind)
    )))
    .bind(nid)
    .fetch_one(&app.db)
    .await?;
    if !can_edit(&ctx, kind, author) {
        return Err(ApiError::forbidden());
    }
    let (text, label) = crate::markdown::set_task(&desc, index, checked)
        .ok_or_else(|| ApiError::not_found("Task"))?;
    if text != desc {
        let mut tx = app.db.begin().await?;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {} SET description = ?, updated_at = ? WHERE id = ?",
            table(kind)
        )))
        .bind(&text)
        .bind(&now)
        .bind(nid)
        .execute(&mut *tx)
        .await?;
        let note = super::notes::system_note_tx(
            &mut tx,
            ctx.id(),
            kind,
            nid,
            user.id,
            &format!(
                "marked the checklist item **{}** as {}",
                label.replace('*', "\\*"),
                if checked { "completed" } else { "incomplete" }
            ),
        )
        .await?;
        // The toggle changes the description: keep the history exact.
        save_version(&mut tx, ctx.id(), kind, nid, user.id, &desc, note).await?;
        tx.commit().await?;
    }
    let v = if kind == "Issue" {
        super::issues::issue_json(&app, &ctx, iid).await?
    } else {
        super::mrs::mr_json(&app, &ctx, iid, false).await?
    };
    Ok(super::created(v))
}

/// Description templates: `.md` files in `.gitlab/{issue,merge_request}_templates/` of the default
/// branch. Whoever opens issues uses the issue templates, so Guests read those too; merge request
/// templates need code access, like merge requests.
async fn template_files(
    app: &App,
    ctx: &ProjectCtx,
    kind: &str,
) -> ApiResult<Vec<(String, String)>> {
    let dir = match kind {
        "issues" => ".gitlab/issue_templates",
        "merge_requests" => {
            ctx.require_code()?;
            ".gitlab/merge_request_templates"
        }
        _ => return Err(ApiError::param("type does not have a valid value")),
    };
    let Some(head) = super::repository::default_head(app, ctx).await else {
        return Ok(vec![]);
    };
    let entries = app
        .repos
        .with(app.cfg.repo_path(ctx.id()), move |r| {
            repo::tree(r, head, dir, false)
        })
        .await?
        .unwrap_or_default();
    Ok(entries
        .into_iter()
        .filter(|e| e.kind == "blob")
        .filter_map(|e| Some((e.name.strip_suffix(".md")?.to_string(), e.id)))
        .collect())
}

async fn templates(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, kind)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let files = template_files(&app, &ctx, &kind).await?;
    Ok(Json(Value::Array(
        files
            .iter()
            .map(|(n, _)| json!({"key": n, "name": n}))
            .collect(),
    )))
}

async fn template(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, kind, name)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let files = template_files(&app, &ctx, &kind).await?;
    let (name, blob) = files
        .into_iter()
        .find(|(n, _)| *n == name)
        .ok_or_else(|| ApiError::not_found("Template"))?;
    let oid = gix::ObjectId::from_hex(blob.as_bytes()).map_err(ApiError::internal)?;
    let data = app
        .repos
        .with(app.cfg.repo_path(ctx.id()), move |r| {
            repo::read_blob(r, oid)
        })
        .await?;
    Ok(Json(
        json!({"name": name, "content": String::from_utf8_lossy(&data)}),
    ))
}
