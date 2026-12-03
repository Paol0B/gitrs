//! Issues, labels and milestones.

use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

use super::notes::system_note;
use super::{created, no_content};
use crate::auth::Auth;
use crate::db;
use crate::entities::{self, MilestoneRow};
use crate::error::{ApiError, ApiResult};
use crate::models::{OWNER, Project, REPORTER, User};
use crate::params::{Params, paginated};
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v4/issues", get(global_list))
        .route(
            "/api/v4/projects/{id}/issues",
            get(project_list).post(create),
        )
        .route(
            "/api/v4/projects/{id}/issues/{iid}",
            get(show).put(update).delete(remove),
        )
        .route(
            "/api/v4/projects/{id}/labels",
            get(list_labels).post(create_label),
        )
        .route(
            "/api/v4/projects/{id}/labels/{label_id}",
            get(get_label).put(update_label).delete(delete_label),
        )
        .route(
            "/api/v4/projects/{id}/milestones",
            get(list_milestones).post(create_milestone),
        )
        .route(
            "/api/v4/projects/{id}/milestones/{mid}",
            get(get_milestone)
                .put(update_milestone)
                .delete(delete_milestone),
        )
}

#[derive(sqlx::FromRow, Clone)]
pub struct IssueRow {
    pub id: i64,
    pub project_id: i64,
    pub iid: i64,
    pub author_id: i64,
    pub title: String,
    pub description: String,
    pub state: String,
    pub milestone_id: Option<i64>,
    pub due_date: Option<String>,
    pub closed_at: Option<String>,
    pub closed_by_id: Option<i64>,
    pub discussion_locked: bool,
    pub created_at: String,
    pub updated_at: String,
}

pub async fn label_names(app: &App, table: &str, col: &str, id: i64) -> ApiResult<Vec<String>> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(&*format!("SELECT l.name FROM labels l JOIN {table} x ON x.label_id = l.id WHERE x.{col} = ? ORDER BY l.name")))
        .bind(id)
        .fetch_all(&app.db)
        .await?)
}

pub async fn assignee_ids(app: &App, table: &str, col: &str, id: i64) -> ApiResult<Vec<i64>> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(&*format!(
        "SELECT user_id FROM {table} WHERE {col} = ? ORDER BY user_id"
    )))
    .bind(id)
    .fetch_all(&app.db)
    .await?)
}

pub async fn issue_entity(app: &App, p: &Project, i: &IssueRow) -> ApiResult<Value> {
    let assignees = assignee_ids(app, "issue_assignees", "issue_id", i.id).await?;
    let mut ids = assignees.clone();
    ids.push(i.author_id);
    if let Some(c) = i.closed_by_id {
        ids.push(c);
    }
    let users = entities::users_by_ids(app, &ids).await?;
    let assignees_json: Vec<Value> = assignees
        .iter()
        .filter_map(|a| users.get(a))
        .map(|u| entities::user_basic(app, u))
        .collect();
    let milestone = entities::milestone_by_id(app, i.milestone_id).await?;
    let (notes,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM notes WHERE noteable_type = 'Issue' AND noteable_id = ? AND system = 0")
        .bind(i.id)
        .fetch_one(&app.db)
        .await?;
    let mrs: Vec<String> = sqlx::query_scalar("SELECT description FROM merge_requests WHERE project_id = ? AND state != 'closed' AND description LIKE ?")
        .bind(p.id)
        .bind(format!("%#{}%", i.iid))
        .fetch_all(&app.db)
        .await?;
    let mr_count = mrs
        .iter()
        .filter(|d| crate::markdown::closing_issue_refs(d).contains(&i.iid))
        .count();
    let web = format!("{}/-/issues/{}", entities::project_url(app, p), i.iid);
    let api = format!("{}/api/v4/projects/{}", app.cfg.external_url, p.id);
    let tasks = entities::task_status(&i.description);
    Ok(json!({
        "id": i.id, "iid": i.iid, "project_id": p.id, "title": i.title, "description": i.description, "state": i.state,
        "created_at": i.created_at, "updated_at": i.updated_at, "closed_at": i.closed_at,
        "closed_by": entities::user_opt(app, i.closed_by_id.and_then(|c| users.get(&c))),
        "labels": label_names(app, "issue_labels", "issue_id", i.id).await?,
        "milestone": milestone.as_ref().map(|m| entities::milestone(app, p, m)),
        "assignees": assignees_json, "author": entities::user_opt(app, users.get(&i.author_id)), "type": "ISSUE",
        "assignee": assignees_json.first().cloned().unwrap_or(Value::Null),
        "user_notes_count": notes, "merge_requests_count": mr_count, "upvotes": 0, "downvotes": 0,
        "start_date": null, "due_date": i.due_date, "confidential": false, "discussion_locked": i.discussion_locked,
        "issue_type": "issue", "web_url": web, "time_stats": entities::time_stats(),
        "task_completion_status": tasks, "has_tasks": tasks["count"].as_i64().unwrap_or(0) > 0,
        "task_status": format!("{} of {} checklist items completed", tasks["completed_count"], tasks["count"]),
        "_links": {"self": format!("{api}/issues/{}", i.iid), "notes": format!("{api}/issues/{}/notes", i.iid),
            "award_emoji": format!("{api}/issues/{}/award_emoji", i.iid), "project": api, "closed_as_duplicate_of": null},
        "references": entities::references(p, '#', i.iid), "severity": "UNKNOWN", "subscribed": false,
        "moved_to_id": null, "imported": false, "imported_from": "none", "service_desk_reply_to": null,
    }))
}

async fn load_issue(app: &App, ctx: &ProjectCtx, iid: i64) -> ApiResult<IssueRow> {
    sqlx::query_as("SELECT * FROM issues WHERE project_id = ? AND iid = ?")
        .bind(ctx.id())
        .bind(iid)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Issue"))
}

pub async fn issue_json(app: &App, ctx: &ProjectCtx, iid: i64) -> ApiResult<Value> {
    let i = load_issue(app, ctx, iid).await?;
    issue_entity(app, &ctx.project, &i).await
}

/// Shared filter builder for issues and merge requests lists.
pub struct Filter {
    pub sql: Vec<String>,
    pub binds: Vec<String>,
}

pub async fn common_filters(
    app: &App,
    p: &Params,
    alias: &str,
    labels_table: &str,
    labels_col: &str,
    assignee_table: &str,
    assignee_col: &str,
) -> ApiResult<Filter> {
    let mut f = Filter {
        sql: vec![],
        binds: vec![],
    };
    match p.str("state").as_deref() {
        None | Some("all") => {}
        Some(s) if ["opened", "closed", "merged", "locked"].contains(&s) => {
            f.sql.push(format!("{alias}.state = ?"));
            f.binds.push(s.to_string());
        }
        Some(_) => return Err(ApiError::param("state does not have a valid value")),
    }
    if let Some(labels) = p.list("labels") {
        match labels.first().map(|s| s.as_str()) {
            Some("None") | Some("none") => f.sql.push(format!(
                "NOT EXISTS (SELECT 1 FROM {labels_table} x WHERE x.{labels_col} = {alias}.id)"
            )),
            Some("Any") | Some("any") => f.sql.push(format!(
                "EXISTS (SELECT 1 FROM {labels_table} x WHERE x.{labels_col} = {alias}.id)"
            )),
            _ => {
                for l in labels {
                    f.sql.push(format!(
                        "EXISTS (SELECT 1 FROM {labels_table} x JOIN labels l ON l.id = x.label_id WHERE x.{labels_col} = {alias}.id AND l.name = ?)"
                    ));
                    f.binds.push(l);
                }
            }
        }
    }
    if let Some(m) = p.text("milestone") {
        match m.as_str() {
            "None" | "none" => f.sql.push(format!("{alias}.milestone_id IS NULL")),
            "Any" | "any" => f.sql.push(format!("{alias}.milestone_id IS NOT NULL")),
            _ => {
                f.sql.push(format!(
                    "{alias}.milestone_id IN (SELECT id FROM milestones WHERE title = ?)"
                ));
                f.binds.push(m);
            }
        }
    }
    if let Some(a) = p.str("assignee_id") {
        match a.as_str() {
            "None" | "none" => f.sql.push(format!(
                "NOT EXISTS (SELECT 1 FROM {assignee_table} a WHERE a.{assignee_col} = {alias}.id)"
            )),
            "Any" | "any" => f.sql.push(format!(
                "EXISTS (SELECT 1 FROM {assignee_table} a WHERE a.{assignee_col} = {alias}.id)"
            )),
            n => {
                let id: i64 = n
                    .parse()
                    .map_err(|_| ApiError::param("assignee_id is invalid"))?;
                f.sql.push(format!("EXISTS (SELECT 1 FROM {assignee_table} a WHERE a.{assignee_col} = {alias}.id AND a.user_id = {id})"));
            }
        }
    }
    if let Some(names) = p.list("assignee_username") {
        for n in names {
            f.sql.push(format!(
                "EXISTS (SELECT 1 FROM {assignee_table} a JOIN users u2 ON u2.id = a.user_id WHERE a.{assignee_col} = {alias}.id AND u2.username = ? COLLATE NOCASE)"
            ));
            f.binds.push(n);
        }
    }
    if let Some(a) = p.i64("author_id")? {
        f.sql.push(format!("{alias}.author_id = {a}"));
    }
    if let Some(a) = p.text("author_username") {
        f.sql.push(format!(
            "{alias}.author_id IN (SELECT id FROM users WHERE username = ? COLLATE NOCASE)"
        ));
        f.binds.push(a);
    }
    if let Some(iids) = p.ids("iids")? {
        let list = iids
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        f.sql.push(format!(
            "{alias}.iid IN ({})",
            if list.is_empty() { "NULL".into() } else { list }
        ));
    }
    for (k, op, col) in [
        ("created_after", ">=", "created_at"),
        ("created_before", "<=", "created_at"),
        ("updated_after", ">=", "updated_at"),
        ("updated_before", "<=", "updated_at"),
    ] {
        if let Some(v) = p.text(k) {
            let t = db::parse_time(&v)
                .map(db::fmt_time)
                .ok_or_else(|| ApiError::param(format!("{k} is invalid")))?;
            f.sql.push(format!("{alias}.{col} {op} ?"));
            f.binds.push(t);
        }
    }
    let _ = app;
    Ok(f)
}

/// Issue list; `project = None` lists across visible projects (`GET /issues`, search).
pub async fn list(
    app: &App,
    auth: &Auth,
    p: &Params,
    project: Option<&ProjectCtx>,
    search: Option<&str>,
) -> ApiResult<Response> {
    let page = p.page()?;
    let mut f = common_filters(
        app,
        p,
        "i",
        "issue_labels",
        "issue_id",
        "issue_assignees",
        "issue_id",
    )
    .await?;
    match project {
        Some(ctx) => f.sql.push(format!("i.project_id = {}", ctx.id())),
        None => {
            let user = auth.user()?;
            f.sql.push(format!(
                "i.project_id IN (SELECT p.id FROM projects p WHERE {})",
                perm::visibility_filter(Some(user))
            ));
            match p.str("scope").as_deref().unwrap_or(if search.is_some() { "all" } else { "created_by_me" }) {
                "created_by_me" | "created-by-me" => f.sql.push(format!("i.author_id = {}", user.id)),
                "assigned_to_me" | "assigned-to-me" => f.sql.push(format!("EXISTS (SELECT 1 FROM issue_assignees a WHERE a.issue_id = i.id AND a.user_id = {})", user.id)),
                "all" => {}
                _ => return Err(ApiError::param("scope does not have a valid value")),
            }
        }
    }
    if p.flag("confidential")? {
        f.sql.push("0".into());
    }
    if let Some(s) = search.map(str::to_string).or_else(|| p.text("search")) {
        let in_ = p.str("in").unwrap_or_else(|| "title,description".into());
        let mut ors = vec![];
        if in_.contains("title") {
            ors.push("i.title LIKE ? ESCAPE '\\'");
            f.binds.push(db::like_pattern(&s));
        }
        if in_.contains("description") {
            ors.push("i.description LIKE ? ESCAPE '\\'");
            f.binds.push(db::like_pattern(&s));
        }
        if !ors.is_empty() {
            f.sql.push(format!("({})", ors.join(" OR ")));
        }
    }
    let (col, dir) = p.order(
        &[
            ("created_at", "i.created_at"),
            ("updated_at", "i.updated_at"),
            ("due_date", "i.due_date"),
            ("title", "i.title"),
        ],
        "i.created_at",
    );
    let where_ = if f.sql.is_empty() {
        "1=1".to_string()
    } else {
        f.sql.join(" AND ")
    };
    let sql = format!(
        "SELECT i.* FROM issues i WHERE {where_} ORDER BY {col} {dir}, i.id {dir} LIMIT ? OFFSET ?"
    );
    let mut q = sqlx::query_as::<_, IssueRow>(sqlx::AssertSqlSafe(&*sql));
    for b in &f.binds {
        q = q.bind(b);
    }
    let rows = q
        .bind(page.limit())
        .bind(page.offset())
        .fetch_all(&app.db)
        .await?;
    let csql = format!("SELECT COUNT(*) FROM issues i WHERE {where_}");
    let mut cq = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(&*csql));
    for b in &f.binds {
        cq = cq.bind(b);
    }
    let total = cq.fetch_one(&app.db).await?;
    let mut items = vec![];
    for i in &rows {
        let pr = match project {
            Some(c) => c.project.clone(),
            None => crate::events::load_project(app, i.project_id)
                .await?
                .ok_or_else(|| ApiError::internal("project vanished"))?,
        };
        items.push(issue_entity(app, &pr, i).await?);
    }
    Ok(paginated(
        &app.cfg.external_url,
        p,
        page,
        items,
        Some(total),
    ))
}

async fn global_list(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    list(&app, &auth, &p, None, None).await
}

async fn project_list(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    list(&app, &auth, &p, Some(&ctx), None).await
}

async fn show(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    Ok(Json(issue_json(&app, &ctx, iid).await?))
}

/// Resolves label names to ids, creating missing labels (GitLab does so for Reporters+).
pub async fn label_ids(app: &App, ctx: &ProjectCtx, names: &[String]) -> ApiResult<Vec<i64>> {
    let mut out = vec![];
    for n in names {
        let id: Option<i64> =
            sqlx::query_scalar("SELECT id FROM labels WHERE project_id = ? AND name = ?")
                .bind(ctx.id())
                .bind(n)
                .fetch_optional(&app.db)
                .await?;
        let id = match id {
            Some(id) => id,
            None => {
                let now = db::now();
                let palette = [
                    "#009966", "#8fbc8f", "#3cb371", "#ed9121", "#6699cc", "#dc143c", "#5843ad",
                    "#36454f", "#cd5b45", "#c39953",
                ];
                let color =
                    palette[(crate::crypto::random_bytes::<1>()[0] as usize) % palette.len()];
                sqlx::query_scalar("INSERT INTO labels (project_id, name, color, created_at, updated_at) VALUES (?,?,?,?,?) RETURNING id")
                    .bind(ctx.id())
                    .bind(n)
                    .bind(color)
                    .bind(&now)
                    .bind(&now)
                    .fetch_one(&app.db)
                    .await?
            }
        };
        if !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(out)
}

/// Validates assignees: must be able to see the project.
pub async fn valid_assignees(app: &App, ctx: &ProjectCtx, ids: &[i64]) -> ApiResult<Vec<User>> {
    let mut out = vec![];
    for &id in ids {
        let u = crate::auth::user_by_id(app, id)
            .await?
            .filter(|u| u.state != "pending")
            .ok_or_else(|| ApiError::not_found("User"))?;
        let m = perm::member_level(app, &ctx.project, u.id).await?;
        if !perm::visible(&ctx.project, Some(&u), m) {
            return Err(ApiError::validation("assignee_ids", "cannot be assigned"));
        }
        if !out.iter().any(|x: &User| x.id == u.id) {
            out.push(u);
        }
    }
    Ok(out)
}

pub async fn check_milestone(app: &App, ctx: &ProjectCtx, id: i64) -> ApiResult<()> {
    let ok: Option<(i64,)> =
        sqlx::query_as("SELECT id FROM milestones WHERE id = ? AND project_id = ?")
            .bind(id)
            .bind(ctx.id())
            .fetch_optional(&app.db)
            .await?;
    ok.map(|_| ())
        .ok_or_else(|| ApiError::not_found("Milestone"))
}

fn check_unsupported(p: &Params) -> ApiResult<()> {
    if p.flag("confidential")? {
        return Err(ApiError::bad_request(
            "confidential issues are not supported by gitrs",
        ));
    }
    if let Some(t) = p.str("issue_type").filter(|t| t != "issue") {
        return Err(ApiError::bad_request(format!(
            "issue_type {t} is not supported by gitrs"
        )));
    }
    for k in [
        "weight",
        "epic_id",
        "epic_iid",
        "merge_request_to_resolve_discussions_of",
        "discussion_to_resolve",
    ] {
        if p.has(k) {
            return Err(ApiError::bad_request(format!(
                "{k} is not supported by gitrs"
            )));
        }
    }
    Ok(())
}

fn valid_date(s: &str) -> bool {
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
}

async fn create(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_participate()?;
    check_unsupported(&p)?;
    let user = ctx.user()?.clone();
    let title = p.req("title")?;
    let description = p.str("description").unwrap_or_default();
    let manage = ctx.access >= REPORTER;
    let due = p.text("due_date");
    if due.as_deref().is_some_and(|d| !valid_date(d)) {
        return Err(ApiError::param("due_date is invalid"));
    }
    let milestone = if manage { p.i64("milestone_id")? } else { None };
    if let Some(m) = milestone {
        check_milestone(&app, &ctx, m).await?;
    }
    let mut assignee_list = p.ids("assignee_ids")?.unwrap_or_default();
    if let Some(a) = p.i64("assignee_id")? {
        assignee_list.push(a);
    }
    let assignees = if manage {
        valid_assignees(&app, &ctx, &assignee_list).await?
    } else {
        vec![]
    };
    let labels = if manage {
        label_ids(&app, &ctx, &p.list("labels").unwrap_or_default()).await?
    } else {
        vec![]
    };
    let now = db::now();
    let created_at = match p.text("created_at") {
        Some(c) if user.is_admin => db::parse_time(&c)
            .map(db::fmt_time)
            .ok_or_else(|| ApiError::param("created_at is invalid"))?,
        _ => now.clone(),
    };
    let mut tx = app.db.begin().await?;
    let iid: i64 = sqlx::query_scalar("UPDATE projects SET issue_iid_seq = issue_iid_seq + 1 WHERE id = ? RETURNING issue_iid_seq")
        .bind(ctx.id())
        .fetch_one(&mut *tx)
        .await?;
    let issue_id: i64 = sqlx::query_scalar(
        "INSERT INTO issues (project_id, iid, author_id, title, description, milestone_id, due_date, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(ctx.id())
    .bind(iid)
    .bind(user.id)
    .bind(&title)
    .bind(&description)
    .bind(milestone)
    .bind(&due)
    .bind(&created_at)
    .bind(&created_at)
    .fetch_one(&mut *tx)
    .await?;
    for a in &assignees {
        sqlx::query("INSERT INTO issue_assignees (issue_id, user_id) VALUES (?,?)")
            .bind(issue_id)
            .bind(a.id)
            .execute(&mut *tx)
            .await?;
    }
    for l in &labels {
        sqlx::query("INSERT INTO issue_labels (issue_id, label_id) VALUES (?,?)")
            .bind(issue_id)
            .bind(l)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    super::add_todos(
        &app,
        ctx.id(),
        user.id,
        "Issue",
        issue_id,
        "assigned",
        &assignees.iter().map(|u| u.id).collect::<Vec<_>>(),
        &title,
        None,
    )
    .await?;
    super::mention_todos(
        &app,
        &ctx.project,
        user.id,
        "Issue",
        issue_id,
        &description,
        None,
    )
    .await?;
    crate::webhooks::issue_event(&app, &ctx.project, issue_id, Some(&user), "open").await?;
    Ok(created(issue_json(&app, &ctx, iid).await?))
}

/// Applies assignee changes with system notes and todos. Returns true if something changed.
#[allow(clippy::too_many_arguments)]
pub async fn set_assignees(
    app: &App,
    ctx: &ProjectCtx,
    table: &str,
    col: &str,
    target_type: &str,
    target_id: i64,
    new: &[User],
    actor: &User,
    kind: &str,
) -> ApiResult<bool> {
    let old = assignee_ids(app, table, col, target_id).await?;
    let new_ids: Vec<i64> = new.iter().map(|u| u.id).collect();
    if old == {
        let mut s = new_ids.clone();
        s.sort_unstable();
        s
    } {
        return Ok(false);
    }
    sqlx::query(sqlx::AssertSqlSafe(&*format!(
        "DELETE FROM {table} WHERE {col} = ?"
    )))
    .bind(target_id)
    .execute(&app.db)
    .await?;
    for id in &new_ids {
        sqlx::query(sqlx::AssertSqlSafe(&*format!(
            "INSERT INTO {table} ({col}, user_id) VALUES (?,?)"
        )))
        .bind(target_id)
        .bind(id)
        .execute(&app.db)
        .await?;
    }
    let users = entities::users_by_ids(app, &old).await?;
    let added: Vec<String> = new
        .iter()
        .filter(|u| !old.contains(&u.id))
        .map(|u| format!("@{}", u.username))
        .collect();
    let removed: Vec<String> = old
        .iter()
        .filter(|o| !new_ids.contains(o))
        .filter_map(|o| users.get(o))
        .map(|u| format!("@{}", u.username))
        .collect();
    let mut parts = vec![];
    let verb = if kind == "reviewer" {
        ("requested review from", "removed review request for")
    } else {
        ("assigned to", "unassigned")
    };
    if !added.is_empty() {
        parts.push(format!("{} {}", verb.0, added.join(", ")));
    }
    if !removed.is_empty() {
        parts.push(format!("{} {}", verb.1, removed.join(", ")));
    }
    system_note(
        app,
        ctx.id(),
        target_type,
        target_id,
        actor.id,
        &parts.join(" and "),
    )
    .await?;
    let fresh: Vec<i64> = new
        .iter()
        .filter(|u| !old.contains(&u.id))
        .map(|u| u.id)
        .collect();
    let action = if kind == "reviewer" {
        "review_requested"
    } else {
        "assigned"
    };
    super::add_todos(
        app,
        ctx.id(),
        actor.id,
        target_type,
        target_id,
        action,
        &fresh,
        "",
        None,
    )
    .await?;
    Ok(true)
}

/// Applies label changes (full set) with a system note.
#[allow(clippy::too_many_arguments)]
pub async fn set_labels(
    app: &App,
    ctx: &ProjectCtx,
    table: &str,
    col: &str,
    target_type: &str,
    target_id: i64,
    new: &[i64],
    actor: &User,
) -> ApiResult<bool> {
    let old: Vec<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(&*format!(
        "SELECT label_id FROM {table} WHERE {col} = ?"
    )))
    .bind(target_id)
    .fetch_all(&app.db)
    .await?;
    let added: Vec<i64> = new.iter().filter(|l| !old.contains(l)).copied().collect();
    let removed: Vec<i64> = old.iter().filter(|l| !new.contains(l)).copied().collect();
    if added.is_empty() && removed.is_empty() {
        return Ok(false);
    }
    sqlx::query(sqlx::AssertSqlSafe(&*format!(
        "DELETE FROM {table} WHERE {col} = ?"
    )))
    .bind(target_id)
    .execute(&app.db)
    .await?;
    for l in new {
        sqlx::query(sqlx::AssertSqlSafe(&*format!(
            "INSERT INTO {table} ({col}, label_id) VALUES (?,?)"
        )))
        .bind(target_id)
        .bind(l)
        .execute(&app.db)
        .await?;
    }
    let name = |id: i64| async move {
        sqlx::query_scalar::<_, String>("SELECT name FROM labels WHERE id = ?")
            .bind(id)
            .fetch_optional(&app.db)
            .await
            .ok()
            .flatten()
            .unwrap_or_default()
    };
    let mut parts = vec![];
    if !added.is_empty() {
        let mut n = vec![];
        for a in &added {
            n.push(format!("~\"{}\"", name(*a).await));
        }
        parts.push(format!(
            "added {} label{}",
            n.join(" "),
            if n.len() == 1 { "" } else { "s" }
        ));
    }
    if !removed.is_empty() {
        let mut n = vec![];
        for a in &removed {
            n.push(format!("~\"{}\"", name(*a).await));
        }
        parts.push(format!(
            "removed {} label{}",
            n.join(" "),
            if n.len() == 1 { "" } else { "s" }
        ));
    }
    system_note(
        app,
        ctx.id(),
        target_type,
        target_id,
        actor.id,
        &parts.join(" and "),
    )
    .await?;
    Ok(true)
}

/// Computes the new label set from `labels` / `add_labels` / `remove_labels`.
pub async fn label_update(
    app: &App,
    ctx: &ProjectCtx,
    p: &Params,
    current: Vec<i64>,
) -> ApiResult<Option<Vec<i64>>> {
    if !(p.has("labels") || p.has("add_labels") || p.has("remove_labels")) {
        return Ok(None);
    }
    let mut set = match p.list("labels") {
        Some(l) => label_ids(app, ctx, &l).await?,
        None => current,
    };
    for a in label_ids(app, ctx, &p.list("add_labels").unwrap_or_default()).await? {
        if !set.contains(&a) {
            set.push(a);
        }
    }
    let remove = p.list("remove_labels").unwrap_or_default();
    if !remove.is_empty() {
        let ids: Vec<i64> = {
            let mut v = vec![];
            for n in &remove {
                if let Some(id) = sqlx::query_scalar::<_, i64>(
                    "SELECT id FROM labels WHERE project_id = ? AND name = ?",
                )
                .bind(ctx.id())
                .bind(n)
                .fetch_optional(&app.db)
                .await?
                {
                    v.push(id);
                }
            }
            v
        };
        set.retain(|l| !ids.contains(l));
    }
    Ok(Some(set))
}

pub async fn milestone_note(
    app: &App,
    ctx: &ProjectCtx,
    target_type: &str,
    target_id: i64,
    new: Option<i64>,
    actor: &User,
) -> ApiResult<()> {
    let body = match entities::milestone_by_id(app, new).await? {
        Some(m) => format!("changed milestone to %\"{}\"", m.title),
        None => "removed milestone".to_string(),
    };
    system_note(app, ctx.id(), target_type, target_id, actor.id, &body).await?;
    Ok(())
}

async fn update(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_participate()?;
    check_unsupported(&p)?;
    let user = ctx.user()?.clone();
    let i = load_issue(&app, &ctx, iid).await?;
    let manage = ctx.access >= REPORTER;
    if !manage && i.author_id != user.id {
        return Err(ApiError::forbidden());
    }
    let now = db::now();
    let title = p.text("title").unwrap_or(i.title.clone());
    let description = p.str("description").unwrap_or(i.description.clone());
    if title != i.title {
        system_note(
            &app,
            ctx.id(),
            "Issue",
            i.id,
            user.id,
            &format!("changed title from **{}** to **{}**", i.title, title),
        )
        .await?;
    }
    if description != i.description {
        system_note(
            &app,
            ctx.id(),
            "Issue",
            i.id,
            user.id,
            "changed the description",
        )
        .await?;
        super::mention_todos(
            &app,
            &ctx.project,
            user.id,
            "Issue",
            i.id,
            &description,
            None,
        )
        .await?;
    }
    let due = if p.has("due_date") {
        p.text("due_date")
    } else {
        i.due_date.clone()
    };
    if due.as_deref().is_some_and(|d| !valid_date(d)) {
        return Err(ApiError::param("due_date is invalid"));
    }
    let mut milestone = i.milestone_id;
    let mut locked = i.discussion_locked;
    if manage {
        if p.has("milestone_id") {
            milestone = p.i64("milestone_id")?.filter(|m| *m != 0);
            if let Some(m) = milestone {
                check_milestone(&app, &ctx, m).await?;
            }
            if milestone != i.milestone_id {
                milestone_note(&app, &ctx, "Issue", i.id, milestone, &user).await?;
            }
        }
        if let Some(l) = p.bool("discussion_locked")? {
            locked = l;
        }
        if p.has("assignee_ids") || p.has("assignee_id") {
            let mut ids = p.ids("assignee_ids")?.unwrap_or_default();
            if let Some(a) = p.i64("assignee_id")?.filter(|a| *a != 0) {
                ids = vec![a];
            }
            let users = valid_assignees(&app, &ctx, &ids).await?;
            set_assignees(
                &app,
                &ctx,
                "issue_assignees",
                "issue_id",
                "Issue",
                i.id,
                &users,
                &user,
                "assignee",
            )
            .await?;
        }
        let current: Vec<i64> =
            sqlx::query_scalar("SELECT label_id FROM issue_labels WHERE issue_id = ?")
                .bind(i.id)
                .fetch_all(&app.db)
                .await?;
        if let Some(set) = label_update(&app, &ctx, &p, current).await? {
            set_labels(
                &app,
                &ctx,
                "issue_labels",
                "issue_id",
                "Issue",
                i.id,
                &set,
                &user,
            )
            .await?;
        }
    }
    sqlx::query("UPDATE issues SET title = ?, description = ?, due_date = ?, milestone_id = ?, discussion_locked = ?, updated_at = ? WHERE id = ?")
        .bind(&title)
        .bind(&description)
        .bind(&due)
        .bind(milestone)
        .bind(locked)
        .bind(&now)
        .bind(i.id)
        .execute(&app.db)
        .await?;
    let mut action = "update";
    match p.str("state_event").as_deref() {
        Some("close") if i.state == "opened" => {
            close_issue(&app, &ctx.project, i.id, &user, None).await?;
            action = "close";
        }
        Some("reopen") if i.state == "closed" => {
            sqlx::query("UPDATE issues SET state = 'opened', closed_at = NULL, closed_by_id = NULL, updated_at = ? WHERE id = ?")
                .bind(&now)
                .bind(i.id)
                .execute(&app.db)
                .await?;
            system_note(&app, ctx.id(), "Issue", i.id, user.id, "reopened").await?;
            action = "reopen";
        }
        Some("close" | "reopen") | None => {}
        Some(_) => return Err(ApiError::param("state_event does not have a valid value")),
    }
    if action != "close" {
        crate::webhooks::issue_event(&app, &ctx.project, i.id, Some(&user), action).await?;
    }
    Ok(Json(issue_json(&app, &ctx, iid).await?))
}

/// Closes an issue (also used by merges with `Closes #N`).
pub async fn close_issue(
    app: &App,
    p: &Project,
    issue_id: i64,
    user: &User,
    via: Option<String>,
) -> ApiResult<()> {
    let now = db::now();
    let res = sqlx::query("UPDATE issues SET state = 'closed', closed_at = ?, closed_by_id = ?, updated_at = ? WHERE id = ? AND state = 'opened'")
        .bind(&now)
        .bind(user.id)
        .bind(&now)
        .bind(issue_id)
        .execute(&app.db)
        .await?;
    if res.rows_affected() == 1 {
        let body = match via {
            Some(v) => format!("closed via {v}"),
            None => "closed".into(),
        };
        system_note(app, p.id, "Issue", issue_id, user.id, &body).await?;
        crate::webhooks::issue_event(app, p, issue_id, Some(user), "close").await?;
    }
    Ok(())
}

async fn remove(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(OWNER)?;
    let i = load_issue(&app, &ctx, iid).await?;
    sqlx::query("DELETE FROM notes WHERE noteable_type = 'Issue' AND noteable_id = ?")
        .bind(i.id)
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM discussions WHERE noteable_type = 'Issue' AND noteable_id = ?")
        .bind(i.id)
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM todos WHERE target_type = 'Issue' AND target_id = ?")
        .bind(i.id)
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM issues WHERE id = ?")
        .bind(i.id)
        .execute(&app.db)
        .await?;
    Ok(no_content())
}

// ---- Labels ----

#[derive(sqlx::FromRow)]
struct LabelRow {
    id: i64,
    name: String,
    color: String,
    description: Option<String>,
    priority: Option<i64>,
}

fn text_color(bg: &str) -> &'static str {
    let h = bg.trim_start_matches('#');
    let h = if h.len() == 3 {
        h.chars().flat_map(|c| [c, c]).collect::<String>()
    } else {
        h.to_string()
    };
    let v = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0) as f64;
    let lum = 0.299 * v(0) + 0.587 * v(2) + 0.114 * v(4);
    if lum > 160.0 { "#1F1E24" } else { "#FFFFFF" }
}

fn valid_color(c: &str) -> bool {
    c.starts_with('#') && matches!(c.len(), 4 | 7) && c[1..].chars().all(|x| x.is_ascii_hexdigit())
}

async fn label_json(app: &App, ctx: &ProjectCtx, l: &LabelRow, counts: bool) -> ApiResult<Value> {
    let mut v = json!({
        "id": l.id, "name": l.name, "description": l.description, "text_color": text_color(&l.color),
        "description_html": crate::markdown::render(l.description.as_deref().unwrap_or(""), Some(&ctx.project)),
        "color": l.color, "archived": false, "subscribed": false, "priority": l.priority, "is_project_label": true,
    });
    if counts {
        let c = |sql: &'static str| async move {
            sqlx::query_scalar::<_, i64>(sql)
                .bind(l.id)
                .fetch_one(&app.db)
                .await
        };
        v["open_issues_count"] = json!(c("SELECT COUNT(*) FROM issue_labels x JOIN issues i ON i.id = x.issue_id WHERE x.label_id = ? AND i.state = 'opened'").await?);
        v["closed_issues_count"] = json!(c("SELECT COUNT(*) FROM issue_labels x JOIN issues i ON i.id = x.issue_id WHERE x.label_id = ? AND i.state = 'closed'").await?);
        v["open_merge_requests_count"] = json!(c("SELECT COUNT(*) FROM mr_labels x JOIN merge_requests m ON m.id = x.merge_request_id WHERE x.label_id = ? AND m.state = 'opened'").await?);
    }
    Ok(v)
}

async fn find_label(app: &App, ctx: &ProjectCtx, key: &str) -> ApiResult<LabelRow> {
    let by_id = key.parse::<i64>().ok();
    sqlx::query_as("SELECT id, name, color, description, priority FROM labels WHERE project_id = ? AND (id = ? OR name = ?)")
        .bind(ctx.id())
        .bind(by_id)
        .bind(key)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Label"))
}

async fn list_labels(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let page = p.page()?;
    let search = p.text("search").map(|s| db::like_pattern(&s));
    let rows: Vec<LabelRow> = sqlx::query_as(
        "SELECT id, name, color, description, priority FROM labels WHERE project_id = ? AND (? IS NULL OR name LIKE ? ESCAPE '\\') ORDER BY name LIMIT ? OFFSET ?",
    )
    .bind(ctx.id())
    .bind(&search)
    .bind(&search)
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM labels WHERE project_id = ? AND (? IS NULL OR name LIKE ? ESCAPE '\\')")
        .bind(ctx.id())
        .bind(&search)
        .bind(&search)
        .fetch_one(&app.db)
        .await?;
    let counts = p.flag("with_counts")?;
    let mut items = vec![];
    for l in &rows {
        items.push(label_json(&app, &ctx, l, counts).await?);
    }
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

async fn get_label(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let l = find_label(&app, &ctx, &key).await?;
    Ok(Json(label_json(&app, &ctx, &l, true).await?))
}

async fn create_label(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let name = p.req("name")?;
    let color = p.req("color")?;
    if !valid_color(&color) {
        return Err(ApiError::validation("color", "must be a valid color code"));
    }
    let now = db::now();
    let res = sqlx::query("INSERT INTO labels (project_id, name, color, description, priority, created_at, updated_at) VALUES (?,?,?,?,?,?,?)")
        .bind(ctx.id())
        .bind(name.trim())
        .bind(&color)
        .bind(p.str("description"))
        .bind(p.i64("priority")?)
        .bind(&now)
        .bind(&now)
        .execute(&app.db)
        .await;
    if let Err(e) = res {
        let e = ApiError::from(e);
        return Err(if e.status == axum::http::StatusCode::CONFLICT {
            ApiError::conflict("Label already exists")
        } else {
            e
        });
    }
    let l = find_label(&app, &ctx, name.trim()).await?;
    Ok(created(label_json(&app, &ctx, &l, false).await?))
}

async fn update_label(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, key)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let l = find_label(&app, &ctx, &key).await?;
    let color = p.text("color").unwrap_or(l.color.clone());
    if !valid_color(&color) {
        return Err(ApiError::validation("color", "must be a valid color code"));
    }
    sqlx::query("UPDATE labels SET name = ?, color = ?, description = ?, priority = ?, updated_at = ? WHERE id = ?")
        .bind(p.text("new_name").unwrap_or(l.name.clone()))
        .bind(&color)
        .bind(if p.has("description") { p.str("description") } else { l.description.clone() })
        .bind(if p.has("priority") { p.i64("priority")? } else { l.priority })
        .bind(db::now())
        .bind(l.id)
        .execute(&app.db)
        .await?;
    let l = find_label(&app, &ctx, &l.id.to_string()).await?;
    Ok(Json(label_json(&app, &ctx, &l, false).await?))
}

async fn delete_label(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let l = find_label(&app, &ctx, &key).await?;
    sqlx::query("DELETE FROM labels WHERE id = ?")
        .bind(l.id)
        .execute(&app.db)
        .await?;
    Ok(no_content())
}

// ---- Milestones ----

async fn find_milestone(app: &App, ctx: &ProjectCtx, mid: i64) -> ApiResult<MilestoneRow> {
    sqlx::query_as("SELECT * FROM milestones WHERE project_id = ? AND id = ?")
        .bind(ctx.id())
        .bind(mid)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Milestone"))
}

async fn list_milestones(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let page = p.page()?;
    let mut sql = vec![format!("project_id = {}", ctx.id())];
    let mut binds = vec![];
    match p.str("state").as_deref() {
        Some("active") => sql.push("state = 'active'".into()),
        Some("closed") => sql.push("state = 'closed'".into()),
        None | Some("all") => {}
        Some(_) => return Err(ApiError::param("state does not have a valid value")),
    }
    if let Some(t) = p.text("title") {
        sql.push("title = ?".into());
        binds.push(t);
    }
    if let Some(s) = p.text("search") {
        sql.push("(title LIKE ? ESCAPE '\\' OR description LIKE ? ESCAPE '\\')".into());
        binds.push(db::like_pattern(&s));
        binds.push(db::like_pattern(&s));
    }
    if let Some(iids) = p.ids("iids")? {
        sql.push(format!(
            "iid IN ({})",
            iids.iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",")
        ));
    }
    let where_ = sql.join(" AND ");
    let q_sql = format!(
        "SELECT * FROM milestones WHERE {where_} ORDER BY due_date IS NULL, due_date, id DESC LIMIT ? OFFSET ?"
    );
    let mut q = sqlx::query_as::<_, MilestoneRow>(sqlx::AssertSqlSafe(&*q_sql));
    for b in &binds {
        q = q.bind(b);
    }
    let rows = q
        .bind(page.limit())
        .bind(page.offset())
        .fetch_all(&app.db)
        .await?;
    let c_sql = format!("SELECT COUNT(*) FROM milestones WHERE {where_}");
    let mut cq = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(&*c_sql));
    for b in &binds {
        cq = cq.bind(b);
    }
    let total = cq.fetch_one(&app.db).await?;
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        rows.iter()
            .map(|m| entities::milestone(&app, &ctx.project, m))
            .collect(),
        Some(total),
    ))
}

async fn get_milestone(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, mid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let m = find_milestone(&app, &ctx, mid).await?;
    Ok(Json(entities::milestone(&app, &ctx.project, &m)))
}

async fn create_milestone(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let title = p.req("title")?;
    for k in ["due_date", "start_date"] {
        if p.text(k).is_some_and(|d| !valid_date(&d)) {
            return Err(ApiError::param(format!("{k} is invalid")));
        }
    }
    let now = db::now();
    let mut tx = app.db.begin().await?;
    let iid: i64 = sqlx::query_scalar("UPDATE projects SET milestone_iid_seq = milestone_iid_seq + 1 WHERE id = ? RETURNING milestone_iid_seq")
        .bind(ctx.id())
        .fetch_one(&mut *tx)
        .await?;
    let res = sqlx::query_scalar::<_, i64>(
        "INSERT INTO milestones (project_id, iid, title, description, due_date, start_date, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(ctx.id())
    .bind(iid)
    .bind(title.trim())
    .bind(p.str("description").unwrap_or_default())
    .bind(p.text("due_date"))
    .bind(p.text("start_date"))
    .bind(&now)
    .bind(&now)
    .fetch_one(&mut *tx)
    .await;
    let mid = match res {
        Ok(m) => m,
        Err(e) => {
            let e = ApiError::from(e);
            return Err(if e.status == axum::http::StatusCode::CONFLICT {
                ApiError::bad_request("Milestone title already being used")
            } else {
                e
            });
        }
    };
    tx.commit().await?;
    let m = find_milestone(&app, &ctx, mid).await?;
    Ok(created(entities::milestone(&app, &ctx.project, &m)))
}

async fn update_milestone(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, mid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let m = find_milestone(&app, &ctx, mid).await?;
    let state = match p.str("state_event").as_deref() {
        Some("close") => "closed".to_string(),
        Some("activate") => "active".to_string(),
        None => m.state.clone(),
        Some(_) => return Err(ApiError::param("state_event does not have a valid value")),
    };
    for k in ["due_date", "start_date"] {
        if p.text(k).is_some_and(|d| !valid_date(&d)) {
            return Err(ApiError::param(format!("{k} is invalid")));
        }
    }
    sqlx::query("UPDATE milestones SET title = ?, description = ?, due_date = ?, start_date = ?, state = ?, updated_at = ? WHERE id = ?")
        .bind(p.text("title").unwrap_or(m.title.clone()))
        .bind(p.str("description").unwrap_or(m.description.clone()))
        .bind(if p.has("due_date") { p.text("due_date") } else { m.due_date.clone() })
        .bind(if p.has("start_date") { p.text("start_date") } else { m.start_date.clone() })
        .bind(state)
        .bind(db::now())
        .bind(m.id)
        .execute(&app.db)
        .await?;
    let m = find_milestone(&app, &ctx, mid).await?;
    Ok(Json(entities::milestone(&app, &ctx.project, &m)))
}

async fn delete_milestone(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, mid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let m = find_milestone(&app, &ctx, mid).await?;
    sqlx::query("DELETE FROM milestones WHERE id = ?")
        .bind(m.id)
        .execute(&app.db)
        .await?;
    Ok(no_content())
}
