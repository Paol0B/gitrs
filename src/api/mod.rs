//! GitLab REST API v4 subset (Appendix A of the spec).

pub mod approvals;
pub mod awards;
pub mod boards;
pub mod ci;
pub mod code;
mod files;
pub mod forks;
pub mod groups;
#[cfg(test)]
mod hardening_ci_tests;
#[cfg(test)]
mod hardening_tests;
pub mod identity;
pub mod issuable;
pub mod issues;
pub mod links;
pub mod mirrors;
pub mod mr_ops;
pub mod mrs;
pub mod notes;
pub mod packages;
pub mod project_runners;
pub mod projects;
pub mod quick;
pub mod releases;
pub mod repository;
pub mod review;
pub mod schedules;
#[cfg(test)]
mod security_tests;
pub mod snippets;
#[cfg(test)]
pub(crate) mod tests;
pub mod wiki;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::auth::{Auth, Via};
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::models::{NAMESPACE_COLS, Namespace, PROJECT_SELECT, Project, User};
use crate::params::{Params, paginated};
use crate::perm;
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v4/version", get(version))
        .route("/api/v4/markdown", post(markdown))
        .route("/api/v4/search", get(search))
        .route("/api/v4/user", get(current_user))
        .route("/api/v4/personal_access_tokens", get(list_tokens))
        .route("/api/v4/personal_access_tokens/self", get(token_self))
        .route("/api/v4/personal_access_tokens/{id}", delete(revoke_token))
        .route("/api/v4/users", get(list_users))
        .route("/api/v4/users/{id}", get(get_user))
        .route("/api/v4/users/{id}/projects", get(user_projects))
        .route("/api/v4/namespaces", get(list_namespaces))
        .route("/api/v4/namespaces/{id}", get(get_namespace))
        .route("/api/v4/todos", get(list_todos))
        .route("/api/v4/todos/mark_as_done", post(mark_all_done))
        .route("/api/v4/todos/{id}/mark_as_done", post(mark_done))
        .route("/-/todos/snoozed", get(snoozed_todos))
        .route("/-/todos/{id}/{action}", post(todo_action))
        .route("/api/v4/projects/{id}/issues/{iid}/todo", post(mark_todo))
        .route(
            "/api/v4/projects/{id}/merge_requests/{iid}/todo",
            post(mark_todo),
        )
        .merge(projects::router())
        .merge(repository::router())
        .merge(issues::router())
        .merge(notes::router())
        .merge(mrs::router())
        .merge(ci::router())
        .merge(releases::router())
        .merge(awards::router())
        .merge(issuable::router())
        .merge(links::router())
        .merge(boards::router())
        .merge(identity::router())
        .merge(mr_ops::router())
        .merge(review::router())
        .merge(approvals::router())
        .merge(code::router())
        .merge(forks::router())
        .merge(mirrors::router())
        .merge(schedules::router())
        .merge(project_runners::router())
        .merge(crate::ci::reports::router())
        .merge(crate::ci::deploy::router())
        .merge(groups::router())
        .merge(wiki::router())
        .merge(snippets::router())
        .merge(crate::registry::api::router())
        .merge(packages::router())
}

pub async fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({"error": "404 Not Found"})),
    )
        .into_response()
}

pub fn created(v: Value) -> Response {
    (StatusCode::CREATED, Json(v)).into_response()
}

pub fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

/// GitLab's 202 for deletions it carries out (`{"message": "202 Accepted"}`).
pub fn accepted() -> Response {
    (
        StatusCode::ACCEPTED,
        Json(json!({"message": "202 Accepted"})),
    )
        .into_response()
}

async fn version(auth: Auth) -> ApiResult<Json<Value>> {
    auth.user()?;
    Ok(Json(
        json!({"version": crate::VERSION, "revision": crate::REVISION, "kas": {"enabled": false, "externalUrl": null, "externalK8sProxyUrl": null, "version": null}, "enterprise": false}),
    ))
}

async fn markdown(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    let text = p
        .str("text")
        .ok_or_else(|| ApiError::param("text is missing"))?;
    let project = match p.str("project") {
        Some(path) => Some(perm::project_ctx(&app, &auth, &path).await?.project),
        None => None,
    };
    Ok(created(
        json!({"html": crate::markdown::render(&text, project.as_ref())}),
    ))
}

async fn current_user(State(app): State<AppState>, auth: Auth) -> ApiResult<Json<Value>> {
    let u = auth.user()?;
    Ok(Json(entities::user_self(&app, u).await?))
}

#[derive(sqlx::FromRow)]
pub struct TokenRow {
    pub id: i64,
    pub user_id: i64,
    pub name: String,
    pub scopes: String,
    pub revoked: bool,
    pub expires_at: Option<String>,
    pub created_at: String,
    pub last_used_at: Option<String>,
}

pub fn token_json(t: &TokenRow) -> Value {
    let expired = t
        .expires_at
        .as_deref()
        .is_some_and(|e| e <= db::today().as_str());
    json!({
        "id": t.id, "name": t.name, "revoked": t.revoked, "created_at": t.created_at, "description": null,
        "scopes": serde_json::from_str::<Value>(&t.scopes).unwrap_or(json!([])), "user_id": t.user_id,
        "last_used_at": t.last_used_at, "last_used_ips": [], "active": !t.revoked && !expired, "expires_at": t.expires_at,
    })
}

async fn list_tokens(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    let u = auth.user()?;
    let page = p.page()?;
    let user_id = match p.i64("user_id")? {
        Some(id) if id != u.id => {
            auth.admin()?;
            id
        }
        _ => u.id,
    };
    let mut filter = String::new();
    match p.str("state").as_deref() {
        Some("active") => {
            filter.push_str(" AND revoked = 0 AND (expires_at IS NULL OR expires_at > date('now'))")
        }
        Some("inactive") => filter.push_str(" AND (revoked = 1 OR expires_at <= date('now'))"),
        _ => {}
    }
    if let Some(r) = p.bool("revoked")? {
        filter.push_str(if r {
            " AND revoked = 1"
        } else {
            " AND revoked = 0"
        });
    }
    let rows: Vec<TokenRow> = sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
        "SELECT id, user_id, name, scopes, revoked, expires_at, created_at, last_used_at FROM personal_access_tokens WHERE user_id = ?{filter} ORDER BY id LIMIT ? OFFSET ?"
    )))
    .bind(user_id)
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let (total,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
        "SELECT COUNT(*) FROM personal_access_tokens WHERE user_id = ?{filter}"
    )))
    .bind(user_id)
    .fetch_one(&app.db)
    .await?;
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        rows.iter().map(token_json).collect(),
        Some(total),
    ))
}

async fn token_self(State(app): State<AppState>, auth: Auth) -> ApiResult<Json<Value>> {
    let Via::Token { id, .. } = auth.via else {
        return Err(ApiError::unauthorized());
    };
    let row: TokenRow = sqlx::query_as("SELECT id, user_id, name, scopes, revoked, expires_at, created_at, last_used_at FROM personal_access_tokens WHERE id = ?")
        .bind(id)
        .fetch_one(&app.db)
        .await?;
    Ok(Json(token_json(&row)))
}

async fn revoke_token(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let u = auth.user()?;
    let owner: Option<(i64,)> =
        sqlx::query_as("SELECT user_id FROM personal_access_tokens WHERE id = ?")
            .bind(id)
            .fetch_optional(&app.db)
            .await?;
    match owner {
        Some((o,)) if o == u.id || u.is_admin => {
            sqlx::query("UPDATE personal_access_tokens SET revoked = 1 WHERE id = ?")
                .bind(id)
                .execute(&app.db)
                .await?;
            Ok(no_content())
        }
        _ => Err(ApiError::not_found("Personal access token")),
    }
}

async fn list_users(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    auth.user()?;
    let page = p.page()?;
    let mut filter = String::from("state != 'pending'");
    let mut binds: Vec<String> = vec![];
    if let Some(u) = p.text("username") {
        filter.push_str(" AND username = ? COLLATE NOCASE");
        binds.push(u);
    }
    if let Some(s) = p.text("search") {
        filter.push_str(" AND (username LIKE ? ESCAPE '\\' OR name LIKE ? ESCAPE '\\' OR public_email LIKE ? ESCAPE '\\')");
        let pat = db::like_pattern(&s);
        binds.extend([pat.clone(), pat.clone(), pat]);
    }
    if p.flag("active")? {
        filter.push_str(" AND state = 'active'");
    }
    if p.flag("blocked")? {
        filter.push_str(" AND state = 'blocked'");
    }
    let (col, dir) = p.order(
        &[
            ("id", "id"),
            ("name", "name"),
            ("username", "username"),
            ("created_at", "created_at"),
        ],
        "id",
    )?;
    let sql = format!("SELECT * FROM users WHERE {filter} ORDER BY {col} {dir} LIMIT ? OFFSET ?");
    let mut q = sqlx::query_as::<_, User>(sqlx::AssertSqlSafe(&*sql));
    for b in &binds {
        q = q.bind(b);
    }
    let users = q
        .bind(page.limit())
        .bind(page.offset())
        .fetch_all(&app.db)
        .await?;
    let csql = format!("SELECT COUNT(*) FROM users WHERE {filter}");
    let mut cq = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(&*csql));
    for b in &binds {
        cq = cq.bind(b);
    }
    let total = cq.fetch_one(&app.db).await?;
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        users
            .iter()
            .map(|u| entities::user_basic(&app, u))
            .collect(),
        Some(total),
    ))
}

pub(crate) async fn find_user(app: &App, id: &str) -> ApiResult<User> {
    let u = match id.parse::<i64>() {
        Ok(n) => crate::auth::user_by_id(app, n).await?,
        Err(_) => crate::auth::user_by_username(app, id).await?,
    };
    u.filter(|u| u.state != "pending")
        .ok_or_else(|| ApiError::not_found("User"))
}

async fn get_user(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.user()?;
    let u = find_user(&app, &id).await?;
    Ok(Json(entities::user_profile(&app, &u)))
}

/// Project list query shared by `/projects` and `/users/:id/projects`.
pub async fn project_list(
    app: &App,
    auth: &Auth,
    p: &Params,
    owner: Option<i64>,
) -> ApiResult<Response> {
    let page = p.page()?;
    let user = auth.user.as_ref();
    let mut filter = vec![perm::visibility_filter(user)];
    if let Via::Mcp {
        projects: Some(ids),
        ..
    } = &auth.via
    {
        let ids: Vec<String> = ids.iter().map(i64::to_string).collect();
        filter.push(format!("p.id IN ({})", ids.join(",")));
    }
    // A job acts for the user who started it, whose other projects are none of its business.
    let user = match auth.via {
        Via::Job { project_id, .. } => {
            filter.push(format!("p.id = {project_id}"));
            None
        }
        _ => user,
    };
    let mut binds: Vec<String> = vec![];
    if let Some(o) = owner {
        filter.push(format!(
            "p.namespace_id = (SELECT id FROM namespaces WHERE user_id = {o})"
        ));
    }
    // Set by `GET P/forks`.
    // Set by `GET /groups/:id/projects`: the group's id and traversal.
    if let (Some(g), Some(t)) = (
        p.i64("__group")?,
        p.str("__group_traversal")
            .filter(|t| t.chars().all(|c| c.is_ascii_digit() || c == '/')),
    ) {
        filter.push(if p.flag("include_subgroups")? {
            format!("p.namespace_id IN (SELECT id FROM namespaces WHERE traversal LIKE '{t}%')")
        } else {
            format!("p.namespace_id = {g}")
        });
    }
    if let Some(f) = p.i64("__forked_from")? {
        filter.push(format!("p.forked_from_id = {f}"));
    }
    // Set by `GET /-/users/:id/member_projects`.
    if let Some(m) = p.i64("__member_of")? {
        filter.push(format!(
            "p.namespace_id != (SELECT id FROM namespaces WHERE user_id = {m}) AND {}",
            perm::membership_filter(m)
        ));
    }
    if p.flag("owned")? {
        let u = auth.user()?;
        filter.push(perm::access_filter(u.id, crate::models::OWNER));
    }
    if p.flag("membership")? {
        let u = auth.user()?;
        filter.push(perm::membership_filter(u.id));
    }
    if let Some(v) = p.str("visibility") {
        if !matches!(v.as_str(), "public" | "internal" | "private") {
            return Err(ApiError::param("visibility does not have a valid value"));
        }
        filter.push("p.visibility = ?".into());
        binds.push(v);
    }
    if let Some(s) = p.text("search") {
        let in_ns = p.flag("search_namespaces")?;
        filter.push(if in_ns {
            "(p.name LIKE ? ESCAPE '\\' OR p.path LIKE ? ESCAPE '\\' OR p.description LIKE ? ESCAPE '\\' OR n.full_path LIKE ? ESCAPE '\\')".into()
        } else {
            "(p.name LIKE ? ESCAPE '\\' OR p.path LIKE ? ESCAPE '\\' OR p.description LIKE ? ESCAPE '\\')".into()
        });
        let pat = db::like_pattern(&s);
        binds.extend([pat.clone(), pat.clone(), pat.clone()]);
        if in_ns {
            binds.push(pat);
        }
    }
    if let Some(level) = p.i64("min_access_level")? {
        let u = auth.user()?;
        filter.push(perm::access_filter(u.id, level));
    }
    let (col, dir) = p.order(
        &[
            ("id", "p.id"),
            ("name", "p.name"),
            ("path", "p.path"),
            ("created_at", "p.created_at"),
            ("updated_at", "p.updated_at"),
            ("last_activity_at", "p.last_activity_at"),
        ],
        "p.created_at",
    )?;
    let where_ = filter.join(" AND ");
    let sql = format!(
        "{PROJECT_SELECT} WHERE {where_} ORDER BY {col} {dir}, p.id {dir} LIMIT ? OFFSET ?"
    );
    let mut q = sqlx::query_as::<_, Project>(sqlx::AssertSqlSafe(&*sql));
    for b in &binds {
        q = q.bind(b);
    }
    let projects = q
        .bind(page.limit())
        .bind(page.offset())
        .fetch_all(&app.db)
        .await?;
    let csql = format!(
        "SELECT COUNT(*) FROM projects p JOIN namespaces n ON n.id = p.namespace_id WHERE {where_}"
    );
    let mut cq = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(&*csql));
    for b in &binds {
        cq = cq.bind(b);
    }
    let total = cq.fetch_one(&app.db).await?;
    let simple = p.flag("simple")?;
    let mut items = vec![];
    for pr in &projects {
        if simple {
            let web = entities::project_url(app, pr);
            items.push(json!({
                "id": pr.id, "description": pr.description, "name": pr.name, "name_with_namespace": pr.full_name(),
                "path": pr.path, "path_with_namespace": pr.full_path(), "created_at": pr.created_at,
                "default_branch": pr.default_branch, "tag_list": [], "topics": [], "ssh_url_to_repo": null,
                "http_url_to_repo": format!("{web}.git"), "web_url": web, "readme_url": null, "forks_count": 0,
                "avatar_url": crate::avatars::project_url(app, pr), "star_count": 0, "last_activity_at": pr.last_activity_at, "visibility": pr.visibility,
                "namespace": entities::namespace_of(app, pr),
            }));
            continue;
        }
        let level = match user {
            Some(u) => perm::member_level(app, pr, u.id).await?,
            None => None,
        };
        let mut x = entities::project_extras(app, pr, level, true).await?;
        projects::hide_origin(app, user, &mut x).await?;
        items.push(entities::project(app, pr, &x));
    }
    Ok(paginated(
        &app.cfg.external_url,
        p,
        page,
        items,
        Some(total),
    ))
}

async fn user_projects(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let u = find_user(&app, &id).await?;
    project_list(&app, &auth, &p, Some(u.id)).await
}

/// `GET /namespaces`: the caller's personal namespace and the groups they belong to (all of them
/// for administrators).
async fn list_namespaces(
    State(app): State<AppState>,
    auth: Auth,
    p: Params,
) -> ApiResult<Response> {
    let u = auth.user()?;
    let page = p.page()?;
    let mut filter = vec![
        "(n.user_id IS NULL OR (SELECT state FROM users WHERE id = n.user_id) != 'pending')"
            .to_string(),
    ];
    if !u.is_admin {
        filter.push(format!(
            "(n.user_id = {id} OR (n.kind = 'group' AND EXISTS (SELECT 1 FROM group_members gm WHERE gm.user_id = {id} AND (gm.expires_at IS NULL OR gm.expires_at > date('now')) AND instr(n.traversal, '/' || gm.namespace_id || '/') > 0)))",
            id = u.id
        ));
    }
    if p.flag("owned_only")? {
        filter.push(format!(
            "(n.user_id = {id} OR EXISTS (SELECT 1 FROM group_members gm WHERE gm.user_id = {id} AND gm.access_level >= 50 AND (gm.expires_at IS NULL OR gm.expires_at > date('now')) AND instr(n.traversal, '/' || gm.namespace_id || '/') > 0))",
            id = u.id
        ));
    }
    if p.flag("top_level_only")? {
        filter.push("n.parent_id IS NULL".into());
    }
    let search = p.text("search").map(|s| db::like_pattern(&s));
    if search.is_some() {
        filter.push("(n.path LIKE ?1 ESCAPE '\\' OR n.name LIKE ?1 ESCAPE '\\' OR n.full_path LIKE ?1 ESCAPE '\\')".into());
    }
    let where_ = filter.join(" AND ");
    let mut q = sqlx::query_as::<_, Namespace>(sqlx::AssertSqlSafe(format!(
        "SELECT {NAMESPACE_COLS} FROM namespaces n WHERE {where_} ORDER BY n.kind DESC, n.full_path LIMIT {} OFFSET {}",
        page.limit(),
        page.offset()
    )));
    let mut cq = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM namespaces n WHERE {where_}"
    )));
    if let Some(s) = &search {
        q = q.bind(s);
        cq = cq.bind(s);
    }
    let rows = q.fetch_all(&app.db).await?;
    let total = cq.fetch_one(&app.db).await?;
    let mut items = vec![];
    for n in &rows {
        items.push(namespace_full(&app, u, n).await?);
    }
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

/// The avatar of a namespace: its user's, or the group's.
pub async fn namespace_avatar(app: &App, n: &Namespace) -> ApiResult<Value> {
    Ok(match n.user_id {
        Some(uid) => crate::auth::user_by_id(app, uid)
            .await?
            .map(|u| crate::avatars::user_url(app, &u))
            .unwrap_or(Value::Null),
        None => crate::avatars::group_url(app, n),
    })
}

async fn namespace_full(app: &App, me: &User, n: &Namespace) -> ApiResult<Value> {
    let mut v = entities::namespace_json(app, n, namespace_avatar(app, n).await?);
    let members: i64 = if n.is_group() {
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(DISTINCT m.user_id) FROM group_members m JOIN namespaces g ON g.id = m.namespace_id WHERE g.traversal LIKE ? AND {}",
            perm::group_visibility_filter(Some(me))
        )))
            .bind(format!("{}%", n.traversal))
            .fetch_one(&app.db)
            .await?
    } else {
        1
    };
    v["members_count_with_descendants"] = json!(members);
    v["root_repository_size"] = Value::Null;
    v["projects_count"] = Value::Null;
    v["plan"] = Value::Null;
    v["trial"] = json!(false);
    Ok(v)
}

async fn get_namespace(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let me = auth.user()?;
    let n = perm::find_namespace(&app, &id)
        .await?
        .ok_or_else(|| ApiError::not_found("Namespace"))?;
    let visible = me.is_admin
        || n.user_id == Some(me.id)
        || (n.is_group() && perm::group_ctx_for(&app, &auth, n.clone()).await.is_ok());
    if !visible {
        return Err(ApiError::not_found("Namespace"));
    }
    let mut v = namespace_full(&app, me, &n).await?;
    let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM projects p WHERE p.namespace_id = ? AND {}",
        perm::visibility_filter(Some(me))
    )))
    .bind(n.id)
    .fetch_one(&app.db)
    .await?;
    v["projects_count"] = json!(count);
    Ok(Json(v))
}

async fn search(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    auth.user()?;
    let scope = p.req("scope")?;
    let term = p.req("search")?;
    let mut p2 = p.clone();
    // `scope` here selects the resource; the issue/MR lists have their own `scope` parameter.
    p2.map.remove("scope");
    match scope.as_str() {
        "projects" => {
            p2.map.insert("search".into(), json!(term));
            project_list(&app, &auth, &p2, None).await
        }
        "issues" => issues::list(&app, &auth, &p2, None, Some(&term)).await,
        "merge_requests" => mrs::list(&app, &auth, &p2, None, Some(&term)).await,
        _ => Err(ApiError::param("scope does not have a valid value")),
    }
}

// ---- Todos ----

#[derive(sqlx::FromRow)]
struct TodoRow {
    id: i64,
    project_id: i64,
    author_id: i64,
    target_type: String,
    target_id: i64,
    action_name: String,
    note_id: Option<i64>,
    body: String,
    state: String,
    snoozed_until: Option<String>,
    created_at: String,
    updated_at: String,
}

const TODO_COLS: &str = "id, project_id, author_id, target_type, target_id, action_name, note_id, body, state, snoozed_until, created_at, updated_at";

/// WHERE clause of a user's todo list: `state`, `type`, `action`, `project_id`, `author_id`, only
/// visible projects, and snoozed todos only in the snoozed list (E1.13).
fn todo_filter(u: &User, p: &Params, snoozed: bool) -> ApiResult<String> {
    let mut filter = format!("user_id = {}", u.id);
    let state = p.str("state").unwrap_or_else(|| "pending".into());
    if snoozed {
        filter.push_str(&format!(
            " AND state = 'pending' AND snoozed_until > '{}'",
            db::now()
        ));
    } else {
        if state != "all" {
            filter.push_str(if state == "done" {
                " AND state = 'done'"
            } else {
                " AND state = 'pending'"
            });
        }
        filter.push_str(&format!(
            " AND (snoozed_until IS NULL OR snoozed_until <= '{}')",
            db::now()
        ));
    }
    if let Some(t) = p.str("type") {
        match t.as_str() {
            "Issue" | "MergeRequest" => filter.push_str(&format!(" AND target_type = '{t}'")),
            _ => return Err(ApiError::param("type does not have a valid value")),
        }
    }
    if let Some(a) = p.str("action") {
        if !a.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
            return Err(ApiError::param("action does not have a valid value"));
        }
        filter.push_str(&format!(" AND action_name = '{a}'"));
    }
    if let Some(id) = p.i64("project_id")? {
        filter.push_str(&format!(" AND project_id = {id}"));
    }
    if let Some(id) = p.i64("author_id")? {
        filter.push_str(&format!(" AND author_id = {id}"));
    }
    // Only projects the user still sees (merge requests: whose code they read), so that X-Total
    // matches the rows (C03).
    filter.push_str(&format!(
        " AND project_id IN (SELECT p.id FROM projects p WHERE {}) \
         AND (target_type != 'MergeRequest' OR project_id IN (SELECT p.id FROM projects p WHERE {}))",
        perm::visibility_filter(Some(u)),
        perm::code_filter(Some(u))
    ));
    Ok(filter)
}

async fn list_todos(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    todo_list(&app, &auth, &p, false).await
}

/// `GET /-/todos/snoozed`: pending todos whose snooze has not expired.
async fn snoozed_todos(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    todo_list(&app, &auth, &p, true).await
}

async fn todo_list(app: &App, auth: &Auth, p: &Params, snoozed: bool) -> ApiResult<Response> {
    let u = auth.user()?;
    let page = p.page()?;
    let filter = todo_filter(u, p, snoozed)?;
    let dir = if p.str("sort").as_deref() == Some("asc") {
        "ASC"
    } else {
        "DESC"
    };
    let rows: Vec<TodoRow> = sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
        "SELECT {TODO_COLS} FROM todos WHERE {filter} ORDER BY id {dir} LIMIT ? OFFSET ?"
    )))
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let (total,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
        "SELECT COUNT(*) FROM todos WHERE {filter}"
    )))
    .fetch_one(&app.db)
    .await?;
    let mut items = vec![];
    for t in &rows {
        if let Some(mut v) = todo_json(app, auth, t).await? {
            if snoozed {
                v["snoozed_until"] = json!(t.snoozed_until);
            }
            items.push(v);
        }
    }
    Ok(paginated(
        &app.cfg.external_url,
        p,
        page,
        items,
        Some(total),
    ))
}

async fn todo_json(app: &App, auth: &Auth, t: &TodoRow) -> ApiResult<Option<Value>> {
    let Some(project) = crate::events::load_project(app, t.project_id).await? else {
        return Ok(None);
    };
    let ctx = match perm::ctx_for(app, auth, project).await {
        Ok(c) => c,
        Err(_) => return Ok(None),
    };
    if t.target_type == "MergeRequest" && !ctx.can_read_code() {
        return Ok(None);
    }
    let author = crate::auth::user_by_id(app, t.author_id).await?;
    let web = entities::project_url(app, &ctx.project);
    let anchor = t.note_id.map(|n| format!("#note_{n}")).unwrap_or_default();
    let (target, url) = if t.target_type == "Issue" {
        let iid: Option<i64> = sqlx::query_scalar("SELECT iid FROM issues WHERE id = ?")
            .bind(t.target_id)
            .fetch_optional(app.db())
            .await?;
        let Some(iid) = iid else { return Ok(None) };
        (
            issues::issue_json(app, &ctx, iid).await?,
            format!("{web}/-/issues/{iid}{anchor}"),
        )
    } else {
        let iid: Option<i64> = sqlx::query_scalar("SELECT iid FROM merge_requests WHERE id = ?")
            .bind(t.target_id)
            .fetch_optional(app.db())
            .await?;
        let Some(iid) = iid else { return Ok(None) };
        (
            mrs::mr_json(app, &ctx, iid, false).await?,
            format!("{web}/-/merge_requests/{iid}{anchor}"),
        )
    };
    Ok(Some(json!({
        "id": t.id, "project": entities::project_identity(&ctx.project), "group": null,
        "author": entities::user_opt(app, author.as_ref()), "action_name": t.action_name, "target_type": t.target_type,
        "target": target, "target_url": url, "body": t.body, "state": t.state, "created_at": t.created_at, "updated_at": t.updated_at,
    })))
}

async fn mark_done(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let u = auth.user()?;
    let t: Option<TodoRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {TODO_COLS} FROM todos WHERE id = ? AND user_id = ?"
    )))
    .bind(id)
    .bind(u.id)
    .fetch_optional(&app.db)
    .await?;
    let Some(_) = t else {
        return Err(ApiError::not_found("Todo"));
    };
    sqlx::query("UPDATE todos SET state = 'done', updated_at = ? WHERE id = ?")
        .bind(db::now())
        .bind(id)
        .execute(&app.db)
        .await?;
    let t: TodoRow = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {TODO_COLS} FROM todos WHERE id = ?"
    )))
    .bind(id)
    .fetch_one(&app.db)
    .await?;
    let v = todo_json(&app, &auth, &t)
        .await?
        .unwrap_or(json!({"id": id, "state": "done"}));
    Ok(created(v))
}

/// `POST /todos/mark_as_done`; gitrs also honours the list filters (`type`, `action`, `project_id`,
/// `author_id`) so "Mark all as done" acts on what the page shows (E1.13).
async fn mark_all_done(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    let u = auth.user()?;
    let mut map = p.map.clone();
    map.insert("state".into(), json!("pending"));
    let filter = todo_filter(u, &Params::from_map(map), false)?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE todos SET state = 'done', updated_at = ? WHERE {filter}"
    )))
    .bind(db::now())
    .execute(&app.db)
    .await?;
    Ok(no_content())
}

async fn own_todo(app: &App, u: &User, id: i64) -> ApiResult<TodoRow> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {TODO_COLS} FROM todos WHERE id = ? AND user_id = ?"
    )))
    .bind(id)
    .bind(u.id)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found("Todo"))
}

/// `POST /-/todos/:id/snooze` (`until`, an instant the browser computes), `/unsnooze`, `/restore`.
async fn todo_action(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, action)): Path<(i64, String)>,
    p: Params,
) -> ApiResult<Response> {
    let u = auth.user()?;
    let t = own_todo(&app, u, id).await?;
    let now = db::now();
    let (sql, arg) = match action.as_str() {
        "snooze" => {
            let until = p
                .text("until")
                .and_then(|s| db::parse_time(&s))
                .filter(|t| *t > chrono::Utc::now())
                .ok_or_else(|| ApiError::param("until is invalid"))?;
            (
                "UPDATE todos SET snoozed_until = ?, updated_at = ? WHERE id = ?",
                Some(db::fmt_time(until)),
            )
        }
        "unsnooze" => (
            "UPDATE todos SET snoozed_until = ?, updated_at = ? WHERE id = ?",
            None,
        ),
        "restore" => (
            "UPDATE todos SET state = 'pending', snoozed_until = ?, updated_at = ? WHERE id = ?",
            None,
        ),
        _ => return Err(ApiError::not_found("404")),
    };
    sqlx::query(sql)
        .bind(arg)
        .bind(&now)
        .bind(t.id)
        .execute(&app.db)
        .await?;
    let t = own_todo(&app, u, id).await?;
    let mut v = todo_json(&app, &auth, &t)
        .await?
        .unwrap_or(json!({"id": id}));
    v["snoozed_until"] = json!(t.snoozed_until);
    Ok(created(v))
}

/// `POST P/issues/:iid/todo`, `POST P/merge_requests/:iid/todo`: a `marked` todo for oneself;
/// 304 if one is already pending.
async fn mark_todo(
    State(app): State<AppState>,
    auth: Auth,
    uri: axum::http::Uri,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let kind = if uri.path().contains("/merge_requests/") {
        "MergeRequest"
    } else {
        "Issue"
    };
    let (ctx, nid) = notes::target(&app, &auth, &id, iid, kind).await?;
    ctx.require_participate()?;
    let u = ctx.user()?.clone();
    let before: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM todos WHERE user_id = ? AND target_type = ? AND target_id = ? AND action_name = 'marked' AND state = 'pending'",
    )
    .bind(u.id)
    .bind(kind)
    .bind(nid)
    .fetch_optional(&app.db)
    .await?;
    if before.is_some() {
        return Ok(StatusCode::NOT_MODIFIED.into_response());
    }
    add_todos(&app, ctx.id(), u.id, kind, nid, "marked", &[u.id], "", None).await?;
    let tid: i64 = sqlx::query_scalar(
        "SELECT id FROM todos WHERE user_id = ? AND target_type = ? AND target_id = ? AND action_name = 'marked' AND state = 'pending'",
    )
    .bind(u.id)
    .bind(kind)
    .bind(nid)
    .fetch_one(&app.db)
    .await?;
    let t = own_todo(&app, &u, tid).await?;
    Ok(created(
        todo_json(&app, &auth, &t)
            .await?
            .unwrap_or(json!({"id": tid})),
    ))
}

/// Creates pending todos, skipping duplicates of pending todos on the same target/action. The actor
/// is not skipped: assigning or mentioning oneself creates a todo, as in GitLab (C01).
#[allow(clippy::too_many_arguments)]
pub async fn add_todos(
    app: &App,
    project_id: i64,
    author_id: i64,
    target_type: &str,
    target_id: i64,
    action: &str,
    users: &[i64],
    body: &str,
    note_id: Option<i64>,
) -> ApiResult<()> {
    let now = db::now();
    for &uid in users {
        let exists: Option<(i64,)> = sqlx::query_as(
            "SELECT id FROM todos WHERE user_id = ? AND target_type = ? AND target_id = ? AND action_name = ? AND state = 'pending'",
        )
        .bind(uid)
        .bind(target_type)
        .bind(target_id)
        .bind(action)
        .fetch_optional(&app.db)
        .await?;
        if exists.is_some() {
            continue;
        }
        sqlx::query(
            "INSERT INTO todos (user_id, project_id, author_id, target_type, target_id, action_name, note_id, body, state, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,'pending',?,?)",
        )
        .bind(uid)
        .bind(project_id)
        .bind(author_id)
        .bind(target_type)
        .bind(target_id)
        .bind(action)
        .bind(note_id)
        .bind(body.chars().take(1000).collect::<String>())
        .bind(&now)
        .bind(&now)
        .execute(&app.db)
        .await?;
    }
    Ok(())
}

/// Users mentioned in `text` but not in `previous` (the text before an edit, C04) who can see the
/// target (merge requests need code access) get a `mentioned` todo.
#[allow(clippy::too_many_arguments)]
pub async fn mention_todos(
    app: &App,
    project: &Project,
    author_id: i64,
    target_type: &str,
    target_id: i64,
    previous: &str,
    text: &str,
    note_id: Option<i64>,
) -> ApiResult<()> {
    let before = crate::markdown::mentions(previous);
    // Mentions the text starts with address those users directly (E1.13).
    let leading: Vec<String> = text
        .split_whitespace()
        .map_while(|w| {
            w.trim_end_matches([',', ':'])
                .strip_prefix('@')
                .map(str::to_lowercase)
        })
        .collect();
    let (mut direct, mut ids) = (vec![], vec![]);
    for name in crate::markdown::mentions(text) {
        if before.iter().any(|b| b.eq_ignore_ascii_case(&name)) {
            continue;
        }
        if let Some(u) = crate::auth::user_by_username(app, &name).await?
            && u.active()
        {
            let member = perm::member_level(app, project, u.id).await?;
            let reads = target_type != "MergeRequest"
                || u.is_admin
                || project.visibility != "private"
                || member.unwrap_or(0) >= crate::models::REPORTER;
            if reads && perm::visible(project, Some(&u), member) {
                if leading.contains(&name.to_lowercase()) {
                    direct.push(u.id);
                } else {
                    ids.push(u.id);
                }
            }
        }
    }
    for (action, users) in [("directly_addressed", &direct), ("mentioned", &ids)] {
        add_todos(
            app,
            project.id,
            author_id,
            target_type,
            target_id,
            action,
            users,
            text,
            note_id,
        )
        .await?;
    }
    Ok(())
}

/// Deletes the todos of users who can no longer see the project (member removed, visibility
/// lowered, C03).
pub async fn prune_todos(app: &App, project_id: i64) -> ApiResult<()> {
    sqlx::query(
        "DELETE FROM todos WHERE project_id = ?1 AND NOT EXISTS (SELECT 1 FROM projects p, users u WHERE p.id = ?1 AND u.id = todos.user_id \
         AND (u.is_admin OR p.visibility IN ('public','internal') OR EXISTS (SELECT 1 FROM namespaces un WHERE un.id = p.namespace_id AND un.user_id = u.id) \
         OR EXISTS (SELECT 1 FROM project_members m WHERE m.project_id = p.id AND m.user_id = u.id AND (m.expires_at IS NULL OR m.expires_at > date('now'))) \
         OR EXISTS (SELECT 1 FROM namespaces gn JOIN group_members gm ON instr(gn.traversal, '/' || gm.namespace_id || '/') > 0 WHERE gn.id = p.namespace_id AND gm.user_id = u.id AND (gm.expires_at IS NULL OR gm.expires_at > date('now')))))",
    )
    .bind(project_id)
    .execute(&app.db)
    .await?;
    Ok(())
}

/// Marks a user's pending todos on a target as done (e.g. after acting on it).
pub async fn resolve_todos(
    app: &App,
    user_id: i64,
    target_type: &str,
    target_id: i64,
) -> ApiResult<()> {
    sqlx::query("UPDATE todos SET state = 'done', updated_at = ? WHERE user_id = ? AND target_type = ? AND target_id = ? AND state = 'pending'")
        .bind(db::now())
        .bind(user_id)
        .bind(target_type)
        .bind(target_id)
        .execute(&app.db)
        .await?;
    Ok(())
}

impl App {
    pub fn db(&self) -> &crate::db::Db {
        &self.db
    }
}
