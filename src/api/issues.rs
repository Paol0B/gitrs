//! Issues, labels and milestones.

use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

use super::notes::{system_note, system_note_tx};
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
        .route("/api/v4/issues_statistics", get(global_statistics))
        .route(
            "/api/v4/projects/{id}/issues_statistics",
            get(project_statistics),
        )
        .route(
            "/api/v4/projects/{id}/milestones/{mid}/issues",
            get(milestone_items),
        )
        .route(
            "/api/v4/projects/{id}/milestones/{mid}/merge_requests",
            get(milestone_items),
        )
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
    let (up, down) = super::awards::votes(app, "Issue", i.id).await?;
    let blocking = super::links::blocking_count(app, i.id).await?;
    Ok(json!({
        "id": i.id, "iid": i.iid, "project_id": p.id, "title": i.title, "description": i.description, "state": i.state,
        "created_at": i.created_at, "updated_at": i.updated_at, "closed_at": i.closed_at,
        "closed_by": entities::user_opt(app, i.closed_by_id.and_then(|c| users.get(&c))),
        "labels": label_names(app, "issue_labels", "issue_id", i.id).await?,
        "milestone": milestone.as_ref().map(|m| entities::milestone(app, p, m)),
        "assignees": assignees_json, "author": entities::user_opt(app, users.get(&i.author_id)), "type": "ISSUE",
        "assignee": assignees_json.first().cloned().unwrap_or(Value::Null),
        "user_notes_count": notes, "merge_requests_count": mr_count, "upvotes": up, "downvotes": down,
        "start_date": null, "due_date": i.due_date, "blocking_issues_count": blocking, "confidential": false, "discussion_locked": i.discussion_locked,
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

/// Filters shared by issue and MR lists. `user_id` is the caller (for `my_reaction_emoji`).
/// `not[...]` negates labels, milestone, assignee, author and reaction filters (E1.11).
#[allow(clippy::too_many_arguments)]
pub async fn common_filters(
    app: &App,
    p: &Params,
    alias: &str,
    labels_table: &str,
    labels_col: &str,
    assignee_table: &str,
    assignee_col: &str,
    user_id: Option<i64>,
) -> ApiResult<Filter> {
    let _ = app;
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
    let cols = (
        alias,
        labels_table,
        labels_col,
        assignee_table,
        assignee_col,
        user_id,
    );
    filters(&mut f, p, cols)?;
    if let Some(Value::Object(n)) = p.value("not") {
        let keys = [
            "labels",
            "milestone",
            "milestone_id",
            "assignee_id",
            "assignee_username",
            "author_id",
            "author_username",
            "my_reaction_emoji",
            "iids",
        ];
        let np = Params::from_map(
            n.iter()
                .filter(|(k, _)| keys.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        );
        let mut neg = Filter {
            sql: vec![],
            binds: vec![],
        };
        filters(&mut neg, &np, cols)?;
        f.sql
            .extend(neg.sql.into_iter().map(|c| format!("NOT ({c})")));
        f.binds.extend(neg.binds);
    }
    Ok(f)
}

type Cols<'a> = (&'a str, &'a str, &'a str, &'a str, &'a str, Option<i64>);

fn filters(f: &mut Filter, p: &Params, cols: Cols) -> ApiResult<()> {
    let (alias, labels_table, labels_col, assignee_table, assignee_col, user_id) = cols;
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
    if let Some(m) = p.str("milestone_id") {
        match m.to_ascii_lowercase().as_str() {
            "none" => f.sql.push(format!("{alias}.milestone_id IS NULL")),
            "any" => f.sql.push(format!("{alias}.milestone_id IS NOT NULL")),
            // The active milestone(s) with the nearest future due date, per project.
            "upcoming" => f.sql.push(format!(
                "{alias}.milestone_id IN (SELECT m1.id FROM milestones m1 WHERE m1.state = 'active' AND m1.due_date > date('now') \
                 AND m1.due_date = (SELECT MIN(m2.due_date) FROM milestones m2 WHERE COALESCE(m2.project_id, -m2.group_id) = COALESCE(m1.project_id, -m1.group_id) AND m2.state = 'active' AND m2.due_date > date('now')))"
            )),
            "started" => f.sql.push(format!(
                "{alias}.milestone_id IN (SELECT id FROM milestones WHERE state = 'active' AND start_date <= date('now'))"
            )),
            _ => return Err(ApiError::param("milestone_id does not have a valid value")),
        }
    }
    if let Some(d) = p.str("due_date").filter(|_| alias == "i") {
        let range = |a: &str, b: &str| {
            format!("{alias}.due_date BETWEEN date('now', {a}) AND date('now', {b})")
        };
        f.sql.push(match d.as_str() {
            "0" | "none" => format!("{alias}.due_date IS NULL"),
            "any" => format!("{alias}.due_date IS NOT NULL"),
            "today" => format!("{alias}.due_date = date('now')"),
            "tomorrow" => format!("{alias}.due_date = date('now', '+1 day')"),
            "overdue" => format!("{alias}.due_date < date('now')"),
            "week" => range("'weekday 0', '-6 days'", "'weekday 0'"),
            "month" => range("'start of month'", "'start of month', '+1 month', '-1 day'"),
            "next_month_and_previous_two_weeks" => {
                range("'-14 days'", "'start of month', '+2 months', '-1 day'")
            }
            _ => return Err(ApiError::param("due_date does not have a valid value")),
        });
    }
    if let (Some(r), Some(uid)) = (p.str("my_reaction_emoji"), user_id) {
        let kind = if alias == "i" {
            "Issue"
        } else {
            "MergeRequest"
        };
        let mine = format!(
            "SELECT 1 FROM award_emoji e WHERE e.awardable_type = '{kind}' AND e.awardable_id = {alias}.id AND e.user_id = {uid}"
        );
        f.sql.push(match r.as_str() {
            "None" | "none" => format!("NOT EXISTS ({mine})"),
            "Any" | "any" => format!("EXISTS ({mine})"),
            name => {
                f.binds.push(name.to_string());
                format!("EXISTS ({mine} AND e.name = ?)")
            }
        });
    }
    Ok(())
}

/// `ORDER BY` of issue and MR lists: GitLab's `order_by` values; `due_date`, the priorities and
/// `relative_position` sort ascending by default, with empty values last.
pub fn order_clause(p: &Params, alias: &str, extra: &[(&str, &'static str)]) -> ApiResult<String> {
    let (kind, labels, col) = if alias == "i" {
        ("Issue", "issue_labels", "issue_id")
    } else {
        ("MergeRequest", "mr_labels", "merge_request_id")
    };
    let mut allowed = vec![
        ("created_at", "created_at"),
        ("updated_at", "updated_at"),
        ("title", "title"),
        ("priority", "priority"),
        ("label_priority", "label_priority"),
        ("milestone_due", "milestone_due"),
        ("popularity", "popularity"),
    ];
    allowed.extend_from_slice(extra);
    let (by, dir) = p.order(&allowed, "created_at")?;
    let asc = if p.has("sort") { dir } else { "ASC" };
    let lp = format!(
        "(SELECT MIN(l.priority) FROM {labels} x JOIN labels l ON l.id = x.label_id WHERE x.{col} = {alias}.id)"
    );
    let md = format!("(SELECT due_date FROM milestones WHERE id = {alias}.milestone_id)");
    Ok(match by {
        "due_date" | "relative_position" => {
            format!("{alias}.{by} IS NULL, {alias}.{by} {asc}, {alias}.id {asc}")
        }
        "label_priority" => format!("{lp} IS NULL, {lp} {asc}, {alias}.id DESC"),
        "priority" => {
            format!("{md} IS NULL, {md} {asc}, {lp} IS NULL, {lp} {asc}, {alias}.id DESC")
        }
        "milestone_due" => format!("{md} IS NULL, {md} {asc}, {alias}.id DESC"),
        "popularity" => format!(
            "(SELECT COUNT(*) FROM award_emoji e WHERE e.awardable_type = '{kind}' AND e.awardable_id = {alias}.id \
             AND e.name IN ('thumbsup', '+1')) {dir}, {alias}.id DESC"
        ),
        c => format!("{alias}.{c} {dir}, {alias}.id {dir}"),
    })
}

/// WHERE clause of issue lists and statistics; `project = None` means across visible projects.
async fn issue_filter(
    app: &App,
    auth: &Auth,
    p: &Params,
    project: Option<&ProjectCtx>,
    search: Option<&str>,
) -> ApiResult<Filter> {
    let mut f = common_filters(
        app,
        p,
        "i",
        "issue_labels",
        "issue_id",
        "issue_assignees",
        "issue_id",
        auth.user.as_ref().map(|u| u.id),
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
            // Set by `GET /groups/:id/issues`: the group's traversal prefix.
            let group = p
                .str("__group")
                .filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit() || c == '/'));
            if let Some(t) = &group {
                f.sql.push(format!("i.project_id IN (SELECT p.id FROM projects p JOIN namespaces x ON x.id = p.namespace_id WHERE x.traversal LIKE '{t}%')"));
            }
            match p.str("scope").as_deref().unwrap_or(if search.is_some() || group.is_some() { "all" } else { "created_by_me" }) {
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
    let f = issue_filter(app, auth, p, project, search).await?;
    let order = order_clause(
        p,
        "i",
        &[
            ("due_date", "due_date"),
            ("relative_position", "relative_position"),
        ],
    )?;
    let where_ = if f.sql.is_empty() {
        "1=1".to_string()
    } else {
        f.sql.join(" AND ")
    };
    let sql = format!("SELECT i.* FROM issues i WHERE {where_} ORDER BY {order} LIMIT ? OFFSET ?");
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

/// `GET /issues_statistics`, `GET P/issues_statistics`: counts with the list filters (state ignored).
pub(super) async fn statistics(
    app: &App,
    auth: &Auth,
    p: &Params,
    project: Option<&ProjectCtx>,
) -> ApiResult<Json<Value>> {
    let mut map = p.map.clone();
    map.remove("state");
    let f = issue_filter(app, auth, &Params::from_map(map), project, None).await?;
    let where_ = if f.sql.is_empty() {
        "1=1".to_string()
    } else {
        f.sql.join(" AND ")
    };
    let sql = format!(
        "SELECT COUNT(*), COALESCE(SUM(i.state = 'opened'), 0), COALESCE(SUM(i.state = 'closed'), 0) FROM issues i WHERE {where_}"
    );
    let mut q = sqlx::query_as::<_, (i64, i64, i64)>(sqlx::AssertSqlSafe(&*sql));
    for b in &f.binds {
        q = q.bind(b);
    }
    let (all, opened, closed) = q.fetch_one(&app.db).await?;
    Ok(Json(
        json!({"statistics": {"counts": {"all": all, "closed": closed, "opened": opened}}}),
    ))
}

async fn global_statistics(
    State(app): State<AppState>,
    auth: Auth,
    p: Params,
) -> ApiResult<Json<Value>> {
    statistics(&app, &auth, &p, None).await
}

async fn project_statistics(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    statistics(&app, &auth, &p, Some(&ctx)).await
}

/// `GET P/milestones/:id/issues` and `…/merge_requests`: the milestone's items, paginated.
async fn milestone_items(
    State(app): State<AppState>,
    auth: Auth,
    uri: axum::http::Uri,
    Path((id, mid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let m = find_milestone(&app, &ctx, mid).await?;
    let mut map = p.map.clone();
    map.insert("milestone".into(), json!(m.title));
    let p = Params::from_map(map);
    if uri.path().ends_with("/merge_requests") {
        super::mrs::list(&app, &auth, &p, Some(&ctx), None).await
    } else {
        list(&app, &auth, &p, Some(&ctx), None).await
    }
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

/// Label names GitLab's filters and id lookups could not tell apart (C24).
pub fn check_label_name(name: &str) -> ApiResult<()> {
    let n = name.trim();
    if n.is_empty()
        || n.contains(',')
        || n.eq_ignore_ascii_case("none")
        || n.eq_ignore_ascii_case("any")
        || n.chars().all(|c| c.is_ascii_digit())
    {
        return Err(ApiError::validation("title", "is invalid"));
    }
    Ok(())
}

/// Resolves label names to ids, creating missing labels (GitLab does so for Reporters+).
pub async fn label_ids(
    tx: &mut sqlx::SqliteConnection,
    project: &crate::models::Project,
    names: &[String],
) -> ApiResult<Vec<i64>> {
    let project_id = project.id;
    let mut out = vec![];
    for n in names {
        // The project's own label wins over a group's of the same name.
        let id: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT id FROM labels WHERE {} AND name = ? ORDER BY project_id IS NULL LIMIT 1",
            project.scope_sql("")
        )))
        .bind(n)
        .fetch_optional(&mut *tx)
        .await?;
        let id = match id {
            Some(id) => id,
            None => {
                check_label_name(n)?;
                let now = db::now();
                let palette = [
                    "#009966", "#8fbc8f", "#3cb371", "#ed9121", "#6699cc", "#dc143c", "#5843ad",
                    "#36454f", "#cd5b45", "#c39953",
                ];
                let color =
                    palette[(crate::crypto::random_bytes::<1>()[0] as usize) % palette.len()];
                sqlx::query_scalar("INSERT INTO labels (project_id, name, color, created_at, updated_at) VALUES (?,?,?,?,?) RETURNING id")
                    .bind(project_id)
                    .bind(n)
                    .bind(color)
                    .bind(&now)
                    .bind(&now)
                    .fetch_one(&mut *tx)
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
    let ok: Option<(i64,)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM milestones WHERE id = ? AND {}",
        ctx.project.scope_sql("")
    )))
    .bind(id)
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
    let (description, cmds) = super::quick::extract(
        &p.str("description").unwrap_or_default(),
        "Issue",
        &ctx,
        user.id,
    );
    let manage = ctx.access >= REPORTER;
    let due = if manage { p.text("due_date") } else { None };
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
    let labels = if manage {
        let l = label_ids(&mut tx, &ctx.project, &p.list("labels").unwrap_or_default()).await?;
        exclusive_scopes(&mut tx, &[], l).await?
    } else {
        vec![]
    };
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
        "",
        &description,
        None,
    )
    .await?;
    crate::webhooks::issue_event(&app, &ctx.project, issue_id, Some(&user), "open").await?;
    if !cmds.is_empty() {
        super::quick::apply(&app, &auth, &ctx, "Issue", iid, &cmds, None).await?;
    }
    Ok(created(issue_json(&app, &ctx, iid).await?))
}

/// Applies assignee changes with a system note inside `tx`. Returns the newly added users
/// (for `assigned` / `review_requested` todos, created by the caller after commit), or None if
/// nothing changed.
#[allow(clippy::too_many_arguments)]
pub async fn set_assignees(
    tx: &mut sqlx::SqliteConnection,
    app: &App,
    ctx: &ProjectCtx,
    table: &str,
    col: &str,
    target_type: &str,
    target_id: i64,
    new: &[User],
    actor: &User,
    kind: &str,
) -> ApiResult<Option<Vec<i64>>> {
    let old: Vec<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(&*format!(
        "SELECT user_id FROM {table} WHERE {col} = ? ORDER BY user_id"
    )))
    .bind(target_id)
    .fetch_all(&mut *tx)
    .await?;
    let new_ids: Vec<i64> = new.iter().map(|u| u.id).collect();
    if old == {
        let mut s = new_ids.clone();
        s.sort_unstable();
        s
    } {
        return Ok(None);
    }
    sqlx::query(sqlx::AssertSqlSafe(&*format!(
        "DELETE FROM {table} WHERE {col} = ?"
    )))
    .bind(target_id)
    .execute(&mut *tx)
    .await?;
    for id in &new_ids {
        sqlx::query(sqlx::AssertSqlSafe(&*format!(
            "INSERT INTO {table} ({col}, user_id) VALUES (?,?)"
        )))
        .bind(target_id)
        .bind(id)
        .execute(&mut *tx)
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
    system_note_tx(
        tx,
        ctx.id(),
        target_type,
        target_id,
        actor.id,
        &parts.join(" and "),
    )
    .await?;
    Ok(Some(
        new.iter()
            .filter(|u| !old.contains(&u.id))
            .map(|u| u.id)
            .collect(),
    ))
}

/// Todos for the users `set_assignees` added (after the transaction is committed).
#[allow(clippy::too_many_arguments)]
pub async fn assignee_todos(
    app: &App,
    ctx: &ProjectCtx,
    target_type: &str,
    target_id: i64,
    fresh: &[i64],
    actor: &User,
    kind: &str,
) -> ApiResult<()> {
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
        fresh,
        "",
        None,
    )
    .await
}

/// Applies label changes (full set) with a system note inside `tx`.
#[allow(clippy::too_many_arguments)]
pub async fn set_labels(
    tx: &mut sqlx::SqliteConnection,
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
    .fetch_all(&mut *tx)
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
    .execute(&mut *tx)
    .await?;
    for l in new {
        sqlx::query(sqlx::AssertSqlSafe(&*format!(
            "INSERT INTO {table} ({col}, label_id) VALUES (?,?)"
        )))
        .bind(target_id)
        .bind(l)
        .execute(&mut *tx)
        .await?;
    }
    let mut parts = vec![];
    for (ids, verb) in [(&added, "added"), (&removed, "removed")] {
        if ids.is_empty() {
            continue;
        }
        let mut n = vec![];
        for a in ids {
            let name: String = sqlx::query_scalar("SELECT name FROM labels WHERE id = ?")
                .bind(a)
                .fetch_optional(&mut *tx)
                .await?
                .unwrap_or_default();
            n.push(format!("~\"{name}\""));
        }
        parts.push(format!(
            "{verb} {} label{}",
            n.join(" "),
            if n.len() == 1 { "" } else { "s" }
        ));
    }
    system_note_tx(
        tx,
        ctx.id(),
        target_type,
        target_id,
        actor.id,
        &parts.join(" and "),
    )
    .await?;
    Ok(true)
}

/// Scoped labels (`scope::value`, scope = text before the last `::`) are exclusive (E1.1): of the
/// labels in `set` sharing a scope, the one added last wins over those already in `current`.
pub async fn exclusive_scopes(
    tx: &mut sqlx::SqliteConnection,
    current: &[i64],
    set: Vec<i64>,
) -> ApiResult<Vec<i64>> {
    let mut names = std::collections::HashMap::new();
    for id in &set {
        let n: String = sqlx::query_scalar("SELECT name FROM labels WHERE id = ?")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        names.insert(*id, n);
    }
    let scope = |id: &i64| names[id].rfind("::").map(|i| names[id][..i].to_string());
    let mut winner = std::collections::HashMap::new();
    for id in set
        .iter()
        .filter(|l| current.contains(l))
        .chain(set.iter().filter(|l| !current.contains(l)))
    {
        if let Some(s) = scope(id) {
            winner.insert(s, *id);
        }
    }
    Ok(set
        .iter()
        .filter(|id| scope(id).is_none_or(|s| winner[&s] == **id))
        .copied()
        .collect())
}

/// Computes the new label set from `labels` / `add_labels` / `remove_labels`.
pub async fn label_update(
    tx: &mut sqlx::SqliteConnection,
    ctx: &ProjectCtx,
    p: &Params,
    current: Vec<i64>,
) -> ApiResult<Option<Vec<i64>>> {
    if !(p.has("labels") || p.has("add_labels") || p.has("remove_labels")) {
        return Ok(None);
    }
    let before = current.clone();
    let mut set = match p.list("labels") {
        Some(l) => label_ids(tx, &ctx.project, &l).await?,
        None => current,
    };
    for a in label_ids(tx, &ctx.project, &p.list("add_labels").unwrap_or_default()).await? {
        if !set.contains(&a) {
            set.push(a);
        }
    }
    for n in &p.list("remove_labels").unwrap_or_default() {
        if let Some(id) =
            sqlx::query_scalar::<_, i64>("SELECT id FROM labels WHERE project_id = ? AND name = ?")
                .bind(ctx.id())
                .bind(n)
                .fetch_optional(&mut *tx)
                .await?
        {
            set.retain(|l| *l != id);
        }
    }
    Ok(Some(exclusive_scopes(tx, &before, set).await?))
}

pub async fn milestone_note(
    tx: &mut sqlx::SqliteConnection,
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
    system_note_tx(tx, ctx.id(), target_type, target_id, actor.id, &body).await?;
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
    // Validate everything before writing anything (C22).
    let title = match p.text("title") {
        Some(t) => t,
        None if p.has("title") => return Err(ApiError::param("title is empty")),
        None => i.title.clone(),
    };
    let (description, cmds) = match p.str("description") {
        Some(d) => {
            let (text, cmds) = super::quick::extract(&d, "Issue", &ctx, i.author_id);
            (text, if user.id == i.author_id { cmds } else { vec![] })
        }
        None => (i.description.clone(), vec![]),
    };
    let due = if manage && p.has("due_date") {
        p.text("due_date")
    } else {
        i.due_date.clone()
    };
    if due.as_deref().is_some_and(|d| !valid_date(d)) {
        return Err(ApiError::param("due_date is invalid"));
    }
    let mut milestone = i.milestone_id;
    let mut locked = i.discussion_locked;
    let mut assignees = None;
    if manage {
        if p.has("milestone_id") {
            milestone = p.i64("milestone_id")?.filter(|m| *m != 0);
            if let Some(m) = milestone {
                check_milestone(&app, &ctx, m).await?;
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
            assignees = Some(valid_assignees(&app, &ctx, &ids).await?);
        }
    }
    let state_event = p.str("state_event");
    if !matches!(state_event.as_deref(), None | Some("close" | "reopen")) {
        return Err(ApiError::param("state_event does not have a valid value"));
    }
    let now = db::now();
    let mut tx = app.db.begin().await?;
    if title != i.title {
        system_note_tx(
            &mut tx,
            ctx.id(),
            "Issue",
            i.id,
            user.id,
            &format!("changed title from **{}** to **{}**", i.title, title),
        )
        .await?;
    }
    if description != i.description {
        let note = system_note_tx(
            &mut tx,
            ctx.id(),
            "Issue",
            i.id,
            user.id,
            "changed the description",
        )
        .await?;
        super::issuable::save_version(
            &mut tx,
            ctx.id(),
            "Issue",
            i.id,
            user.id,
            &i.description,
            note,
        )
        .await?;
    }
    if milestone != i.milestone_id {
        milestone_note(&mut tx, &app, &ctx, "Issue", i.id, milestone, &user).await?;
    }
    if due != i.due_date {
        let body = match due
            .as_deref()
            .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
        {
            Some(d) => format!("changed due date to {}", d.format("%b %-d, %Y")),
            None => "removed due date".into(),
        };
        system_note_tx(&mut tx, ctx.id(), "Issue", i.id, user.id, &body).await?;
    }
    if locked != i.discussion_locked {
        system_note_tx(
            &mut tx,
            ctx.id(),
            "Issue",
            i.id,
            user.id,
            lock_note(locked, "issue"),
        )
        .await?;
    }
    let mut fresh = None;
    if let Some(users) = &assignees {
        fresh = set_assignees(
            &mut tx,
            &app,
            &ctx,
            "issue_assignees",
            "issue_id",
            "Issue",
            i.id,
            users,
            &user,
            "assignee",
        )
        .await?;
    }
    if manage {
        let current: Vec<i64> =
            sqlx::query_scalar("SELECT label_id FROM issue_labels WHERE issue_id = ?")
                .bind(i.id)
                .fetch_all(&mut *tx)
                .await?;
        if let Some(set) = label_update(&mut tx, &ctx, &p, current).await? {
            set_labels(
                &mut tx,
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
        .execute(&mut *tx)
        .await?;
    let mut action = "update";
    match state_event.as_deref() {
        Some("close") if i.state == "opened" => {
            sqlx::query("UPDATE issues SET state = 'closed', closed_at = ?, closed_by_id = ?, updated_at = ? WHERE id = ?")
                .bind(&now)
                .bind(user.id)
                .bind(&now)
                .bind(i.id)
                .execute(&mut *tx)
                .await?;
            system_note_tx(&mut tx, ctx.id(), "Issue", i.id, user.id, "closed").await?;
            action = "close";
        }
        Some("reopen") if i.state == "closed" => {
            sqlx::query("UPDATE issues SET state = 'opened', closed_at = NULL, closed_by_id = NULL, updated_at = ? WHERE id = ?")
                .bind(&now)
                .bind(i.id)
                .execute(&mut *tx)
                .await?;
            system_note_tx(&mut tx, ctx.id(), "Issue", i.id, user.id, "reopened").await?;
            action = "reopen";
        }
        _ => {}
    }
    tx.commit().await?;
    // Acting on an issue resolves one's own todos on it (C05), before new ones are created.
    super::resolve_todos(&app, user.id, "Issue", i.id).await?;
    if let Some(fresh) = fresh {
        assignee_todos(&app, &ctx, "Issue", i.id, &fresh, &user, "assignee").await?;
    }
    if description != i.description {
        super::mention_todos(
            &app,
            &ctx.project,
            user.id,
            "Issue",
            i.id,
            &i.description,
            &description,
            None,
        )
        .await?;
    }
    crate::webhooks::issue_event(&app, &ctx.project, i.id, Some(&user), action).await?;
    if !cmds.is_empty() {
        super::quick::apply(&app, &auth, &ctx, "Issue", iid, &cmds, None).await?;
    }
    Ok(Json(issue_json(&app, &ctx, iid).await?))
}

pub fn lock_note(locked: bool, what: &str) -> &'static str {
    match (locked, what) {
        (true, "issue") => "locked the discussion in this issue",
        (false, "issue") => "unlocked the discussion in this issue",
        (true, _) => "locked the discussion in this merge request",
        (false, _) => "unlocked the discussion in this merge request",
    }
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
        super::resolve_todos(app, user.id, "Issue", issue_id).await?;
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
pub(super) struct LabelRow {
    id: i64,
    #[sqlx(default)]
    group_id: Option<i64>,
    name: String,
    color: String,
    description: Option<String>,
    priority: Option<i64>,
}

pub(super) fn text_color(bg: &str) -> &'static str {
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

pub(super) fn valid_color(c: &str) -> bool {
    c.starts_with('#') && matches!(c.len(), 4 | 7) && c[1..].chars().all(|x| x.is_ascii_hexdigit())
}

pub(super) async fn label_json(
    app: &App,
    ctx: &ProjectCtx,
    l: &LabelRow,
    counts: bool,
) -> ApiResult<Value> {
    let mut v = json!({
        "id": l.id, "name": l.name, "description": l.description, "text_color": text_color(&l.color),
        "description_html": crate::markdown::render(l.description.as_deref().unwrap_or(""), Some(&ctx.project)),
        "color": l.color, "archived": false, "subscribed": false, "priority": l.priority, "is_project_label": l.group_id.is_none(),
    });
    if counts {
        // A group label is used in other projects too: only this project's uses are counted.
        let c = |sql: &'static str| async move {
            sqlx::query_scalar::<_, i64>(sql)
                .bind(l.id)
                .bind(ctx.id())
                .fetch_one(&app.db)
                .await
        };
        v["open_issues_count"] = json!(c("SELECT COUNT(*) FROM issue_labels x JOIN issues i ON i.id = x.issue_id WHERE x.label_id = ? AND i.project_id = ? AND i.state = 'opened'").await?);
        v["closed_issues_count"] = json!(c("SELECT COUNT(*) FROM issue_labels x JOIN issues i ON i.id = x.issue_id WHERE x.label_id = ? AND i.project_id = ? AND i.state = 'closed'").await?);
        v["open_merge_requests_count"] = json!(c("SELECT COUNT(*) FROM mr_labels x JOIN merge_requests m ON m.id = x.merge_request_id WHERE x.label_id = ? AND m.project_id = ? AND m.state = 'opened'").await?);
    }
    Ok(v)
}

/// A label by id or name: the project's own, or (`inherited`) also its groups' for reading.
async fn find_label(
    app: &App,
    ctx: &ProjectCtx,
    key: &str,
    inherited: bool,
) -> ApiResult<LabelRow> {
    let by_id = key.parse::<i64>().ok();
    let scope = if inherited {
        ctx.project.scope_sql("")
    } else {
        format!("project_id = {}", ctx.id())
    };
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, group_id, name, color, description, priority FROM labels WHERE {scope} AND (id = ? OR name = ?) ORDER BY project_id IS NULL LIMIT 1"
    )))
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
    // Labels of the groups above are listed too, unless `include_ancestor_groups=false`.
    let scope = if p.bool("include_ancestor_groups")?.unwrap_or(true) {
        ctx.project.scope_sql("")
    } else {
        format!("project_id = {}", ctx.id())
    };
    let rows: Vec<LabelRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, group_id, name, color, description, priority FROM labels WHERE {scope} AND (? IS NULL OR name LIKE ? ESCAPE '\\') ORDER BY name LIMIT ? OFFSET ?"
    )))
    .bind(&search)
    .bind(&search)
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM labels WHERE {scope} AND (? IS NULL OR name LIKE ? ESCAPE '\\')"
    )))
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
    let l = find_label(&app, &ctx, &key, true).await?;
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
    check_label_name(&name)?;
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
    let l = find_label(&app, &ctx, name.trim(), false).await?;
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
    let l = find_label(&app, &ctx, &key, false).await?;
    if let Some(n) = p.text("new_name") {
        check_label_name(&n)?;
    }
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
    let l = find_label(&app, &ctx, &l.id.to_string(), false).await?;
    Ok(Json(label_json(&app, &ctx, &l, false).await?))
}

async fn delete_label(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let l = find_label(&app, &ctx, &key, false).await?;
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
    let ancestors = p.flag("include_ancestors")? || p.flag("include_parent_milestones")?;
    let mut sql = vec![if ancestors {
        ctx.project.scope_sql("")
    } else {
        format!("project_id = {}", ctx.id())
    }];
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
    check_milestone_dates(&p, None, None)?;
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

/// Valid dates, and a start that is not after the due date (C28).
pub(super) fn check_milestone_dates(
    p: &Params,
    start: Option<&str>,
    due: Option<&str>,
) -> ApiResult<()> {
    for k in ["due_date", "start_date"] {
        if p.text(k).is_some_and(|d| !valid_date(&d)) {
            return Err(ApiError::param(format!("{k} is invalid")));
        }
    }
    let pick = |k: &str, old: Option<&str>| {
        if p.has(k) {
            p.text(k)
        } else {
            old.map(str::to_string)
        }
    };
    if let (Some(s), Some(d)) = (pick("start_date", start), pick("due_date", due))
        && s > d
    {
        return Err(ApiError::validation(
            "due_date",
            "must be greater than start date",
        ));
    }
    Ok(())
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
    check_milestone_dates(&p, m.start_date.as_deref(), m.due_date.as_deref())?;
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
