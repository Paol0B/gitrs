//! Project issue boards and manual issue ordering (SPEC-EVOLUTIVA E1.12). The Open and Closed
//! lists are implicit (`hide_backlog_list`, `hide_closed_list`); stored lists are by label,
//! assignee or milestone. Cards are issues, listed through the issues API.

use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::{get, put};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::{created, no_content};
use crate::auth::Auth;
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::models::REPORTER;
use crate::params::Params;
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    let b = "/api/v4/projects/{id}/boards";
    Router::new()
        .route(b, get(list).post(create))
        .route(
            &format!("{b}/{{board_id}}"),
            get(show).put(update).delete(remove),
        )
        .route(
            &format!("{b}/{{board_id}}/lists"),
            get(lists).post(create_list),
        )
        .route(
            &format!("{b}/{{board_id}}/lists/{{list_id}}"),
            get(show_list).put(update_list).delete(remove_list),
        )
        .route("/api/v4/projects/{id}/issues/{iid}/reorder", put(reorder))
}

#[derive(sqlx::FromRow)]
struct BoardRow {
    id: i64,
    name: String,
    hide_backlog_list: bool,
    hide_closed_list: bool,
}

#[derive(sqlx::FromRow)]
struct ListRow {
    id: i64,
    list_type: String,
    label_id: Option<i64>,
    user_id: Option<i64>,
    milestone_id: Option<i64>,
    position: i64,
}

async fn list_json(app: &App, ctx: &ProjectCtx, l: &ListRow) -> ApiResult<Value> {
    let label = match l.label_id {
        Some(id) => {
            let row: super::issues::LabelRow = sqlx::query_as(
                "SELECT id, name, color, description, priority FROM labels WHERE id = ?",
            )
            .bind(id)
            .fetch_one(&app.db)
            .await?;
            super::issues::label_json(app, ctx, &row, false).await?
        }
        None => Value::Null,
    };
    let assignee = match l.user_id {
        Some(id) => entities::user_opt(app, crate::auth::user_by_id(app, id).await?.as_ref()),
        None => Value::Null,
    };
    let milestone = entities::milestone_by_id(app, l.milestone_id)
        .await?
        .map(|m| entities::milestone(app, &ctx.project, &m))
        .unwrap_or(Value::Null);
    Ok(json!({
        "id": l.id, "label": label, "assignee": assignee, "milestone": milestone, "position": l.position,
        "max_issue_count": 0, "max_issue_weight": 0, "limit_metric": null, "list_type": l.list_type,
    }))
}

async fn board_lists(app: &App, ctx: &ProjectCtx, board_id: i64) -> ApiResult<Vec<Value>> {
    let rows: Vec<ListRow> = sqlx::query_as(
        "SELECT id, list_type, label_id, user_id, milestone_id, position FROM board_lists WHERE board_id = ? ORDER BY position, id",
    )
    .bind(board_id)
    .fetch_all(&app.db)
    .await?;
    let mut out = vec![];
    for l in &rows {
        out.push(list_json(app, ctx, l).await?);
    }
    Ok(out)
}

async fn board_json(app: &App, ctx: &ProjectCtx, b: &BoardRow) -> ApiResult<Value> {
    let p = &ctx.project;
    Ok(json!({
        "id": b.id, "name": b.name, "hide_backlog_list": b.hide_backlog_list, "hide_closed_list": b.hide_closed_list,
        "project": {"id": p.id, "name": p.name, "name_with_namespace": p.full_name(), "path": p.path,
            "path_with_namespace": p.full_path(), "web_url": entities::project_url(app, p)},
        "milestone": null, "assignee": null, "labels": [], "weight": null,
        "lists": board_lists(app, ctx, b.id).await?,
    }))
}

async fn board(app: &App, ctx: &ProjectCtx, id: i64) -> ApiResult<BoardRow> {
    sqlx::query_as("SELECT id, name, hide_backlog_list, hide_closed_list FROM boards WHERE id = ? AND project_id = ?")
        .bind(id)
        .bind(ctx.id())
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Board"))
}

async fn list(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let rows: Vec<BoardRow> =
        sqlx::query_as("SELECT id, name, hide_backlog_list, hide_closed_list FROM boards WHERE project_id = ? ORDER BY id")
            .bind(ctx.id())
            .fetch_all(&app.db)
            .await?;
    let mut out = vec![];
    for b in &rows {
        out.push(board_json(&app, &ctx, b).await?);
    }
    Ok(Json(Value::Array(out)))
}

async fn create(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let now = db::now();
    let bid: i64 = sqlx::query_scalar(
        "INSERT INTO boards (project_id, name, created_at, updated_at) VALUES (?,?,?,?) RETURNING id",
    )
    .bind(ctx.id())
    .bind(p.req("name")?.trim())
    .bind(&now)
    .bind(&now)
    .fetch_one(&app.db)
    .await?;
    let b = board(&app, &ctx, bid).await?;
    Ok(created(board_json(&app, &ctx, &b).await?))
}

async fn show(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, bid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let b = board(&app, &ctx, bid).await?;
    Ok(Json(board_json(&app, &ctx, &b).await?))
}

async fn update(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, bid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let b = board(&app, &ctx, bid).await?;
    sqlx::query("UPDATE boards SET name = ?, hide_backlog_list = ?, hide_closed_list = ?, updated_at = ? WHERE id = ?")
        .bind(p.text("name").unwrap_or(b.name))
        .bind(p.bool("hide_backlog_list")?.unwrap_or(b.hide_backlog_list))
        .bind(p.bool("hide_closed_list")?.unwrap_or(b.hide_closed_list))
        .bind(db::now())
        .bind(bid)
        .execute(&app.db)
        .await?;
    let b = board(&app, &ctx, bid).await?;
    Ok(Json(board_json(&app, &ctx, &b).await?))
}

async fn remove(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, bid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    board(&app, &ctx, bid).await?;
    sqlx::query("DELETE FROM boards WHERE id = ?")
        .bind(bid)
        .execute(&app.db)
        .await?;
    Ok(no_content())
}

async fn lists(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, bid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    board(&app, &ctx, bid).await?;
    Ok(Json(Value::Array(board_lists(&app, &ctx, bid).await?)))
}

async fn find_list(app: &App, ctx: &ProjectCtx, bid: i64, lid: i64) -> ApiResult<ListRow> {
    board(app, ctx, bid).await?;
    sqlx::query_as(
        "SELECT id, list_type, label_id, user_id, milestone_id, position FROM board_lists WHERE id = ? AND board_id = ?",
    )
    .bind(lid)
    .bind(bid)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found("List"))
}

async fn show_list(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, bid, lid)): Path<(String, i64, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let l = find_list(&app, &ctx, bid, lid).await?;
    Ok(Json(list_json(&app, &ctx, &l).await?))
}

async fn create_list(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, bid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    board(&app, &ctx, bid).await?;
    let (kind, col, value) = if let Some(l) = p.i64("label_id")? {
        let ok: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT id FROM labels WHERE id = ? AND {}",
            ctx.project.scope_sql("")
        )))
        .bind(l)
        .fetch_optional(&app.db)
        .await?;
        ok.ok_or_else(|| ApiError::not_found("Label"))?;
        ("label", "label_id", l)
    } else if let Some(u) = p.i64("assignee_id")? {
        super::issues::valid_assignees(&app, &ctx, &[u]).await?;
        ("assignee", "user_id", u)
    } else if let Some(m) = p.i64("milestone_id")? {
        super::issues::check_milestone(&app, &ctx, m).await?;
        ("milestone", "milestone_id", m)
    } else {
        return Err(ApiError::param(
            "label_id, assignee_id, milestone_id are missing, at least one parameter must be provided",
        ));
    };
    let dup: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM board_lists WHERE board_id = ? AND {col} = ?"
    )))
    .bind(bid)
    .bind(value)
    .fetch_optional(&app.db)
    .await?;
    if dup.is_some() {
        return Err(ApiError::validation(
            "label",
            "already exists in this board",
        ));
    }
    let lid: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "INSERT INTO board_lists (board_id, list_type, {col}, position, created_at) \
         VALUES (?, ?, ?, (SELECT COALESCE(MAX(position) + 1, 0) FROM board_lists WHERE board_id = ?), ?) RETURNING id"
    )))
    .bind(bid)
    .bind(kind)
    .bind(value)
    .bind(bid)
    .bind(db::now())
    .fetch_one(&app.db)
    .await?;
    let l = find_list(&app, &ctx, bid, lid).await?;
    Ok(created(list_json(&app, &ctx, &l).await?))
}

/// Moves a list to `position`, shifting the others.
async fn update_list(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, bid, lid)): Path<(String, i64, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    find_list(&app, &ctx, bid, lid).await?;
    let to = p
        .i64("position")?
        .ok_or_else(|| ApiError::param("position is missing"))?
        .max(0);
    let mut ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM board_lists WHERE board_id = ? AND id != ? ORDER BY position, id",
    )
    .bind(bid)
    .bind(lid)
    .fetch_all(&app.db)
    .await?;
    ids.insert((to as usize).min(ids.len()), lid);
    let mut tx = app.db.begin().await?;
    for (i, l) in ids.iter().enumerate() {
        sqlx::query("UPDATE board_lists SET position = ? WHERE id = ?")
            .bind(i as i64)
            .bind(l)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    let l = find_list(&app, &ctx, bid, lid).await?;
    Ok(Json(list_json(&app, &ctx, &l).await?))
}

async fn remove_list(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, bid, lid)): Path<(String, i64, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    find_list(&app, &ctx, bid, lid).await?;
    sqlx::query("DELETE FROM board_lists WHERE id = ?")
        .bind(lid)
        .execute(&app.db)
        .await?;
    Ok(no_content())
}

/// Room left between two issues, for others to be moved there.
const GAP: i64 = 1 << 20;

async fn position(
    tx: &mut sqlx::SqliteConnection,
    project_id: i64,
    id: Option<i64>,
) -> ApiResult<Option<i64>> {
    let Some(id) = id else { return Ok(None) };
    sqlx::query_scalar::<_, i64>(
        "SELECT relative_position FROM issues WHERE id = ? AND project_id = ?",
    )
    .bind(id)
    .bind(project_id)
    .fetch_optional(&mut *tx)
    .await?
    .map(Some)
    .ok_or_else(|| ApiError::not_found("Issue"))
}

/// Gives positions to the issues that have none (they come last, by id).
async fn settle(tx: &mut sqlx::SqliteConnection, project_id: i64) -> ApiResult<()> {
    sqlx::query(
        "UPDATE issues SET relative_position = r.p FROM (SELECT id, \
         (SELECT COALESCE(MAX(relative_position), 0) FROM issues WHERE project_id = ?1) + ?2 * ROW_NUMBER() OVER (ORDER BY id) AS p \
         FROM issues WHERE project_id = ?1 AND relative_position IS NULL) r WHERE issues.id = r.id",
    )
    .bind(project_id)
    .bind(GAP)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Spreads the project's (settled) issues evenly again, in their current order.
async fn spread(tx: &mut sqlx::SqliteConnection, project_id: i64) -> ApiResult<()> {
    sqlx::query(
        "UPDATE issues SET relative_position = r.p FROM (SELECT id, ?2 * ROW_NUMBER() OVER (ORDER BY relative_position, id) AS p \
         FROM issues WHERE project_id = ?1) r WHERE issues.id = r.id",
    )
    .bind(project_id)
    .bind(GAP)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// A free position right after the issue `before`, or else right before the issue `after`; None if
/// its neighbour leaves no room.
async fn gap(
    tx: &mut sqlx::SqliteConnection,
    project_id: i64,
    me: i64,
    before: Option<i64>,
    after: Option<i64>,
) -> ApiResult<Option<i64>> {
    let b = position(&mut *tx, project_id, before).await?;
    let a = position(&mut *tx, project_id, after).await?;
    let (from, side) = match (b, a) {
        (Some(b), _) => (b, 1),
        (None, Some(a)) => (a, -1),
        (None, None) => unreachable!("one is required"),
    };
    let neighbour: Option<i64> = sqlx::query_scalar(
        "SELECT CASE WHEN ?3 > 0 THEN (SELECT MIN(relative_position) FROM issues WHERE project_id = ?1 AND id != ?4 AND relative_position > ?2) \
         ELSE (SELECT MAX(relative_position) FROM issues WHERE project_id = ?1 AND id != ?4 AND relative_position < ?2) END",
    )
    .bind(project_id)
    .bind(from)
    .bind(side)
    .bind(me)
    .fetch_one(&mut *tx)
    .await?;
    Ok(match neighbour {
        None => Some(from + side * GAP),
        Some(n) if (n - from).abs() > 1 => Some(from + (n - from) / 2),
        Some(_) => None,
    })
}

/// `PUT P/issues/:iid/reorder` with `move_after_id` (the issue that should come after this one)
/// and/or `move_before_id` (the issue that should come before it), both issue ids.
async fn reorder(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let me: i64 = sqlx::query_scalar("SELECT id FROM issues WHERE project_id = ? AND iid = ?")
        .bind(ctx.id())
        .bind(iid)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Issue"))?;
    let after = p.i64("move_after_id")?;
    let before = p.i64("move_before_id")?;
    if after.is_none() && before.is_none() {
        return Err(ApiError::param(
            "move_after_id, move_before_id are missing, at least one parameter must be provided",
        ));
    }
    let mut tx = app.db.begin().await?;
    settle(&mut tx, ctx.id()).await?;
    let new = match gap(&mut tx, ctx.id(), me, before, after).await? {
        Some(p) => p,
        None => {
            spread(&mut tx, ctx.id()).await?;
            gap(&mut tx, ctx.id(), me, before, after)
                .await?
                .ok_or_else(|| ApiError::internal("no room after spreading"))?
        }
    };
    sqlx::query("UPDATE issues SET relative_position = ? WHERE id = ?")
        .bind(new)
        .bind(me)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(super::issues::issue_json(&app, &ctx, iid).await?))
}
