//! GitLab REST API v4 subset (Appendix A of the spec).

pub mod ci;
mod files;
pub mod issues;
pub mod mrs;
pub mod notes;
pub mod projects;
pub mod releases;
pub mod repository;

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
use crate::models::{PROJECT_SELECT, Project, User};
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
        .merge(projects::router())
        .merge(repository::router())
        .merge(issues::router())
        .merge(notes::router())
        .merge(mrs::router())
        .merge(ci::router())
        .merge(releases::router())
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
    );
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

async fn find_user(app: &App, id: &str) -> ApiResult<User> {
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
    let mut binds: Vec<String> = vec![];
    if let Some(o) = owner {
        filter.push(format!("p.owner_id = {o}"));
    }
    if p.flag("owned")? {
        let u = auth.user()?;
        filter.push(format!("p.owner_id = {}", u.id));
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
            "(p.name LIKE ? ESCAPE '\\' OR p.path LIKE ? ESCAPE '\\' OR p.description LIKE ? ESCAPE '\\' OR u.username LIKE ? ESCAPE '\\')".into()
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
        filter.push(format!(
            "(p.owner_id = {id} OR EXISTS (SELECT 1 FROM project_members m WHERE m.project_id = p.id AND m.user_id = {id} AND m.access_level >= {level}))",
            id = u.id
        ));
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
    );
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
    let csql =
        format!("SELECT COUNT(*) FROM projects p JOIN users u ON u.id = p.owner_id WHERE {where_}");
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
        let x = entities::project_extras(app, pr, level, true).await?;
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

async fn list_namespaces(
    State(app): State<AppState>,
    auth: Auth,
    p: Params,
) -> ApiResult<Response> {
    let u = auth.user()?;
    let page = p.page()?;
    let users: Vec<User> = if u.is_admin {
        let mut sql = String::from("SELECT * FROM users WHERE state != 'pending'");
        if p.text("search").is_some() {
            sql.push_str(" AND username LIKE ? ESCAPE '\\'");
        }
        sql.push_str(" ORDER BY id LIMIT ? OFFSET ?");
        let mut q = sqlx::query_as::<_, User>(sqlx::AssertSqlSafe(&*sql));
        if let Some(s) = p.text("search") {
            q = q.bind(db::like_pattern(&s));
        }
        q.bind(page.limit())
            .bind(page.offset())
            .fetch_all(&app.db)
            .await?
    } else if page.page == 1
        && p.text("search")
            .is_none_or(|s| u.username.to_lowercase().contains(&s.to_lowercase()))
    {
        vec![u.clone()]
    } else {
        vec![]
    };
    let total = if u.is_admin {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM users WHERE state != 'pending'")
            .fetch_one(&app.db)
            .await?
    } else {
        users.len() as i64
    };
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        users.iter().map(|x| namespace_full(&app, x)).collect(),
        Some(total),
    ))
}

fn namespace_full(app: &App, u: &User) -> Value {
    let mut v = entities::namespace(app, u);
    v["members_count_with_descendants"] = json!(1);
    v["root_repository_size"] = Value::Null;
    v["projects_count"] = Value::Null;
    v["plan"] = Value::Null;
    v["trial"] = json!(false);
    v
}

async fn get_namespace(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let me = auth.user()?;
    let u = find_user(&app, &id)
        .await
        .map_err(|_| ApiError::not_found("Namespace"))?;
    if u.id != me.id && !me.is_admin {
        return Err(ApiError::not_found("Namespace"));
    }
    let mut v = namespace_full(&app, &u);
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM projects WHERE owner_id = ?")
        .bind(u.id)
        .fetch_one(&app.db)
        .await?;
    v["projects_count"] = json!(n);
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
    body: String,
    state: String,
    created_at: String,
    updated_at: String,
}

async fn list_todos(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    let u = auth.user()?;
    let page = p.page()?;
    let mut filter = format!("user_id = {}", u.id);
    let state = p.str("state").unwrap_or_else(|| "pending".into());
    if state != "all" {
        filter.push_str(if state == "done" {
            " AND state = 'done'"
        } else {
            " AND state = 'pending'"
        });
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
    let rows: Vec<TodoRow> = sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
        "SELECT id, project_id, author_id, target_type, target_id, action_name, body, state, created_at, updated_at FROM todos WHERE {filter} ORDER BY id DESC LIMIT ? OFFSET ?"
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
        if let Some(v) = todo_json(&app, &auth, t).await? {
            items.push(v);
        }
    }
    Ok(paginated(
        &app.cfg.external_url,
        &p,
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
    let author = crate::auth::user_by_id(app, t.author_id).await?;
    let web = entities::project_url(app, &ctx.project);
    let (target, url) = if t.target_type == "Issue" {
        let iid: Option<i64> = sqlx::query_scalar("SELECT iid FROM issues WHERE id = ?")
            .bind(t.target_id)
            .fetch_optional(app.db())
            .await?;
        let Some(iid) = iid else { return Ok(None) };
        (
            issues::issue_json(app, &ctx, iid).await?,
            format!("{web}/-/issues/{iid}"),
        )
    } else {
        let iid: Option<i64> = sqlx::query_scalar("SELECT iid FROM merge_requests WHERE id = ?")
            .bind(t.target_id)
            .fetch_optional(app.db())
            .await?;
        let Some(iid) = iid else { return Ok(None) };
        (
            mrs::mr_json(app, &ctx, iid, false).await?,
            format!("{web}/-/merge_requests/{iid}"),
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
    let t: Option<TodoRow> = sqlx::query_as(
        "SELECT id, project_id, author_id, target_type, target_id, action_name, body, state, created_at, updated_at FROM todos WHERE id = ? AND user_id = ?",
    )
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
    let t: TodoRow = sqlx::query_as(
        "SELECT id, project_id, author_id, target_type, target_id, action_name, body, state, created_at, updated_at FROM todos WHERE id = ?",
    )
    .bind(id)
    .fetch_one(&app.db)
    .await?;
    let v = todo_json(&app, &auth, &t)
        .await?
        .unwrap_or(json!({"id": id, "state": "done"}));
    Ok(created(v))
}

async fn mark_all_done(State(app): State<AppState>, auth: Auth) -> ApiResult<Response> {
    let u = auth.user()?;
    sqlx::query(
        "UPDATE todos SET state = 'done', updated_at = ? WHERE user_id = ? AND state = 'pending'",
    )
    .bind(db::now())
    .bind(u.id)
    .execute(&app.db)
    .await?;
    Ok(no_content())
}

/// Creates pending todos (skipping the author and duplicates of pending todos on the same target/action).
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
        if uid == author_id {
            continue;
        }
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

/// Mentioned users who can see the project get a `mentioned` todo.
pub async fn mention_todos(
    app: &App,
    project: &Project,
    author_id: i64,
    target_type: &str,
    target_id: i64,
    text: &str,
    note_id: Option<i64>,
) -> ApiResult<()> {
    let mut ids = vec![];
    for name in crate::markdown::mentions(text) {
        if let Some(u) = crate::auth::user_by_username(app, &name).await?
            && u.active()
        {
            let member = perm::member_level(app, project, u.id).await?;
            if perm::visible(project, Some(&u), member) {
                ids.push(u.id);
            }
        }
    }
    add_todos(
        app,
        project.id,
        author_id,
        target_type,
        target_id,
        "mentioned",
        &ids,
        text,
        note_id,
    )
    .await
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
