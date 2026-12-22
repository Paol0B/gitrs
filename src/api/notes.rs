//! Notes (comments) on issues and merge requests, MR discussions, system notes.

use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::created;
use crate::auth::Auth;
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::models::{MAINTAINER, User};
use crate::params::{Params, paginated};
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    let i = "/api/v4/projects/{id}/issues/{iid}";
    let m = "/api/v4/projects/{id}/merge_requests/{iid}";
    Router::new()
        .route(&format!("{i}/notes"), get(issue_notes).post(issue_add))
        .route(
            &format!("{i}/notes/{{note_id}}"),
            get(issue_get).put(issue_edit).delete(issue_delete),
        )
        .route(&format!("{m}/notes"), get(mr_notes).post(mr_add))
        .route(
            &format!("{m}/notes/{{note_id}}"),
            get(mr_get).put(mr_edit).delete(mr_delete),
        )
        .route(
            &format!("{m}/discussions"),
            get(mr_discussions).post(mr_new_discussion),
        )
        .route(&format!("{m}/discussions/{{did}}"), put(mr_resolve))
        .route(&format!("{m}/discussions/{{did}}/notes"), post(mr_reply))
        .route(
            &format!("{i}/discussions"),
            get(issue_discussions).post(issue_new_discussion),
        )
        .route(&format!("{i}/discussions/{{did}}/notes"), post(issue_reply))
}

#[derive(sqlx::FromRow, Clone)]
pub struct NoteRow {
    pub id: i64,
    pub project_id: i64,
    pub discussion_id: String,
    pub noteable_type: String,
    pub noteable_id: Option<i64>,
    pub commit_sha: Option<String>,
    pub author_id: i64,
    pub body: String,
    pub system: bool,
    pub position: Option<String>,
    pub resolvable: bool,
    pub resolved: bool,
    pub resolved_by_id: Option<i64>,
    pub resolved_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

fn new_discussion_id() -> String {
    hex::encode(crate::crypto::random_bytes::<20>())
}

/// Inserts a note, creating its discussion when `discussion` is None. Returns the note id.
#[allow(clippy::too_many_arguments)]
pub async fn insert_note(
    app: &App,
    project_id: i64,
    noteable_type: &str,
    noteable_id: Option<i64>,
    commit_sha: Option<&str>,
    author_id: i64,
    body: &str,
    position: Option<Value>,
    discussion: Option<(&str, bool)>,
    system: bool,
) -> ApiResult<i64> {
    let mut tx = app.db.begin().await?;
    let id = insert_note_tx(
        &mut tx,
        project_id,
        noteable_type,
        noteable_id,
        commit_sha,
        author_id,
        body,
        position,
        discussion,
        system,
    )
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// `insert_note` inside the caller's transaction.
#[allow(clippy::too_many_arguments)]
pub async fn insert_note_tx(
    tx: &mut sqlx::SqliteConnection,
    project_id: i64,
    noteable_type: &str,
    noteable_id: Option<i64>,
    commit_sha: Option<&str>,
    author_id: i64,
    body: &str,
    position: Option<Value>,
    discussion: Option<(&str, bool)>,
    system: bool,
) -> ApiResult<i64> {
    let now = db::now();
    let (did, resolvable) = match discussion {
        Some((d, r)) => (d.to_string(), r),
        None => {
            let d = new_discussion_id();
            sqlx::query("INSERT INTO discussions (id, project_id, noteable_type, noteable_id, commit_sha, individual_note, created_at) VALUES (?,?,?,?,?,1,?)")
                .bind(&d)
                .bind(project_id)
                .bind(noteable_type)
                .bind(noteable_id)
                .bind(commit_sha)
                .bind(&now)
                .execute(&mut *tx)
                .await?;
            (d, false)
        }
    };
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO notes (project_id, discussion_id, noteable_type, noteable_id, commit_sha, author_id, body, system, position, resolvable, created_at, updated_at) \
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(project_id)
    .bind(&did)
    .bind(noteable_type)
    .bind(noteable_id)
    .bind(commit_sha)
    .bind(author_id)
    .bind(body)
    .bind(system)
    .bind(position.map(|p| p.to_string()))
    .bind(resolvable)
    .bind(&now)
    .bind(&now)
    .fetch_one(&mut *tx)
    .await?;
    let table = match noteable_type {
        "Issue" => Some("issues"),
        "MergeRequest" => Some("merge_requests"),
        _ => None,
    };
    if let (Some(t), Some(nid), false) = (table, noteable_id, system) {
        sqlx::query(sqlx::AssertSqlSafe(&*format!(
            "UPDATE {t} SET updated_at = ? WHERE id = ?"
        )))
        .bind(&now)
        .bind(nid)
        .execute(&mut *tx)
        .await?;
    }
    Ok(id)
}

pub async fn system_note_tx(
    tx: &mut sqlx::SqliteConnection,
    project_id: i64,
    noteable_type: &str,
    noteable_id: i64,
    author_id: i64,
    body: &str,
) -> ApiResult<i64> {
    insert_note_tx(
        tx,
        project_id,
        noteable_type,
        Some(noteable_id),
        None,
        author_id,
        body,
        None,
        None,
        true,
    )
    .await
}

pub async fn system_note(
    app: &App,
    project_id: i64,
    noteable_type: &str,
    noteable_id: i64,
    author_id: i64,
    body: &str,
) -> ApiResult<i64> {
    insert_note(
        app,
        project_id,
        noteable_type,
        Some(noteable_id),
        None,
        author_id,
        body,
        None,
        None,
        true,
    )
    .await
}

pub fn note_entity(
    app: &App,
    n: &NoteRow,
    users: &std::collections::HashMap<i64, User>,
    noteable_iid: Option<i64>,
    individual: bool,
) -> Value {
    let position: Value = n
        .position
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let kind = if !position.is_null() && n.noteable_type == "MergeRequest" {
        json!("DiffNote")
    } else if !individual {
        json!("DiscussionNote")
    } else {
        Value::Null
    };
    json!({
        "id": n.id, "type": kind, "body": n.body, "author": entities::user_opt(app, users.get(&n.author_id)),
        "created_at": n.created_at, "updated_at": n.updated_at, "system": n.system, "noteable_id": n.noteable_id,
        "noteable_type": n.noteable_type, "project_id": n.project_id, "commit_id": n.commit_sha, "position": position,
        "resolvable": n.resolvable, "resolved": n.resolved, "resolved_by": entities::user_opt(app, n.resolved_by_id.and_then(|u| users.get(&u))),
        "resolved_at": n.resolved_at, "suggestions": [], "confidential": false, "internal": false, "imported": false,
        "imported_from": "none", "noteable_iid": noteable_iid, "commands_changes": {},
    })
}

/// Target of a notes route: (ctx, noteable type, noteable id, iid).
pub(super) async fn target(
    app: &App,
    auth: &Auth,
    id: &str,
    iid: i64,
    kind: &str,
) -> ApiResult<(ProjectCtx, i64)> {
    let ctx = perm::project_ctx(app, auth, id).await?;
    let table = if kind == "Issue" {
        "issues"
    } else {
        "merge_requests"
    };
    let nid: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(&*format!(
        "SELECT id FROM {table} WHERE project_id = ? AND iid = ?"
    )))
    .bind(ctx.id())
    .bind(iid)
    .fetch_optional(&app.db)
    .await?;
    let nid = nid.ok_or_else(|| {
        ApiError::not_found(if kind == "Issue" {
            "Issue"
        } else {
            "Merge Request"
        })
    })?;
    if kind == "MergeRequest" {
        ctx.require_code()?;
    }
    Ok((ctx, nid))
}

async fn individual(app: &App, did: &str) -> ApiResult<bool> {
    Ok(
        sqlx::query_scalar::<_, bool>("SELECT individual_note FROM discussions WHERE id = ?")
            .bind(did)
            .fetch_optional(&app.db)
            .await?
            .unwrap_or(true),
    )
}

async fn list_notes(
    app: &App,
    auth: &Auth,
    id: &str,
    iid: i64,
    kind: &str,
    p: &Params,
) -> ApiResult<Response> {
    let (_ctx, nid) = target(app, auth, id, iid, kind).await?;
    let page = p.page()?;
    let (col, dir) = p.order(
        &[("created_at", "created_at"), ("updated_at", "updated_at")],
        "created_at",
    )?;
    let rows: Vec<NoteRow> = sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
        "SELECT * FROM notes WHERE noteable_type = ? AND noteable_id = ? ORDER BY {col} {dir}, id {dir} LIMIT ? OFFSET ?"
    )))
    .bind(kind)
    .bind(nid)
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let (total,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM notes WHERE noteable_type = ? AND noteable_id = ?")
            .bind(kind)
            .bind(nid)
            .fetch_one(&app.db)
            .await?;
    let users = entities::users_by_ids(
        app,
        &rows
            .iter()
            .flat_map(|r| [Some(r.author_id), r.resolved_by_id])
            .flatten()
            .collect::<Vec<_>>(),
    )
    .await?;
    let mut items = vec![];
    for n in &rows {
        items.push(note_entity(
            app,
            n,
            &users,
            Some(iid),
            individual(app, &n.discussion_id).await?,
        ));
    }
    super::review::attach(app, &mut items).await?;
    Ok(paginated(
        &app.cfg.external_url,
        p,
        page,
        items,
        Some(total),
    ))
}

async fn load_note(app: &App, nid: i64, kind: &str, note_id: i64) -> ApiResult<NoteRow> {
    sqlx::query_as("SELECT * FROM notes WHERE id = ? AND noteable_type = ? AND noteable_id = ?")
        .bind(note_id)
        .bind(kind)
        .bind(nid)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Note"))
}

async fn note_json(app: &App, n: &NoteRow, iid: i64) -> ApiResult<Value> {
    let users = entities::users_by_ids(
        app,
        &[Some(n.author_id), n.resolved_by_id]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>(),
    )
    .await?;
    let mut v = note_entity(
        app,
        n,
        &users,
        Some(iid),
        individual(app, &n.discussion_id).await?,
    );
    super::review::attach(app, std::slice::from_mut(&mut v)).await?;
    Ok(v)
}

/// Quick actions of a comment: (text left, commands), as the comment's author (E1.9).
async fn quick_split(
    app: &App,
    ctx: &ProjectCtx,
    kind: &str,
    nid: i64,
    body: &str,
) -> ApiResult<(String, Vec<(String, String)>)> {
    let table = if kind == "Issue" {
        "issues"
    } else {
        "merge_requests"
    };
    let author: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT author_id FROM {table} WHERE id = ?"
    )))
    .bind(nid)
    .fetch_one(&app.db)
    .await?;
    Ok(super::quick::extract(body, kind, ctx, author))
}

/// A comment made only of commands: no note, `202` with what the commands did (GitLab behaviour).
fn commands_only(changes: Value, summary: Vec<String>) -> Response {
    (
        axum::http::StatusCode::ACCEPTED,
        Json(json!({"commands_changes": changes, "summary": summary})),
    )
        .into_response()
}

pub(super) async fn locked(app: &App, kind: &str, nid: i64) -> ApiResult<bool> {
    let table = if kind == "Issue" {
        "issues"
    } else {
        "merge_requests"
    };
    Ok(sqlx::query_scalar::<_, bool>(sqlx::AssertSqlSafe(&*format!(
        "SELECT discussion_locked FROM {table} WHERE id = ?"
    )))
    .bind(nid)
    .fetch_one(&app.db)
    .await?)
}

/// After a user comment: todos for mentions, webhook.
async fn after_comment(
    app: &App,
    ctx: &ProjectCtx,
    kind: &str,
    nid: i64,
    note_id: i64,
    user: &User,
    body: &str,
) -> ApiResult<()> {
    super::resolve_todos(app, user.id, kind, nid).await?;
    super::mention_todos(
        app,
        &ctx.project,
        user.id,
        kind,
        nid,
        "",
        body,
        Some(note_id),
    )
    .await?;
    if kind == "MergeRequest" {
        super::review::save(app, ctx.id(), note_id).await?;
    }
    crate::webhooks::note_event(app, &ctx.project, note_id, user).await
}

async fn add_note(
    app: &AppState,
    auth: &Auth,
    id: &str,
    iid: i64,
    kind: &str,
    p: &Params,
) -> ApiResult<Response> {
    let (ctx, nid) = target(app, auth, id, iid, kind).await?;
    ctx.require_participate()?;
    let user = ctx.user()?.clone();
    if locked(app, kind, nid).await? && !ctx.is_reporter() {
        return Err(ApiError::forbidden_msg("This discussion is locked"));
    }
    if p.flag("internal")? || p.flag("confidential")? {
        return Err(ApiError::bad_request(
            "internal notes are not supported by gitrs",
        ));
    }
    let (body, cmds) = quick_split(app, &ctx, kind, nid, &p.req("body")?).await?;
    if !cmds.is_empty() && body.trim().is_empty() {
        let (changes, summary) = super::quick::apply(
            app,
            auth,
            &ctx,
            kind,
            iid,
            &cmds,
            p.str("merge_request_diff_head_sha").as_deref(),
        )
        .await?;
        return Ok(commands_only(changes, summary));
    }
    let note_id = insert_note(
        app,
        ctx.id(),
        kind,
        Some(nid),
        None,
        user.id,
        &body,
        None,
        None,
        false,
    )
    .await?;
    after_comment(app, &ctx, kind, nid, note_id, &user, &body).await?;
    let n = load_note(app, nid, kind, note_id).await?;
    let mut v = note_json(app, &n, iid).await?;
    if !cmds.is_empty() {
        v["commands_changes"] = super::quick::apply(
            app,
            auth,
            &ctx,
            kind,
            iid,
            &cmds,
            p.str("merge_request_diff_head_sha").as_deref(),
        )
        .await?
        .0;
    }
    Ok(created(v))
}

async fn get_note(
    app: &App,
    auth: &Auth,
    id: &str,
    iid: i64,
    kind: &str,
    note_id: i64,
) -> ApiResult<Json<Value>> {
    let (_ctx, nid) = target(app, auth, id, iid, kind).await?;
    let n = load_note(app, nid, kind, note_id).await?;
    Ok(Json(note_json(app, &n, iid).await?))
}

async fn edit_note(
    app: &App,
    auth: &Auth,
    id: &str,
    iid: i64,
    kind: &str,
    note_id: i64,
    p: &Params,
) -> ApiResult<Json<Value>> {
    let (ctx, nid) = target(app, auth, id, iid, kind).await?;
    ctx.require_participate()?;
    let user = ctx.user()?.clone();
    let n = load_note(app, nid, kind, note_id).await?;
    if n.system || n.author_id != user.id {
        return Err(ApiError::forbidden());
    }
    if p.has("body") && locked(app, kind, nid).await? && !ctx.is_reporter() {
        return Err(ApiError::forbidden_msg("This discussion is locked"));
    }
    if let Some(body) = p.str("body") {
        if body.trim().is_empty() {
            return Err(ApiError::param("body is empty"));
        }
        sqlx::query("UPDATE notes SET body = ?, updated_at = ? WHERE id = ?")
            .bind(&body)
            .bind(db::now())
            .bind(n.id)
            .execute(&app.db)
            .await?;
        // Editing a comment notifies only the users it newly mentions (C04).
        super::mention_todos(
            app,
            &ctx.project,
            user.id,
            kind,
            nid,
            &n.body,
            &body,
            Some(n.id),
        )
        .await?;
    }
    if let Some(r) = p.bool("resolved")? {
        set_resolved(app, &ctx, &n.discussion_id, r, &user).await?;
    }
    let n = load_note(app, nid, kind, note_id).await?;
    Ok(Json(note_json(app, &n, iid).await?))
}

async fn delete_note(
    app: &App,
    auth: &Auth,
    id: &str,
    iid: i64,
    kind: &str,
    note_id: i64,
) -> ApiResult<Response> {
    let (ctx, nid) = target(app, auth, id, iid, kind).await?;
    ctx.require_participate()?;
    let user = ctx.user()?.clone();
    let n = load_note(app, nid, kind, note_id).await?;
    if n.system || (n.author_id != user.id && ctx.access < MAINTAINER) {
        return Err(ApiError::forbidden());
    }
    sqlx::query("DELETE FROM notes WHERE id = ?")
        .bind(n.id)
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM discussions WHERE id = ? AND NOT EXISTS (SELECT 1 FROM notes WHERE discussion_id = ?)")
        .bind(&n.discussion_id)
        .bind(&n.discussion_id)
        .execute(&app.db)
        .await?;
    Ok(super::no_content())
}

async fn issue_notes(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    list_notes(&app, &auth, &id, iid, "Issue", &p).await
}
async fn issue_add(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    add_note(&app, &auth, &id, iid, "Issue", &p).await
}
async fn issue_get(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid, n)): Path<(String, i64, i64)>,
) -> ApiResult<Json<Value>> {
    get_note(&app, &auth, &id, iid, "Issue", n).await
}
async fn issue_edit(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid, n)): Path<(String, i64, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    edit_note(&app, &auth, &id, iid, "Issue", n, &p).await
}
async fn issue_delete(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid, n)): Path<(String, i64, i64)>,
) -> ApiResult<Response> {
    delete_note(&app, &auth, &id, iid, "Issue", n).await
}
async fn mr_notes(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    list_notes(&app, &auth, &id, iid, "MergeRequest", &p).await
}
async fn mr_add(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    add_note(&app, &auth, &id, iid, "MergeRequest", &p).await
}
async fn mr_get(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid, n)): Path<(String, i64, i64)>,
) -> ApiResult<Json<Value>> {
    get_note(&app, &auth, &id, iid, "MergeRequest", n).await
}
async fn mr_edit(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid, n)): Path<(String, i64, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    edit_note(&app, &auth, &id, iid, "MergeRequest", n, &p).await
}
async fn mr_delete(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid, n)): Path<(String, i64, i64)>,
) -> ApiResult<Response> {
    delete_note(&app, &auth, &id, iid, "MergeRequest", n).await
}

// ---- MR discussions ----

pub async fn discussion_json(app: &App, did: &str, iid: i64) -> ApiResult<Value> {
    let notes: Vec<NoteRow> =
        sqlx::query_as("SELECT * FROM notes WHERE discussion_id = ? ORDER BY id")
            .bind(did)
            .fetch_all(&app.db)
            .await?;
    let ind = individual(app, did).await?;
    let users = entities::users_by_ids(
        app,
        &notes
            .iter()
            .flat_map(|r| [Some(r.author_id), r.resolved_by_id])
            .flatten()
            .collect::<Vec<_>>(),
    )
    .await?;
    let resolvable = notes.iter().any(|n| n.resolvable);
    let resolved = resolvable && notes.iter().filter(|n| n.resolvable).all(|n| n.resolved);
    let mut list: Vec<Value> = notes
        .iter()
        .map(|n| note_entity(app, n, &users, Some(iid), ind))
        .collect();
    super::review::attach(app, &mut list).await?;
    Ok(json!({
        "id": did, "individual_note": ind, "resolvable": resolvable, "resolved": resolved, "notes": list,
    }))
}

async fn mr_discussions(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    list_discussions(&app, &auth, &id, iid, "MergeRequest", &p).await
}

async fn issue_discussions(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    list_discussions(&app, &auth, &id, iid, "Issue", &p).await
}

async fn list_discussions(
    app: &App,
    auth: &Auth,
    id: &str,
    iid: i64,
    kind: &str,
    p: &Params,
) -> ApiResult<Response> {
    let (_ctx, nid) = target(app, auth, id, iid, kind).await?;
    let page = p.page()?;
    // gitrs extension: `unresolved_only` keeps discussions with an unresolved resolvable note.
    let only = if p.flag("unresolved_only")? {
        " AND EXISTS (SELECT 1 FROM notes n WHERE n.discussion_id = d.id AND n.resolvable = 1 AND n.resolved = 0)"
    } else {
        ""
    };
    let ids: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT d.id FROM discussions d WHERE d.noteable_type = ? AND d.noteable_id = ?{only} ORDER BY d.created_at, d.rowid LIMIT ? OFFSET ?",
    )))
    .bind(kind)
    .bind(nid)
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let (total,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM discussions d WHERE d.noteable_type = ? AND d.noteable_id = ?{only}",
    )))
    .bind(kind)
    .bind(nid)
    .fetch_one(&app.db)
    .await?;
    let mut items = vec![];
    for d in &ids {
        items.push(discussion_json(app, d, iid).await?);
    }
    Ok(paginated(
        &app.cfg.external_url,
        p,
        page,
        items,
        Some(total),
    ))
}

/// Validates a GitLab diff `position` against the MR's current diff refs.
async fn validate_position(
    app: &App,
    ctx: &ProjectCtx,
    mr_id: i64,
    pos: &Value,
) -> ApiResult<Value> {
    if pos["position_type"].as_str().unwrap_or("text") != "text" {
        return Err(ApiError::bad_request(
            "only text positions are supported by gitrs",
        ));
    }
    let refs = super::mrs::diff_refs(app, ctx, mr_id).await?;
    for k in ["base_sha", "start_sha", "head_sha"] {
        if pos[k].as_str().is_none() {
            return Err(ApiError::param(format!("position[{k}] is missing")));
        }
    }
    if pos["head_sha"] != refs["head_sha"] {
        return Err(ApiError::bad_request(
            "Note position is outdated: head_sha does not match the merge request",
        ));
    }
    let new_line = pos["new_line"]
        .as_i64()
        .or_else(|| pos["new_line"].as_str().and_then(|s| s.parse().ok()));
    let old_line = pos["old_line"]
        .as_i64()
        .or_else(|| pos["old_line"].as_str().and_then(|s| s.parse().ok()));
    if new_line.is_none() && old_line.is_none() {
        return Err(ApiError::param(
            "position[new_line] or position[old_line] is required",
        ));
    }
    let new_path = pos["new_path"]
        .as_str()
        .or(pos["old_path"].as_str())
        .ok_or_else(|| ApiError::param("position[new_path] is missing"))?;
    let old_path = pos["old_path"].as_str().unwrap_or(new_path);
    Ok(json!({
        "base_sha": pos["base_sha"], "start_sha": pos["start_sha"], "head_sha": pos["head_sha"], "old_path": old_path,
        "new_path": new_path, "position_type": "text", "old_line": old_line, "new_line": new_line,
        "line_range": pos.get("line_range").cloned().unwrap_or(Value::Null),
    }))
}

async fn mr_new_discussion(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    new_discussion(&app, &auth, &id, iid, "MergeRequest", &p).await
}

async fn issue_new_discussion(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    new_discussion(&app, &auth, &id, iid, "Issue", &p).await
}

/// A threaded discussion. Issue threads are not resolvable; MR threads are.
async fn new_discussion(
    app: &AppState,
    auth: &Auth,
    id: &str,
    iid: i64,
    kind: &str,
    p: &Params,
) -> ApiResult<Response> {
    let (ctx, nid) = target(app, auth, id, iid, kind).await?;
    ctx.require_participate()?;
    let user = ctx.user()?.clone();
    if locked(app, kind, nid).await? && !ctx.is_reporter() {
        return Err(ApiError::forbidden_msg("This discussion is locked"));
    }
    let (body, cmds) = quick_split(app, &ctx, kind, nid, &p.req("body")?).await?;
    if !cmds.is_empty() && body.trim().is_empty() {
        let (changes, summary) = super::quick::apply(
            app,
            auth,
            &ctx,
            kind,
            iid,
            &cmds,
            p.str("merge_request_diff_head_sha").as_deref(),
        )
        .await?;
        return Ok(commands_only(changes, summary));
    }
    if p.has("commit_id") {
        return Err(ApiError::bad_request(
            "commit discussions on merge requests are not supported by gitrs",
        ));
    }
    let position = match p.value("position") {
        Some(_) if kind == "Issue" => {
            return Err(ApiError::bad_request("issue discussions have no position"));
        }
        Some(pos) => Some(validate_position(app, &ctx, nid, pos).await?),
        None => None,
    };
    let did = new_discussion_id();
    let now = db::now();
    sqlx::query("INSERT INTO discussions (id, project_id, noteable_type, noteable_id, individual_note, created_at) VALUES (?,?,?,?,0,?)")
        .bind(&did)
        .bind(ctx.id())
        .bind(kind)
        .bind(nid)
        .bind(&now)
        .execute(&app.db)
        .await?;
    let note_id = insert_note(
        app,
        ctx.id(),
        kind,
        Some(nid),
        None,
        user.id,
        &body,
        position,
        Some((&did, kind == "MergeRequest")),
        false,
    )
    .await?;
    after_comment(app, &ctx, kind, nid, note_id, &user, &body).await?;
    if !cmds.is_empty() {
        super::quick::apply(
            app,
            auth,
            &ctx,
            kind,
            iid,
            &cmds,
            p.str("merge_request_diff_head_sha").as_deref(),
        )
        .await?;
    }
    Ok(created(discussion_json(app, &did, iid).await?))
}

async fn discussion_of(app: &App, kind: &str, nid: i64, did: &str) -> ApiResult<()> {
    let ok: Option<(String,)> = sqlx::query_as(
        "SELECT id FROM discussions WHERE id = ? AND noteable_type = ? AND noteable_id = ?",
    )
    .bind(did)
    .bind(kind)
    .bind(nid)
    .fetch_optional(&app.db)
    .await?;
    ok.map(|_| ())
        .ok_or_else(|| ApiError::not_found("Discussion"))
}

async fn set_resolved(
    app: &App,
    ctx: &ProjectCtx,
    did: &str,
    resolved: bool,
    user: &User,
) -> ApiResult<()> {
    let author: Option<i64> = sqlx::query_scalar(
        "SELECT author_id FROM notes WHERE discussion_id = ? ORDER BY id LIMIT 1",
    )
    .bind(did)
    .fetch_optional(&app.db)
    .await?;
    // Developers, the discussion author and the MR author may resolve.
    if ctx.access < crate::models::DEVELOPER && author != Some(user.id) {
        return Err(ApiError::forbidden());
    }
    let now = db::now();
    sqlx::query("UPDATE notes SET resolved = ?, resolved_by_id = ?, resolved_at = ? WHERE discussion_id = ? AND resolvable = 1")
        .bind(resolved)
        .bind(resolved.then_some(user.id))
        .bind(resolved.then_some(now))
        .bind(did)
        .execute(&app.db)
        .await?;
    Ok(())
}

async fn mr_resolve(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid, did)): Path<(String, i64, String)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let (ctx, nid) = target(&app, &auth, &id, iid, "MergeRequest").await?;
    let user = ctx.user()?.clone();
    discussion_of(&app, "MergeRequest", nid, &did).await?;
    let resolved = p
        .bool("resolved")?
        .ok_or_else(|| ApiError::param("resolved is missing"))?;
    set_resolved(&app, &ctx, &did, resolved, &user).await?;
    Ok(Json(discussion_json(&app, &did, iid).await?))
}

async fn mr_reply(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid, did)): Path<(String, i64, String)>,
    p: Params,
) -> ApiResult<Response> {
    reply(&app, &auth, &id, iid, "MergeRequest", &did, &p).await
}

async fn issue_reply(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid, did)): Path<(String, i64, String)>,
    p: Params,
) -> ApiResult<Response> {
    reply(&app, &auth, &id, iid, "Issue", &did, &p).await
}

async fn reply(
    app: &AppState,
    auth: &Auth,
    id: &str,
    iid: i64,
    kind: &str,
    did: &str,
    p: &Params,
) -> ApiResult<Response> {
    let (ctx, nid) = target(app, auth, id, iid, kind).await?;
    ctx.require_participate()?;
    let user = ctx.user()?.clone();
    discussion_of(app, kind, nid, did).await?;
    let did = did.to_string();
    if locked(app, kind, nid).await? && !ctx.is_reporter() {
        return Err(ApiError::forbidden_msg("This discussion is locked"));
    }
    let (body, cmds) = quick_split(app, &ctx, kind, nid, &p.req("body")?).await?;
    if !cmds.is_empty() && body.trim().is_empty() {
        let (changes, summary) = super::quick::apply(
            app,
            auth,
            &ctx,
            kind,
            iid,
            &cmds,
            p.str("merge_request_diff_head_sha").as_deref(),
        )
        .await?;
        return Ok(commands_only(changes, summary));
    }
    let first: NoteRow =
        sqlx::query_as("SELECT * FROM notes WHERE discussion_id = ? ORDER BY id LIMIT 1")
            .bind(&did)
            .fetch_one(&app.db)
            .await?;
    if first.system {
        return Err(ApiError::bad_request("system notes cannot be replied to"));
    }
    // Replying to an individual note turns it into a discussion (GitLab behaviour).
    sqlx::query("UPDATE discussions SET individual_note = 0 WHERE id = ?")
        .bind(&did)
        .execute(&app.db)
        .await?;
    sqlx::query("UPDATE notes SET resolvable = ?2 WHERE discussion_id = ?1")
        .bind(&did)
        .bind(kind == "MergeRequest")
        .execute(&app.db)
        .await?;
    let position = first
        .position
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    let note_id = insert_note(
        app,
        ctx.id(),
        kind,
        Some(nid),
        None,
        user.id,
        &body,
        position,
        Some((&did, kind == "MergeRequest")),
        false,
    )
    .await?;
    if let Some(r) = p.bool("resolved")?.filter(|_| kind == "MergeRequest") {
        set_resolved(app, &ctx, &did, r, &user).await?;
    }
    after_comment(app, &ctx, kind, nid, note_id, &user, &body).await?;
    let n = load_note(app, nid, kind, note_id).await?;
    let mut v = note_json(app, &n, iid).await?;
    if !cmds.is_empty() {
        v["commands_changes"] = super::quick::apply(
            app,
            auth,
            &ctx,
            kind,
            iid,
            &cmds,
            p.str("merge_request_diff_head_sha").as_deref(),
        )
        .await?
        .0;
    }
    Ok(created(v))
}
