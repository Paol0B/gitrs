//! Merge request reviews (SPEC-EVOLUTIVA E3.1, E3.2): suggestions, draft notes, review
//! submission with an outcome, reviewer states.

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::mrs::{MrRow, load};
use super::quick::call_as;
use crate::auth::Auth;
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::git::repo;
use crate::params::Params;
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    let m = "/api/v4/projects/{id}/merge_requests/{iid}";
    Router::new()
        .route("/api/v4/suggestions/{sid}/apply", put(apply_one))
        .route("/api/v4/suggestions/batch_apply", put(apply_batch))
        .route(
            &format!("{m}/draft_notes"),
            get(list_drafts).post(create_draft),
        )
        .route(&format!("{m}/draft_notes/bulk_publish"), post(bulk_publish))
        .route(
            &format!("{m}/draft_notes/{{did}}"),
            get(get_draft).put(update_draft).delete(delete_draft),
        )
        .route(
            &format!("{m}/draft_notes/{{did}}/publish"),
            put(publish_one),
        )
        .route(&format!("{m}/reviewers"), get(reviewers))
        .route(
            "/-/projects/{id}/merge_requests/{iid}/review",
            post(submit_review),
        )
        .route(
            "/-/projects/{id}/merge_requests/{iid}/reviewers/{uid}/rerequest",
            post(rerequest),
        )
}

// ---- Suggestions (E3.1) ----

/// ```` ```suggestion:-N+M ```` blocks of a comment: (lines above, lines below, new content).
pub fn parse(body: &str) -> Vec<(i64, i64, String)> {
    let mut out = vec![];
    let mut cur: Option<(i64, i64, String)> = None;
    for line in body.split_inclusive('\n') {
        let t = line.trim_end();
        match &mut cur {
            None => {
                if let Some(rest) = t.trim_start().strip_prefix("```suggestion") {
                    let (mut above, mut below) = (0, 0);
                    if let Some(r) = rest.strip_prefix(":-") {
                        let (a, b) = r.split_once('+').unwrap_or((r, "0"));
                        above = a.parse().unwrap_or(0);
                        below = b.parse().unwrap_or(0);
                    }
                    cur = Some((above.clamp(0, 100), below.clamp(0, 100), String::new()));
                }
            }
            Some((_, _, content)) => {
                if t.trim_start() == "```" {
                    out.push(cur.take().expect("open block"));
                } else {
                    content.push_str(line.trim_end_matches('\r'));
                    if !line.ends_with('\n') {
                        content.push('\n');
                    }
                }
            }
        }
    }
    out
}

async fn file_lines(
    app: &App,
    project_id: i64,
    sha: &str,
    path: &str,
) -> ApiResult<Option<Vec<String>>> {
    let (sha, path) = (sha.to_string(), path.to_string());
    app.repos
        .with(app.cfg.repo_path(project_id), move |r| {
            let Ok(id) = gix::ObjectId::from_hex(sha.as_bytes()) else {
                return Ok(None);
            };
            let Some(m) = repo::blob_meta(r, id, &path)? else {
                return Ok(None);
            };
            let data = repo::read_blob(r, m.id)?;
            Ok(Some(
                String::from_utf8_lossy(&data)
                    .split_inclusive('\n')
                    .map(str::to_string)
                    .collect(),
            ))
        })
        .await
}

/// Stores the suggestions of a new diff note on the new side of an MR (called after the note
/// is created).
pub async fn save(app: &App, project_id: i64, note_id: i64) -> ApiResult<()> {
    let (body, position): (String, Option<String>) =
        sqlx::query_as("SELECT body, position FROM notes WHERE id = ?")
            .bind(note_id)
            .fetch_one(&app.db)
            .await?;
    let blocks = parse(&body);
    let pos: Value = position
        .as_deref()
        .and_then(|p| serde_json::from_str(p).ok())
        .unwrap_or(Value::Null);
    let (Some(line), Some(path), Some(head)) = (
        pos["new_line"].as_i64(),
        pos["new_path"].as_str(),
        pos["head_sha"].as_str(),
    ) else {
        return Ok(());
    };
    if blocks.is_empty() {
        return Ok(());
    }
    let Some(lines) = file_lines(app, project_id, head, path).await? else {
        return Ok(());
    };
    for (i, (above, below, content)) in blocks.iter().enumerate() {
        let (from, to) = (
            (line - above).max(1),
            (line + below).min(lines.len() as i64),
        );
        if from > to {
            continue;
        }
        let original: String = lines[(from - 1) as usize..to as usize].concat();
        sqlx::query("INSERT OR IGNORE INTO suggestions (note_id, relative_order, from_line, to_line, from_content, to_content) VALUES (?,?,?,?,?,?)")
            .bind(note_id)
            .bind(i as i64)
            .bind(from)
            .bind(to)
            .bind(original)
            .bind(content)
            .execute(&app.db)
            .await?;
    }
    Ok(())
}

#[derive(sqlx::FromRow, Clone)]
struct SuggestionRow {
    id: i64,
    note_id: i64,
    from_line: i64,
    to_line: i64,
    from_content: String,
    to_content: String,
    applied: bool,
}

const S_COLS: &str = "id, note_id, from_line, to_line, from_content, to_content, applied";

/// Fills `suggestions` of the given note objects (one query), with `appliable` checked against
/// the source branch head.
pub async fn attach(app: &App, notes: &mut [Value]) -> ApiResult<()> {
    let ids: Vec<String> = notes
        .iter()
        .filter_map(|n| n["id"].as_i64())
        .map(|i| i.to_string())
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let rows: Vec<SuggestionRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {S_COLS} FROM suggestions WHERE note_id IN ({}) ORDER BY note_id, relative_order",
        ids.join(",")
    )))
    .fetch_all(&app.db)
    .await?;
    if rows.is_empty() {
        return Ok(());
    }
    let mut files: HashMap<(i64, String), Option<Vec<String>>> = HashMap::new();
    for n in notes.iter_mut() {
        let Some(nid) = n["id"].as_i64() else {
            continue;
        };
        let mine: Vec<&SuggestionRow> = rows.iter().filter(|s| s.note_id == nid).collect();
        if mine.is_empty() {
            continue;
        }
        let mr: Option<MrRow> = sqlx::query_as("SELECT * FROM merge_requests WHERE id = ?")
            .bind(n["noteable_id"].as_i64())
            .fetch_optional(&app.db)
            .await?;
        let path = n["position"]["new_path"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let mut out = vec![];
        for s in mine {
            let appliable = match &mr {
                Some(mr) if mr.state == "opened" && !s.applied => {
                    let head = mr.head_sha.clone().unwrap_or_default();
                    let key = (mr.id, path.clone());
                    if !files.contains_key(&key) {
                        files.insert(
                            key.clone(),
                            file_lines(app, mr.project_id, &head, &path).await?,
                        );
                    }
                    matches_now(files[&key].as_deref(), s)
                }
                _ => false,
            };
            out.push(json!({
                "id": s.id, "from_line": s.from_line, "to_line": s.to_line, "appliable": appliable, "applied": s.applied,
                "from_content": s.from_content, "to_content": s.to_content,
            }));
        }
        n["suggestions"] = Value::Array(out);
    }
    Ok(())
}

fn matches_now(lines: Option<&[String]>, s: &SuggestionRow) -> bool {
    lines.is_some_and(|l| {
        (s.to_line as usize) <= l.len()
            && l[(s.from_line - 1) as usize..s.to_line as usize].concat() == s.from_content
    })
}

/// Applies suggestions (all on one MR) in one commit on its source branch, as the caller.
async fn apply(
    app: &AppState,
    auth: &Auth,
    ids: &[i64],
    message: Option<String>,
) -> ApiResult<Vec<Value>> {
    if ids.is_empty() {
        return Err(ApiError::param("ids is missing"));
    }
    let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let rows: Vec<SuggestionRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {S_COLS} FROM suggestions WHERE id IN ({list})"
    )))
    .fetch_all(&app.db)
    .await?;
    if rows.len() != ids.len() {
        return Err(ApiError::not_found("Suggestion"));
    }
    let mut notes = vec![];
    for s in &rows {
        let n: (i64, i64, i64, String, Option<String>, String) =
            sqlx::query_as("SELECT noteable_id, author_id, project_id, discussion_id, position, noteable_type FROM notes WHERE id = ?")
                .bind(s.note_id)
                .fetch_one(&app.db)
                .await?;
        notes.push(n);
    }
    let mr_id = notes[0].0;
    if notes.iter().any(|n| n.0 != mr_id || n.5 != "MergeRequest") {
        return Err(ApiError::bad_request(
            "Suggestions must all be on the same merge request",
        ));
    }
    let mr: MrRow = sqlx::query_as("SELECT * FROM merge_requests WHERE id = ?")
        .bind(mr_id)
        .fetch_one(&app.db)
        .await?;
    let project = crate::events::load_project(app, mr.project_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Project"))?;
    let ctx = perm::ctx_for(app, auth, project).await?;
    let user = ctx.user()?.clone();
    if mr.state != "opened" {
        return Err(ApiError::bad_request(
            "A suggestion is not applicable: the merge request is not open",
        ));
    }
    let src = super::mr_ops::source_ctx(app, auth, &ctx, &mr)
        .await?
        .ok_or_else(|| {
            ApiError::forbidden_msg("You are not allowed to push into the source branch")
        })?;
    let head = mr.head_sha.clone().unwrap_or_default();
    // Group by file; apply bottom-up so line numbers stay valid.
    let mut by_file: HashMap<String, Vec<SuggestionRow>> = HashMap::new();
    for (s, n) in rows.iter().zip(&notes) {
        if s.applied {
            return Err(ApiError::bad_request(
                "A suggestion is not applicable: it was already applied",
            ));
        }
        let pos: Value =
            n.4.as_deref()
                .and_then(|p| serde_json::from_str(p).ok())
                .unwrap_or(Value::Null);
        let path = pos["new_path"].as_str().unwrap_or_default().to_string();
        by_file.entry(path).or_default().push(s.clone());
    }
    let mut files = vec![];
    for (path, mut list) in by_file {
        let mut lines = file_lines(app, ctx.id(), &head, &path)
            .await?
            .ok_or_else(|| {
                ApiError::bad_request("A suggestion is not applicable: the file changed")
            })?;
        list.sort_by_key(|s| std::cmp::Reverse(s.from_line));
        let mut floor = i64::MAX;
        for s in &list {
            if s.to_line >= floor || !matches_now(Some(&lines), s) {
                return Err(ApiError::bad_request(
                    "A suggestion is not applicable: the lines changed since it was made",
                ));
            }
            floor = s.from_line;
            let new: Vec<String> = s
                .to_content
                .split_inclusive('\n')
                .map(str::to_string)
                .collect();
            lines.splice((s.from_line - 1) as usize..s.to_line as usize, new);
        }
        files.push((path, lines.concat().into_bytes()));
    }
    // Co-authored-by: whoever suggested, other than the applier.
    let mut trailers = vec![];
    for n in &notes {
        if n.1 != user.id
            && let Some(u) = crate::auth::user_by_id(app, n.1).await?
        {
            let t = format!(
                "Co-authored-by: {} <{}>",
                u.name,
                crate::git::cmd::user_email(app, &u).await
            );
            if !trailers.contains(&t) {
                trailers.push(t);
            }
        }
    }
    let n_files = files.len();
    let mut msg = message.unwrap_or_else(|| {
        if ids.len() == 1 {
            "Apply 1 suggestion(s) to 1 file(s)".to_string()
        } else {
            format!("Apply {} suggestion(s) to {n_files} file(s)", ids.len())
        }
    });
    if !trailers.is_empty() {
        msg = format!("{}\n\n{}", msg.trim_end(), trailers.join("\n"));
    }
    let sha = super::files::update_files(
        app,
        &src,
        auth,
        &mr.source_branch,
        &msg,
        files,
        super::mr_ops::ci_of(&ctx, &src, &mr),
    )
    .await?
    .to_string();
    for (s, n) in rows.iter().zip(&notes) {
        sqlx::query("UPDATE suggestions SET applied = 1, commit_id = ? WHERE id = ?")
            .bind(&sha)
            .bind(s.id)
            .execute(&app.db)
            .await?;
        sqlx::query("UPDATE notes SET resolved = 1, resolved_by_id = ?, resolved_at = ? WHERE discussion_id = ? AND resolvable = 1")
            .bind(user.id)
            .bind(db::now())
            .bind(&n.3)
            .execute(&app.db)
            .await?;
    }
    Ok(rows
        .iter()
        .map(|s| json!({"id": s.id, "from_line": s.from_line, "to_line": s.to_line, "appliable": false, "applied": true,
            "from_content": s.from_content, "to_content": s.to_content}))
        .collect())
}

async fn apply_one(
    State(app): State<AppState>,
    auth: Auth,
    Path(sid): Path<i64>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let mut v = apply(&app, &auth, &[sid], p.text("commit_message")).await?;
    Ok(Json(v.remove(0)))
}

async fn apply_batch(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Json<Value>> {
    let ids = p.ids("ids")?.unwrap_or_default();
    Ok(Json(Value::Array(
        apply(&app, &auth, &ids, p.text("commit_message")).await?,
    )))
}

// ---- Draft notes (E3.2) ----

#[derive(sqlx::FromRow)]
struct DraftRow {
    id: i64,
    merge_request_id: i64,
    author_id: i64,
    note: String,
    position: Option<String>,
    discussion_id: Option<String>,
    resolve_discussion: bool,
    created_at: String,
}

const D_COLS: &str = "id, merge_request_id, author_id, note, position, discussion_id, resolve_discussion, created_at";

fn draft_json(d: &DraftRow) -> Value {
    json!({
        "id": d.id, "author_id": d.author_id, "merge_request_id": d.merge_request_id, "resolve_discussion": d.resolve_discussion,
        "discussion_id": d.discussion_id, "note": d.note, "commit_id": null, "line_code": null, "created_at": d.created_at,
        "position": d.position.as_deref().and_then(|p| serde_json::from_str::<Value>(p).ok()),
    })
}

async fn mr_ctx(app: &App, auth: &Auth, id: &str, iid: i64) -> ApiResult<(ProjectCtx, MrRow)> {
    let ctx = perm::project_ctx(app, auth, id).await?;
    ctx.require_code()?;
    ctx.require_participate()?;
    let mr = load(app, &ctx, iid).await?;
    Ok((ctx, mr))
}

async fn my_drafts(app: &App, mr_id: i64, uid: i64) -> ApiResult<Vec<DraftRow>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {D_COLS} FROM draft_notes WHERE merge_request_id = ? AND author_id = ? ORDER BY id"
    )))
    .bind(mr_id)
    .bind(uid)
    .fetch_all(&app.db)
    .await?)
}

async fn list_drafts(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let (ctx, mr) = mr_ctx(&app, &auth, &id, iid).await?;
    let me = ctx.user()?.id;
    Ok(Json(Value::Array(
        my_drafts(&app, mr.id, me)
            .await?
            .iter()
            .map(draft_json)
            .collect(),
    )))
}

async fn find_draft(app: &App, mr_id: i64, uid: i64, did: i64) -> ApiResult<DraftRow> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {D_COLS} FROM draft_notes WHERE id = ? AND merge_request_id = ? AND author_id = ?"
    )))
    .bind(did)
    .bind(mr_id)
    .bind(uid)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found("Draft Note"))
}

async fn set_review_state(app: &App, mr_id: i64, uid: i64, state: &str) -> ApiResult<()> {
    sqlx::query("UPDATE mr_reviewers SET state = ? WHERE merge_request_id = ? AND user_id = ?")
        .bind(state)
        .bind(mr_id)
        .bind(uid)
        .execute(&app.db)
        .await?;
    Ok(())
}

async fn create_draft(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    let (ctx, mr) = mr_ctx(&app, &auth, &id, iid).await?;
    let me = ctx.user()?.id;
    let note = p.req("note")?;
    let discussion = p.text("in_reply_to_discussion_id");
    let position = p.value("position").map(Value::to_string);
    let now = db::now();
    let did: i64 = sqlx::query_scalar(
        "INSERT INTO draft_notes (merge_request_id, author_id, note, position, discussion_id, resolve_discussion, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(mr.id)
    .bind(me)
    .bind(&note)
    .bind(&position)
    .bind(&discussion)
    .bind(p.flag("resolve_discussion")?)
    .bind(&now)
    .bind(&now)
    .fetch_one(&app.db)
    .await?;
    sqlx::query("UPDATE mr_reviewers SET state = 'review_started' WHERE merge_request_id = ? AND user_id = ? AND state = 'unreviewed'")
        .bind(mr.id)
        .bind(me)
        .execute(&app.db)
        .await?;
    Ok(super::created(draft_json(
        &find_draft(&app, mr.id, me, did).await?,
    )))
}

async fn get_draft(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid, did)): Path<(String, i64, i64)>,
) -> ApiResult<Json<Value>> {
    let (ctx, mr) = mr_ctx(&app, &auth, &id, iid).await?;
    Ok(Json(draft_json(
        &find_draft(&app, mr.id, ctx.user()?.id, did).await?,
    )))
}

async fn update_draft(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid, did)): Path<(String, i64, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let (ctx, mr) = mr_ctx(&app, &auth, &id, iid).await?;
    let me = ctx.user()?.id;
    let d = find_draft(&app, mr.id, me, did).await?;
    sqlx::query("UPDATE draft_notes SET note = ?, position = ?, resolve_discussion = ?, updated_at = ? WHERE id = ?")
        .bind(p.text("note").unwrap_or(d.note))
        .bind(p.value("position").map(Value::to_string).or(d.position))
        .bind(p.bool("resolve_discussion")?.unwrap_or(d.resolve_discussion))
        .bind(db::now())
        .bind(did)
        .execute(&app.db)
        .await?;
    Ok(Json(draft_json(&find_draft(&app, mr.id, me, did).await?)))
}

async fn delete_draft(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid, did)): Path<(String, i64, i64)>,
) -> ApiResult<Response> {
    let (ctx, mr) = mr_ctx(&app, &auth, &id, iid).await?;
    find_draft(&app, mr.id, ctx.user()?.id, did).await?;
    sqlx::query("DELETE FROM draft_notes WHERE id = ?")
        .bind(did)
        .execute(&app.db)
        .await?;
    Ok(super::no_content())
}

/// Turns a draft into a real comment through the notes API (same checks, todos, suggestions).
async fn publish(
    app: &AppState,
    auth: &Auth,
    ctx: &ProjectCtx,
    mr: &MrRow,
    d: &DraftRow,
) -> ApiResult<()> {
    let base = format!("/api/v4/projects/{}/merge_requests/{}", ctx.id(), mr.iid);
    let (status, v) = match (&d.discussion_id, &d.position) {
        (Some(did), _) => {
            call_as(
                app,
                auth,
                Method::POST,
                &format!("{base}/discussions/{did}/notes"),
                json!({"body": d.note, "resolved": d.resolve_discussion.then_some(true)}),
            )
            .await
        }
        (None, Some(pos)) => {
            let pos: Value = serde_json::from_str(pos).unwrap_or(Value::Null);
            call_as(
                app,
                auth,
                Method::POST,
                &format!("{base}/discussions"),
                json!({"body": d.note, "position": pos}),
            )
            .await
        }
        (None, None) => {
            call_as(
                app,
                auth,
                Method::POST,
                &format!("{base}/notes"),
                json!({"body": d.note}),
            )
            .await
        }
    };
    if !status.is_success() {
        return Err(ApiError { status, body: v });
    }
    sqlx::query("DELETE FROM draft_notes WHERE id = ?")
        .bind(d.id)
        .execute(&app.db)
        .await?;
    Ok(())
}

async fn publish_one(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid, did)): Path<(String, i64, i64)>,
) -> ApiResult<Response> {
    let (ctx, mr) = mr_ctx(&app, &auth, &id, iid).await?;
    let d = find_draft(&app, mr.id, ctx.user()?.id, did).await?;
    publish(&app, &auth, &ctx, &mr, &d).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn publish_all(
    app: &AppState,
    auth: &Auth,
    ctx: &ProjectCtx,
    mr: &MrRow,
) -> ApiResult<usize> {
    let drafts = my_drafts(app, mr.id, ctx.user()?.id).await?;
    for d in &drafts {
        publish(app, auth, ctx, mr, d).await?;
    }
    Ok(drafts.len())
}

async fn bulk_publish(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let (ctx, mr) = mr_ctx(&app, &auth, &id, iid).await?;
    publish_all(&app, &auth, &ctx, &mr).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /-/projects/:id/merge_requests/:iid/review` with an optional `summary` and an `outcome`
/// (`comment`, `approve`, `request_changes`): publishes the caller's drafts, then records the
/// outcome. Requesting changes informs; it does not block the merge.
async fn submit_review(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let (ctx, mr) = mr_ctx(&app, &auth, &id, iid).await?;
    let user = ctx.user()?.clone();
    let outcome = p.str("outcome").unwrap_or_else(|| "comment".into());
    if !matches!(outcome.as_str(), "comment" | "approve" | "request_changes") {
        return Err(ApiError::param("outcome does not have a valid value"));
    }
    let base = format!("/api/v4/projects/{}/merge_requests/{}", ctx.id(), mr.iid);
    if outcome == "approve" {
        let (status, v) = call_as(
            &app,
            &auth,
            Method::POST,
            &format!("{base}/approve"),
            json!({}),
        )
        .await;
        if !status.is_success() {
            return Err(ApiError { status, body: v });
        }
    }
    let published = publish_all(&app, &auth, &ctx, &mr).await?;
    if let Some(summary) = p.text("summary") {
        let (status, v) = call_as(
            &app,
            &auth,
            Method::POST,
            &format!("{base}/notes"),
            json!({"body": summary}),
        )
        .await;
        if !status.is_success() && status != StatusCode::ACCEPTED {
            return Err(ApiError { status, body: v });
        }
    }
    let state = match outcome.as_str() {
        "approve" => "approved",
        "request_changes" => "requested_changes",
        _ => "reviewed",
    };
    set_review_state(&app, mr.id, user.id, state).await?;
    if outcome == "request_changes" {
        super::notes::system_note(
            &app,
            ctx.id(),
            "MergeRequest",
            mr.id,
            user.id,
            "requested changes",
        )
        .await?;
    }
    if mr.author_id != user.id {
        super::add_todos(
            &app,
            ctx.id(),
            user.id,
            "MergeRequest",
            mr.id,
            "review_submitted",
            &[mr.author_id],
            "",
            None,
        )
        .await?;
    }
    super::resolve_todos(&app, user.id, "MergeRequest", mr.id).await?;
    Ok(Json(json!({"published": published, "state": state})))
}

/// `GET MR/reviewers`: each reviewer with their review state.
async fn reviewers(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    let mr = load(&app, &ctx, iid).await?;
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT user_id, state FROM mr_reviewers WHERE merge_request_id = ? ORDER BY user_id",
    )
    .bind(mr.id)
    .fetch_all(&app.db)
    .await?;
    let users = entities::users_by_ids(&app, &rows.iter().map(|r| r.0).collect::<Vec<_>>()).await?;
    Ok(Json(Value::Array(
        rows.iter()
            .filter_map(|(u, s)| users.get(u).map(|x| json!({"user": entities::user_basic(&app, x), "state": s, "created_at": mr.created_at})))
            .collect(),
    )))
}

/// `POST /-/projects/:id/merge_requests/:iid/reviewers/:user_id/rerequest`: back to
/// `unreviewed`, with a new `review_requested` todo.
async fn rerequest(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid, uid)): Path<(String, i64, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let user = ctx.user()?.clone();
    let mr = load(&app, &ctx, iid).await?;
    if ctx.access < crate::models::DEVELOPER && mr.author_id != user.id {
        return Err(ApiError::forbidden());
    }
    let n = sqlx::query(
        "UPDATE mr_reviewers SET state = 'unreviewed' WHERE merge_request_id = ? AND user_id = ?",
    )
    .bind(mr.id)
    .bind(uid)
    .execute(&app.db)
    .await?;
    if n.rows_affected() == 0 {
        return Err(ApiError::not_found("Reviewer"));
    }
    super::add_todos(
        &app,
        ctx.id(),
        user.id,
        "MergeRequest",
        mr.id,
        "review_requested",
        &[uid],
        "",
        None,
    )
    .await?;
    if let Some(u) = crate::auth::user_by_id(&app, uid).await? {
        super::notes::system_note(
            &app,
            ctx.id(),
            "MergeRequest",
            mr.id,
            user.id,
            &format!("requested review from @{}", u.username),
        )
        .await?;
    }
    Ok(Json(json!({"state": "unreviewed"})))
}

#[cfg(test)]
mod tests {
    #[test]
    fn suggestion_blocks() {
        let b = "Try:\n```suggestion:-1+2\nnew a\nnew b\n```\ntext\n```suggestion\nx\n```";
        assert_eq!(
            super::parse(b),
            vec![
                (1, 2, "new a\nnew b\n".to_string()),
                (0, 0, "x\n".to_string())
            ]
        );
        assert!(super::parse("```rust\nfn x() {}\n```").is_empty());
    }
}
