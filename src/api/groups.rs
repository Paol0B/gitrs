//! Groups and subgroups (SPEC-EVOLUTIVA E6.1): `/groups` with subgroups, projects, members,
//! labels, milestones, CI variables, runners and the aggregated issue and MR lists;
//! `PUT P/transfer`; `GET /-/namespaces/resolve` for the SPA.

use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::{get, put};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::{created, no_content};
use crate::auth::Auth;
use crate::db;
use crate::entities::{self, MilestoneRow};
use crate::error::{ApiError, ApiResult};
use crate::models::{
    MAINTAINER, MAX_GROUP_DEPTH, NAMESPACE_COLS, Namespace, OWNER, REPORTER, valid_access_level,
    valid_path, valid_username, visibility_rank,
};
use crate::params::{Params, paginated};
use crate::perm::{self, GroupCtx};
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    let g = "/api/v4/groups/{id}";
    Router::new()
        .route("/api/v4/groups", get(list).post(create))
        .route(g, get(show).put(update).delete(remove))
        .route(&format!("{g}/subgroups"), get(subgroups))
        .route(&format!("{g}/descendant_groups"), get(descendant_groups))
        .route(&format!("{g}/projects"), get(projects))
        .route(&format!("{g}/issues"), get(issues))
        .route(&format!("{g}/issues_statistics"), get(issues_statistics))
        .route(&format!("{g}/merge_requests"), get(merge_requests))
        .route(&format!("{g}/members"), get(members).post(add_member))
        .route(&format!("{g}/members/all"), get(members_all))
        .route(
            &format!("{g}/members/{{user_id}}"),
            get(get_member).put(update_member).delete(remove_member),
        )
        .route(&format!("{g}/variables"), get(list_vars).post(create_var))
        .route(
            &format!("{g}/variables/{{key}}"),
            get(get_var).put(update_var).delete(delete_var),
        )
        .route(&format!("{g}/labels"), get(list_labels).post(create_label))
        .route(
            &format!("{g}/labels/{{label_id}}"),
            get(get_label).put(update_label).delete(delete_label),
        )
        .route(
            &format!("{g}/milestones"),
            get(list_milestones).post(create_milestone),
        )
        .route(
            &format!("{g}/milestones/{{mid}}"),
            get(get_milestone)
                .put(update_milestone)
                .delete(delete_milestone),
        )
        .route(&format!("{g}/runners"), get(runners))
        .route("/api/v4/projects/{id}/transfer", put(transfer))
        .route("/-/namespaces/resolve", get(resolve))
}

async fn ancestors_of(app: &App, g: &Namespace) -> ApiResult<Vec<Namespace>> {
    let ids = g
        .ancestors()
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {NAMESPACE_COLS} FROM namespaces WHERE id IN ({ids}) ORDER BY length(traversal)"
    )))
    .fetch_all(&app.db)
    .await?)
}

pub async fn group_json(app: &App, g: &Namespace) -> ApiResult<Value> {
    let full_name = ancestors_of(app, g)
        .await?
        .iter()
        .map(|a| a.name.clone())
        .collect::<Vec<_>>()
        .join(" / ");
    Ok(json!({
        "id": g.id, "web_url": entities::namespace_url(app, "group", &g.full_path), "name": g.name, "path": g.path,
        "description": g.description, "visibility": g.visibility, "share_with_group_lock": false,
        "require_two_factor_authentication": false, "two_factor_grace_period": 48, "project_creation_level": "maintainer",
        "auto_devops_enabled": null, "subgroup_creation_level": "maintainer", "emails_disabled": false, "emails_enabled": true,
        "mentions_disabled": null, "lfs_enabled": app.cfg.lfs_enabled, "default_branch_protection": 2,
        "avatar_url": crate::avatars::group_url(app, g), "request_access_enabled": false, "full_name": full_name,
        "full_path": g.full_path, "created_at": g.created_at, "parent_id": g.parent_id, "organization_id": 1,
        "shared_runners_setting": "enabled", "ldap_cn": null, "ldap_access": null, "wiki_access_level": "enabled",
        "marked_for_deletion_on": null,
    }))
}

// ---- Groups ----

async fn list(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    let user = auth.user.as_ref();
    let page = p.page()?;
    let mut filter = vec![
        "g.kind = 'group'".to_string(),
        perm::group_visibility_filter(user),
    ];
    let all_available = p
        .bool("all_available")?
        .unwrap_or(user.is_none_or(|u| u.is_admin));
    if let Some(u) = user.filter(|_| !all_available) {
        filter.push(format!(
            "EXISTS (SELECT 1 FROM group_members gm WHERE gm.user_id = {} AND (gm.expires_at IS NULL OR gm.expires_at > date('now')) AND instr(g.traversal, '/' || gm.namespace_id || '/') > 0)",
            u.id
        ));
    }
    let level = if p.flag("owned")? {
        Some(OWNER)
    } else {
        p.i64("min_access_level")?
    };
    if let Some(l) = level {
        let u = auth.user()?;
        filter.push(format!(
            "EXISTS (SELECT 1 FROM group_members gm WHERE gm.user_id = {} AND gm.access_level >= {l} AND (gm.expires_at IS NULL OR gm.expires_at > date('now')) AND instr(g.traversal, '/' || gm.namespace_id || '/') > 0)",
            u.id
        ));
    }
    if p.flag("top_level_only")? {
        filter.push("g.parent_id IS NULL".into());
    }
    if let Some(skip) = p.ids("skip_groups")? {
        filter.push(format!(
            "g.id NOT IN ({})",
            skip.iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(",")
        ));
    }
    let search = p.text("search").map(|s| db::like_pattern(&s));
    if search.is_some() {
        filter.push("(g.name LIKE ?1 ESCAPE '\\' OR g.path LIKE ?1 ESCAPE '\\' OR g.full_path LIKE ?1 ESCAPE '\\')".into());
    }
    let (col, _) = p.order(
        &[
            ("name", "g.name"),
            ("path", "g.path"),
            ("id", "g.id"),
            ("similarity", "g.name"),
        ],
        "g.name",
    )?;
    let dir = if p.str("sort").as_deref() == Some("desc") {
        "DESC"
    } else {
        "ASC"
    };
    groups_page(
        &app,
        &p,
        page,
        &filter.join(" AND "),
        &format!("{col} {dir}, g.id"),
        search,
    )
    .await
}

async fn groups_page(
    app: &App,
    p: &Params,
    page: crate::params::Page,
    where_: &str,
    order: &str,
    search: Option<String>,
) -> ApiResult<Response> {
    let mut q = sqlx::query_as::<_, Namespace>(sqlx::AssertSqlSafe(format!(
        "SELECT {} FROM namespaces g WHERE {where_} ORDER BY {order} LIMIT {} OFFSET {}",
        NAMESPACE_COLS
            .split(", ")
            .map(|c| format!("g.{c}"))
            .collect::<Vec<_>>()
            .join(", "),
        page.limit(),
        page.offset()
    )));
    let mut cq = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM namespaces g WHERE {where_}"
    )));
    if let Some(s) = &search {
        q = q.bind(s);
        cq = cq.bind(s);
    }
    let rows = q.fetch_all(&app.db).await?;
    let total = cq.fetch_one(&app.db).await?;
    let mut items = vec![];
    for g in &rows {
        items.push(group_json(app, g).await?);
    }
    Ok(paginated(
        &app.cfg.external_url,
        p,
        page,
        items,
        Some(total),
    ))
}

fn group_visibility(p: &Params, default: &str) -> ApiResult<String> {
    let v = p.str("visibility").unwrap_or_else(|| default.to_string());
    if !matches!(v.as_str(), "private" | "internal" | "public") {
        return Err(ApiError::param("visibility does not have a valid value"));
    }
    Ok(v)
}

/// A project and a subgroup of the same group can't share a path.
async fn project_path_taken(app: &App, group_id: i64, path: &str) -> ApiResult<bool> {
    let clash: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM projects WHERE namespace_id = ? AND path = ? COLLATE NOCASE",
    )
    .bind(group_id)
    .bind(path)
    .fetch_optional(&app.db)
    .await?;
    Ok(clash.is_some())
}

/// `POST /groups`: top-level groups as allowed by `groups.creation`, subgroups for Maintainers of
/// the parent, at most 8 levels deep. The creator becomes Owner.
async fn create(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    let user = auth.user()?.clone();
    let name = p.req("name")?;
    let path = p.req("path")?;
    let visibility = group_visibility(&p, "private")?;
    let parent = match p.i64("parent_id")? {
        Some(pid) => {
            let ctx = perm::group_ctx(&app, &auth, &pid.to_string()).await?;
            ctx.require(MAINTAINER)?;
            if ctx.group.ancestors().len() >= MAX_GROUP_DEPTH {
                return Err(ApiError::validation(
                    "parent_id",
                    format!("groups can be nested at most {MAX_GROUP_DEPTH} levels deep"),
                ));
            }
            if visibility_rank(&visibility) > visibility_rank(&ctx.group.visibility) {
                return Err(ApiError::validation(
                    "visibility_level",
                    format!(
                        "{visibility} is not allowed in a {} group",
                        ctx.group.visibility
                    ),
                ));
            }
            Some(ctx.group)
        }
        None => {
            if app.cfg.groups_admins_only {
                auth.admin()?;
            }
            None
        }
    };
    let ok_path = match &parent {
        Some(_) => valid_path(&path),
        None => valid_username(&path),
    };
    if !ok_path {
        return Err(ApiError::validation("path", "is invalid or reserved"));
    }
    let full_path = match &parent {
        Some(g) => format!("{}/{path}", g.full_path),
        None => path.clone(),
    };
    if let Some(g) = &parent
        && project_path_taken(&app, g.id, &path).await?
    {
        return Err(ApiError::validation("path", "has already been taken"));
    }
    let now = db::now();
    let mut tx = app.db.begin().await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO namespaces (kind, parent_id, path, name, full_path, traversal, description, visibility, created_by_id, created_at, updated_at) \
         VALUES ('group',?,?,?,?,'',?,?,?,?,?) RETURNING id",
    )
    .bind(parent.as_ref().map(|g| g.id))
    .bind(&path)
    .bind(name.chars().take(255).collect::<String>())
    .bind(&full_path)
    .bind(p.str("description").unwrap_or_default())
    .bind(&visibility)
    .bind(user.id)
    .bind(&now)
    .bind(&now)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| match ApiError::from(e) {
        e if e.status == axum::http::StatusCode::CONFLICT => ApiError::validation("path", "has already been taken"),
        e => e,
    })?;
    let traversal = format!(
        "{}{id}/",
        parent.as_ref().map(|g| g.traversal.as_str()).unwrap_or("/")
    );
    sqlx::query("UPDATE namespaces SET traversal = ? WHERE id = ?")
        .bind(&traversal)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO group_members (namespace_id, user_id, access_level, created_by_id, created_at) VALUES (?,?,50,?,?)")
        .bind(id)
        .bind(user.id)
        .bind(user.id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let g = perm::find_namespace(&app, &id.to_string())
        .await?
        .ok_or_else(|| ApiError::internal("group vanished"))?;
    Ok(created(group_json(&app, &g).await?))
}

async fn show(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    let mut v = group_json(&app, &ctx.group).await?;
    if p.bool("with_projects")?.unwrap_or(true) {
        let mut map = serde_json::Map::new();
        map.insert("__group".into(), json!(ctx.id()));
        map.insert("__group_traversal".into(), json!(ctx.group.traversal));
        map.insert("per_page".into(), json!(100));
        map.insert("simple".into(), json!(true));
        let resp = super::project_list(&app, &auth, &Params::from_map(map), None).await?;
        let bytes = axum::body::to_bytes(resp.into_body(), 4 << 20)
            .await
            .map_err(ApiError::internal)?;
        v["projects"] = serde_json::from_slice(&bytes).unwrap_or(json!([]));
        v["shared_projects"] = json!([]);
    }
    Ok(Json(v))
}

/// `PUT /groups/:id` (Owner): name, path, description, visibility. A new path renames the group
/// and everything below it; visibility stays between the parent's and the most visible child's.
async fn update(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(OWNER)?;
    let g = &ctx.group;
    let visibility = group_visibility(&p, &g.visibility)?;
    if visibility != g.visibility {
        if let Some(pid) = g.parent_id {
            let pv: String = sqlx::query_scalar("SELECT visibility FROM namespaces WHERE id = ?")
                .bind(pid)
                .fetch_one(&app.db)
                .await?;
            if visibility_rank(&visibility) > visibility_rank(&pv) {
                return Err(ApiError::validation(
                    "visibility_level",
                    format!("{visibility} is not allowed in a {pv} group"),
                ));
            }
        }
        let like = format!("{}%", g.traversal);
        let max_child: Option<i64> = sqlx::query_scalar(
            "SELECT MAX(CASE visibility WHEN 'public' THEN 2 WHEN 'internal' THEN 1 ELSE 0 END) FROM ( \
             SELECT visibility FROM namespaces WHERE traversal LIKE ?1 AND id != ?2 \
             UNION ALL SELECT p.visibility FROM projects p JOIN namespaces x ON x.id = p.namespace_id WHERE x.traversal LIKE ?1)",
        )
        .bind(&like)
        .bind(g.id)
        .fetch_one(&app.db)
        .await?;
        if max_child.is_some_and(|m| m > visibility_rank(&visibility) as i64) {
            return Err(ApiError::validation(
                "visibility_level",
                "is not allowed since there are subgroups or projects with a higher visibility",
            ));
        }
    }
    let path = p.text("path").unwrap_or(g.path.clone());
    let ok_path = if g.parent_id.is_some() {
        valid_path(&path)
    } else {
        valid_username(&path)
    };
    if !ok_path {
        return Err(ApiError::validation("path", "is invalid or reserved"));
    }
    if let Some(pid) = g.parent_id
        && project_path_taken(&app, pid, &path).await?
    {
        return Err(ApiError::validation("path", "has already been taken"));
    }
    let new_full = match g.full_path.rsplit_once('/') {
        Some((parent, _)) => format!("{parent}/{path}"),
        None => path.clone(),
    };
    if !new_full.eq_ignore_ascii_case(&g.full_path) {
        // Whoever takes the old path next would publish under the names clients still use.
        let used: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM packages k JOIN projects p ON p.id = k.project_id JOIN namespaces n ON n.id = p.namespace_id \
             WHERE ?1 AND n.traversal LIKE ?2 AND k.package_type = 'npm' AND instr(lower(k.name), '@' || lower(?3) || '/') = 1 LIMIT 1",
        )
        .bind(g.parent_id.is_none())
        .bind(format!("{}%", g.traversal))
        .bind(&g.path)
        .fetch_optional(&app.db)
        .await?;
        if used.is_some() {
            return Err(ApiError::bad_request(format!(
                "The group has npm packages named @{}/…: delete them before changing its path",
                g.path
            )));
        }
        if has_images(&app, None, &g.traversal).await? {
            return Err(ApiError::bad_request(
                "The group has container images: delete them before changing its path",
            ));
        }
    }
    let mut tx = app.db.begin().await?;
    sqlx::query("UPDATE namespaces SET name = ?, path = ?, description = ?, visibility = ?, updated_at = ? WHERE id = ?")
        .bind(p.text("name").unwrap_or(g.name.clone()))
        .bind(&path)
        .bind(if p.has("description") { p.str("description").unwrap_or_default() } else { g.description.clone() })
        .bind(&visibility)
        .bind(db::now())
        .bind(g.id)
        .execute(&mut *tx)
        .await?;
    if new_full != g.full_path {
        sqlx::query("UPDATE namespaces SET full_path = ?1 || substr(full_path, length(?2) + 1) WHERE traversal LIKE ?3")
            .bind(&new_full)
            .bind(&g.full_path)
            .bind(format!("{}%", g.traversal))
            .execute(&mut *tx)
            .await
            .map_err(|e| match ApiError::from(e) {
                e if e.status == axum::http::StatusCode::CONFLICT => ApiError::validation("path", "has already been taken"),
                e => e,
            })?;
    }
    tx.commit().await?;
    let g = perm::find_namespace(&app, &g.id.to_string())
        .await?
        .ok_or_else(|| ApiError::not_found("Group"))?;
    Ok(Json(group_json(&app, &g).await?))
}

/// `DELETE /groups/:id` (Owner). Only an empty group is deleted: its projects and subgroups go
/// first, so nothing is lost by accident.
async fn remove(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(OWNER)?;
    let content: i64 = sqlx::query_scalar(
        "SELECT (SELECT COUNT(*) FROM namespaces WHERE parent_id = ?1) + (SELECT COUNT(*) FROM projects WHERE namespace_id = ?1)",
    )
    .bind(ctx.id())
    .fetch_one(&app.db)
    .await?;
    if content > 0 {
        return Err(ApiError::bad_request(
            "The group still has subgroups or projects: delete or transfer them first",
        ));
    }
    sqlx::query("DELETE FROM namespaces WHERE id = ?")
        .bind(ctx.id())
        .execute(&app.db)
        .await?;
    Ok(super::accepted())
}

async fn subgroups(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    let filter = format!(
        "g.parent_id = {} AND {}",
        ctx.id(),
        perm::group_visibility_filter(auth.user.as_ref())
    );
    let search = p.text("search").map(|s| db::like_pattern(&s));
    let filter = if search.is_some() {
        format!("{filter} AND (g.name LIKE ?1 ESCAPE '\\' OR g.path LIKE ?1 ESCAPE '\\')")
    } else {
        filter
    };
    groups_page(&app, &p, p.page()?, &filter, "g.name, g.id", search).await
}

async fn descendant_groups(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    let filter = format!(
        "g.traversal LIKE '{}%' AND g.id != {} AND {}",
        ctx.group.traversal,
        ctx.id(),
        perm::group_visibility_filter(auth.user.as_ref())
    );
    groups_page(&app, &p, p.page()?, &filter, "g.full_path", None).await
}

fn scoped(p: &Params, ctx: &GroupCtx) -> Params {
    let mut map = p.map.clone();
    map.insert("__group".into(), json!(ctx.id()));
    map.insert("__group_traversal".into(), json!(ctx.group.traversal));
    Params::from_map(map)
}

async fn projects(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    super::project_list(&app, &auth, &scoped(&p, &ctx), None).await
}

async fn issues(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    let mut map = p.map.clone();
    map.insert("__group".into(), json!(ctx.group.traversal));
    super::issues::list(&app, &auth, &Params::from_map(map), None, None).await
}

async fn issues_statistics(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    let mut map = p.map.clone();
    map.insert("__group".into(), json!(ctx.group.traversal));
    map.entry("scope").or_insert(json!("all"));
    super::issues::statistics(&app, &auth, &Params::from_map(map), None).await
}

async fn merge_requests(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    let mut map = p.map.clone();
    map.insert("__group".into(), json!(ctx.group.traversal));
    super::mrs::list(&app, &auth, &Params::from_map(map), None, None).await
}

// ---- Members ----

#[derive(sqlx::FromRow)]
struct MemberRow {
    user_id: i64,
    access_level: i64,
    expires_at: Option<String>,
    created_by_id: Option<i64>,
    created_at: String,
}

/// Direct members, or (`inherited`) also those of the groups above with their highest role.
async fn member_rows(app: &App, g: &Namespace, inherited: bool) -> ApiResult<Vec<MemberRow>> {
    let ids = if inherited { g.ancestors() } else { vec![g.id] };
    let ids = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT user_id, MAX(access_level) AS access_level, MAX(expires_at) AS expires_at, MIN(created_by_id) AS created_by_id, MIN(created_at) AS created_at \
         FROM group_members WHERE namespace_id IN ({ids}) AND (expires_at IS NULL OR expires_at > date('now')) GROUP BY user_id ORDER BY user_id"
    )))
    .fetch_all(&app.db)
    .await?)
}

async fn member_json(app: &App, m: &MemberRow) -> ApiResult<Option<Value>> {
    let Some(u) = crate::auth::user_by_id(app, m.user_id).await? else {
        return Ok(None);
    };
    let creator = match m.created_by_id {
        Some(id) => crate::auth::user_by_id(app, id).await?,
        None => None,
    };
    let mut v = entities::user_basic(app, &u);
    v["access_level"] = json!(m.access_level);
    v["created_at"] = json!(m.created_at);
    v["created_by"] = creator
        .as_ref()
        .map(|c| entities::user_basic(app, c))
        .unwrap_or(Value::Null);
    v["expires_at"] = json!(m.expires_at);
    v["membership_state"] = json!("active");
    Ok(Some(v))
}

async fn list_members(
    app: &App,
    auth: &Auth,
    id: &str,
    p: &Params,
    inherited: bool,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(app, auth, id).await?;
    auth.user()?;
    let page = p.page()?;
    let mut rows = member_rows(app, &ctx.group, inherited).await?;
    if let Some(q) = p.text("query") {
        let q = q.to_lowercase();
        let users =
            entities::users_by_ids(app, &rows.iter().map(|r| r.user_id).collect::<Vec<_>>())
                .await?;
        rows.retain(|r| {
            users.get(&r.user_id).is_some_and(|u| {
                u.username.to_lowercase().contains(&q) || u.name.to_lowercase().contains(&q)
            })
        });
    }
    if let Some(ids) = p.ids("user_ids")? {
        rows.retain(|r| ids.contains(&r.user_id));
    }
    let total = rows.len() as i64;
    let mut items = vec![];
    for m in rows
        .iter()
        .skip(page.offset() as usize)
        .take(page.limit() as usize)
    {
        items.extend(member_json(app, m).await?);
    }
    Ok(paginated(
        &app.cfg.external_url,
        p,
        page,
        items,
        Some(total),
    ))
}

async fn members(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    list_members(&app, &auth, &id, &p, false).await
}

async fn members_all(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    list_members(&app, &auth, &id, &p, true).await
}

async fn get_member(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, uid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    auth.user()?;
    let m = member_rows(&app, &ctx.group, false)
        .await?
        .into_iter()
        .find(|m| m.user_id == uid)
        .ok_or_else(|| ApiError::not_found("Member"))?;
    Ok(Json(
        member_json(&app, &m)
            .await?
            .ok_or_else(|| ApiError::not_found("Member"))?,
    ))
}

/// Maintainers manage members up to Maintainer; only Owners grant or change Owner.
fn check_level(ctx: &GroupCtx, level: i64) -> ApiResult<()> {
    if !valid_access_level(level) {
        return Err(ApiError::param("access_level does not have a valid value"));
    }
    if level >= OWNER {
        ctx.require(OWNER)?;
    }
    Ok(())
}

/// A top-level group keeps at least one Owner.
async fn keeps_owner(app: &App, g: &Namespace, uid: i64) -> ApiResult<()> {
    if g.parent_id.is_some() {
        return Ok(());
    }
    let others: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM group_members WHERE namespace_id = ? AND access_level >= 50 AND user_id != ? AND (expires_at IS NULL OR expires_at > date('now'))")
        .bind(g.id)
        .bind(uid)
        .fetch_one(&app.db)
        .await?;
    if others == 0 {
        return Err(ApiError::forbidden_msg(
            "A group must keep at least one Owner",
        ));
    }
    Ok(())
}

async fn add_member(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let uid = p
        .i64("user_id")?
        .ok_or_else(|| ApiError::param("user_id is missing"))?;
    let level = p
        .i64("access_level")?
        .ok_or_else(|| ApiError::param("access_level is missing"))?;
    check_level(&ctx, level)?;
    crate::auth::user_by_id(&app, uid)
        .await?
        .filter(|u| u.state != "pending")
        .ok_or_else(|| ApiError::not_found("User"))?;
    let me = auth.user()?;
    let res = sqlx::query("INSERT INTO group_members (namespace_id, user_id, access_level, expires_at, created_by_id, created_at) VALUES (?,?,?,?,?,?)")
        .bind(ctx.id())
        .bind(uid)
        .bind(level)
        .bind(super::projects::member_expiry(&p)?)
        .bind(me.id)
        .bind(db::now())
        .execute(&app.db)
        .await;
    if let Err(e) = res {
        let e = ApiError::from(e);
        return Err(if e.status == axum::http::StatusCode::CONFLICT {
            ApiError::conflict("Member already exists")
        } else {
            e
        });
    }
    let m = member_rows(&app, &ctx.group, false)
        .await?
        .into_iter()
        .find(|m| m.user_id == uid)
        .ok_or_else(|| ApiError::internal("member vanished"))?;
    Ok(created(member_json(&app, &m).await?.unwrap_or(Value::Null)))
}

async fn update_member(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, uid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let cur = member_rows(&app, &ctx.group, false)
        .await?
        .into_iter()
        .find(|m| m.user_id == uid)
        .ok_or_else(|| ApiError::not_found("Member"))?;
    let level = p.i64("access_level")?.unwrap_or(cur.access_level);
    check_level(&ctx, level)?;
    if cur.access_level >= OWNER {
        ctx.require(OWNER)?;
        if level < OWNER {
            keeps_owner(&app, &ctx.group, uid).await?;
        }
    }
    sqlx::query("UPDATE group_members SET access_level = ?, expires_at = ? WHERE namespace_id = ? AND user_id = ?")
        .bind(level)
        .bind(if p.has("expires_at") { super::projects::member_expiry(&p)? } else { cur.expires_at.clone() })
        .bind(ctx.id())
        .bind(uid)
        .execute(&app.db)
        .await?;
    let m = member_rows(&app, &ctx.group, false)
        .await?
        .into_iter()
        .find(|m| m.user_id == uid)
        .ok_or_else(|| ApiError::not_found("Member"))?;
    Ok(Json(member_json(&app, &m).await?.unwrap_or(Value::Null)))
}

async fn remove_member(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, uid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    let me = auth.user()?;
    // Anyone may leave; removing others takes a Maintainer (an Owner for Owners).
    if me.id != uid {
        ctx.require(MAINTAINER)?;
    }
    let cur = member_rows(&app, &ctx.group, false)
        .await?
        .into_iter()
        .find(|m| m.user_id == uid)
        .ok_or_else(|| ApiError::not_found("Member"))?;
    if cur.access_level >= OWNER {
        if me.id != uid {
            ctx.require(OWNER)?;
        }
        keeps_owner(&app, &ctx.group, uid).await?;
    }
    sqlx::query("DELETE FROM group_members WHERE namespace_id = ? AND user_id = ?")
        .bind(ctx.id())
        .bind(uid)
        .execute(&app.db)
        .await?;
    Ok(no_content())
}

// ---- CI/CD variables ----

async fn load_var(app: &App, gid: i64, key: &str) -> ApiResult<super::projects::VarRow> {
    sqlx::query_as("SELECT key, value_enc, variable_type, protected, masked, raw, description FROM group_variables WHERE namespace_id = ? AND key = ?")
        .bind(gid)
        .bind(key)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Variable"))
}

async fn list_vars(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let page = p.page()?;
    let rows: Vec<super::projects::VarRow> = sqlx::query_as(
        "SELECT key, value_enc, variable_type, protected, masked, raw, description FROM group_variables WHERE namespace_id = ? ORDER BY key LIMIT ? OFFSET ?",
    )
    .bind(ctx.id())
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM group_variables WHERE namespace_id = ?")
            .bind(ctx.id())
            .fetch_one(&app.db)
            .await?;
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        rows.iter()
            .map(|v| super::projects::var_json(&app, v))
            .collect(),
        Some(total),
    ))
}

async fn create_var(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    super::projects::check_scope(&p)?;
    let key = p.req("key")?;
    let value = p
        .str("value")
        .ok_or_else(|| ApiError::param("value is missing"))?;
    let masked = p.flag("masked")?;
    let vtype = p.str("variable_type").unwrap_or_else(|| "env_var".into());
    super::projects::check_var(&key, &value, masked, &vtype)?;
    let res = sqlx::query(
        "INSERT INTO group_variables (namespace_id, key, value_enc, variable_type, protected, masked, raw, description) VALUES (?,?,?,?,?,?,?,?)",
    )
    .bind(ctx.id())
    .bind(&key)
    .bind(app.key.encrypt_str(&value))
    .bind(&vtype)
    .bind(p.flag("protected")?)
    .bind(masked)
    .bind(p.flag("raw")?)
    .bind(p.str("description"))
    .execute(&app.db)
    .await;
    if let Err(e) = res {
        let e = ApiError::from(e);
        return Err(if e.status == axum::http::StatusCode::CONFLICT {
            ApiError::validation("key", format!("({key}) has already been taken"))
        } else {
            e
        });
    }
    Ok(created(super::projects::var_json(
        &app,
        &load_var(&app, ctx.id(), &key).await?,
    )))
}

async fn get_var(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    Ok(Json(super::projects::var_json(
        &app,
        &load_var(&app, ctx.id(), &key).await?,
    )))
}

async fn update_var(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, key)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    super::projects::check_scope(&p)?;
    let cur = load_var(&app, ctx.id(), &key).await?;
    let value = p
        .str("value")
        .unwrap_or_else(|| app.key.decrypt_str(&cur.value_enc).unwrap_or_default());
    let masked = p.bool("masked")?.unwrap_or(cur.masked);
    let vtype = p.str("variable_type").unwrap_or(cur.variable_type.clone());
    super::projects::check_var(&key, &value, masked, &vtype)?;
    sqlx::query("UPDATE group_variables SET value_enc = ?, variable_type = ?, protected = ?, masked = ?, raw = ?, description = ? WHERE namespace_id = ? AND key = ?")
        .bind(app.key.encrypt_str(&value))
        .bind(&vtype)
        .bind(p.bool("protected")?.unwrap_or(cur.protected))
        .bind(masked)
        .bind(p.bool("raw")?.unwrap_or(cur.raw))
        .bind(if p.has("description") { p.str("description") } else { cur.description.clone() })
        .bind(ctx.id())
        .bind(&key)
        .execute(&app.db)
        .await?;
    Ok(Json(super::projects::var_json(
        &app,
        &load_var(&app, ctx.id(), &key).await?,
    )))
}

async fn delete_var(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    load_var(&app, ctx.id(), &key).await?;
    sqlx::query("DELETE FROM group_variables WHERE namespace_id = ? AND key = ?")
        .bind(ctx.id())
        .bind(&key)
        .execute(&app.db)
        .await?;
    Ok(no_content())
}

// ---- Labels ----

#[derive(sqlx::FromRow)]
struct LabelRow {
    id: i64,
    group_id: Option<i64>,
    name: String,
    color: String,
    description: Option<String>,
}

/// `counts`: the caller, to count what they can see in the projects below the group.
async fn label_json(
    app: &App,
    l: &LabelRow,
    g: &Namespace,
    counts: Option<&Auth>,
) -> ApiResult<Value> {
    let mut v = json!({
        "id": l.id, "name": l.name, "description": l.description, "text_color": super::issues::text_color(&l.color),
        "description_html": crate::markdown::render(l.description.as_deref().unwrap_or(""), None),
        "color": l.color, "archived": false, "subscribed": false, "priority": null, "is_project_label": false,
    });
    if let Some(auth) = counts {
        let user = auth.user.as_ref();
        let c = |of: &'static str, state: &'static str| {
            let visible = if of == "issue" {
                perm::visibility_filter(user)
            } else {
                perm::code_filter(user)
            };
            let (links, rows) = match of {
                "issue" => ("issue_labels", "issues"),
                _ => ("mr_labels", "merge_requests"),
            };
            async move {
                sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
                    "SELECT COUNT(*) FROM {links} x JOIN {rows} t ON t.id = x.{of}_id JOIN projects p ON p.id = t.project_id \
                     JOIN namespaces n ON n.id = p.namespace_id WHERE x.label_id = ? AND n.traversal LIKE ? AND t.state = '{state}' AND {visible}"
                )))
                .bind(l.id)
                .bind(format!("{}%", g.traversal))
                .fetch_one(&app.db)
                .await
            }
        };
        v["open_issues_count"] = json!(c("issue", "opened").await?);
        v["closed_issues_count"] = json!(c("issue", "closed").await?);
        v["open_merge_requests_count"] = json!(c("merge_request", "opened").await?);
    }
    let _ = l.group_id;
    Ok(v)
}

/// Labels of the group, and (`include_ancestor_groups`, default true) of the groups above.
async fn list_labels(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    let page = p.page()?;
    let ids = if p.bool("include_ancestor_groups")?.unwrap_or(true) {
        ctx.group.ancestors()
    } else {
        vec![ctx.id()]
    };
    let ids = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let search = p.text("search").map(|s| db::like_pattern(&s));
    let rows: Vec<LabelRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, group_id, name, color, description FROM labels WHERE group_id IN ({ids}) AND (?1 IS NULL OR name LIKE ?1 ESCAPE '\\') ORDER BY name LIMIT ?2 OFFSET ?3"
    )))
    .bind(&search)
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM labels WHERE group_id IN ({ids}) AND (?1 IS NULL OR name LIKE ?1 ESCAPE '\\')"
    )))
    .bind(&search)
    .fetch_one(&app.db)
    .await?;
    let counts = p.flag("with_counts")?.then_some(&auth);
    let mut items = vec![];
    for l in &rows {
        items.push(label_json(&app, l, &ctx.group, counts).await?);
    }
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

async fn find_label(app: &App, gid: i64, key: &str) -> ApiResult<LabelRow> {
    sqlx::query_as("SELECT id, group_id, name, color, description FROM labels WHERE group_id = ? AND (id = ? OR name = ?)")
        .bind(gid)
        .bind(key.parse::<i64>().ok())
        .bind(key)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Label"))
}

async fn get_label(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    let l = find_label(&app, ctx.id(), &key).await?;
    Ok(Json(label_json(&app, &l, &ctx.group, Some(&auth)).await?))
}

async fn create_label(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let name = p.req("name")?;
    super::issues::check_label_name(&name)?;
    let color = p.req("color")?;
    if !super::issues::valid_color(&color) {
        return Err(ApiError::validation("color", "must be a valid color code"));
    }
    let now = db::now();
    let res = sqlx::query("INSERT INTO labels (group_id, name, color, description, created_at, updated_at) VALUES (?,?,?,?,?,?)")
        .bind(ctx.id())
        .bind(name.trim())
        .bind(&color)
        .bind(p.str("description"))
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
    let l = find_label(&app, ctx.id(), name.trim()).await?;
    Ok(created(label_json(&app, &l, &ctx.group, None).await?))
}

async fn update_label(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, key)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let l = find_label(&app, ctx.id(), &key).await?;
    if let Some(n) = p.text("new_name") {
        super::issues::check_label_name(&n)?;
    }
    let color = p.text("color").unwrap_or(l.color.clone());
    if !super::issues::valid_color(&color) {
        return Err(ApiError::validation("color", "must be a valid color code"));
    }
    sqlx::query(
        "UPDATE labels SET name = ?, color = ?, description = ?, updated_at = ? WHERE id = ?",
    )
    .bind(p.text("new_name").unwrap_or(l.name.clone()))
    .bind(&color)
    .bind(if p.has("description") {
        p.str("description")
    } else {
        l.description.clone()
    })
    .bind(db::now())
    .bind(l.id)
    .execute(&app.db)
    .await?;
    let l = find_label(&app, ctx.id(), &l.id.to_string()).await?;
    Ok(Json(label_json(&app, &l, &ctx.group, None).await?))
}

async fn delete_label(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let l = find_label(&app, ctx.id(), &key).await?;
    sqlx::query("DELETE FROM labels WHERE id = ?")
        .bind(l.id)
        .execute(&app.db)
        .await?;
    Ok(no_content())
}

// ---- Milestones ----

fn milestone_json(app: &App, g: &Namespace, m: &MilestoneRow) -> Value {
    let expired = m
        .due_date
        .as_deref()
        .is_some_and(|d| d < db::today().as_str());
    json!({
        "id": m.id, "iid": m.iid, "group_id": m.group_id, "title": m.title, "description": m.description, "state": m.state,
        "created_at": m.created_at, "updated_at": m.updated_at, "due_date": m.due_date, "start_date": m.start_date,
        "expired": expired, "web_url": app.url(&format!("/groups/{}/-/milestones/{}", g.full_path, m.iid)),
    })
}

async fn find_milestone(app: &App, gid: i64, mid: i64) -> ApiResult<MilestoneRow> {
    sqlx::query_as("SELECT * FROM milestones WHERE group_id = ? AND id = ?")
        .bind(gid)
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
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    let page = p.page()?;
    let ids = if p.flag("include_ancestors")? || p.flag("include_parent_milestones")? {
        ctx.group.ancestors()
    } else {
        vec![ctx.id()]
    };
    let mut sql = vec![format!(
        "group_id IN ({})",
        ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
    )];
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
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(",")
        ));
    }
    let where_ = sql.join(" AND ");
    let mut q = sqlx::query_as::<_, MilestoneRow>(sqlx::AssertSqlSafe(format!(
        "SELECT * FROM milestones WHERE {where_} ORDER BY due_date IS NULL, due_date, id DESC LIMIT {} OFFSET {}",
        page.limit(),
        page.offset()
    )));
    let mut cq = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM milestones WHERE {where_}"
    )));
    for b in &binds {
        q = q.bind(b);
        cq = cq.bind(b);
    }
    let rows = q.fetch_all(&app.db).await?;
    let total = cq.fetch_one(&app.db).await?;
    let items = rows
        .iter()
        .map(|m| milestone_json(&app, &ctx.group, m))
        .collect();
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

async fn get_milestone(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, mid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    let m = find_milestone(&app, ctx.id(), mid).await?;
    Ok(Json(milestone_json(&app, &ctx.group, &m)))
}

async fn create_milestone(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let title = p.req("title")?;
    super::issues::check_milestone_dates(&p, None, None)?;
    let now = db::now();
    let mut tx = app.db.begin().await?;
    let iid: i64 = sqlx::query_scalar("UPDATE namespaces SET milestone_iid_seq = milestone_iid_seq + 1 WHERE id = ? RETURNING milestone_iid_seq")
        .bind(ctx.id())
        .fetch_one(&mut *tx)
        .await?;
    let mid: i64 = sqlx::query_scalar(
        "INSERT INTO milestones (group_id, iid, title, description, due_date, start_date, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(ctx.id())
    .bind(iid)
    .bind(&title)
    .bind(p.str("description").unwrap_or_default())
    .bind(p.text("due_date"))
    .bind(p.text("start_date"))
    .bind(&now)
    .bind(&now)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| match ApiError::from(e) {
        e if e.status == axum::http::StatusCode::CONFLICT => ApiError::validation("title", "has already been taken"),
        e => e,
    })?;
    tx.commit().await?;
    let m = find_milestone(&app, ctx.id(), mid).await?;
    Ok(created(milestone_json(&app, &ctx.group, &m)))
}

async fn update_milestone(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, mid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let m = find_milestone(&app, ctx.id(), mid).await?;
    let state = match p.str("state_event").as_deref() {
        Some("close") => "closed".to_string(),
        Some("activate") => "active".to_string(),
        None => m.state.clone(),
        Some(_) => return Err(ApiError::param("state_event does not have a valid value")),
    };
    super::issues::check_milestone_dates(&p, m.start_date.as_deref(), m.due_date.as_deref())?;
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
    let m = find_milestone(&app, ctx.id(), mid).await?;
    Ok(Json(milestone_json(&app, &ctx.group, &m)))
}

async fn delete_milestone(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, mid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(REPORTER)?;
    let m = find_milestone(&app, ctx.id(), mid).await?;
    sqlx::query("DELETE FROM milestones WHERE id = ?")
        .bind(m.id)
        .execute(&app.db)
        .await?;
    Ok(no_content())
}

// ---- Runners ----

/// `GET /groups/:id/runners`: the group runners of the group and the groups above, and instance
/// runners (`type` narrows the list).
async fn runners(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let kind = p.str("type");
    if kind
        .as_deref()
        .is_some_and(|k| !matches!(k, "instance_type" | "group_type" | "project_type"))
    {
        return Err(ApiError::param("type does not have a valid value"));
    }
    let ids = ctx
        .group
        .ancestors()
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let rows: Vec<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM runners WHERE runner_type = 'instance_type' \
         OR (runner_type = 'group_type' AND id IN (SELECT runner_id FROM runner_namespaces WHERE namespace_id IN ({ids}))) ORDER BY id"
    )))
    .fetch_all(&app.db)
    .await?;
    let mut out = vec![];
    for r in rows {
        let v = super::project_runners::row(&app, r).await?;
        if kind.as_deref().is_none_or(|k| v["runner_type"] == k) {
            out.push(v);
        }
    }
    Ok(Json(Value::Array(out)))
}

// ---- Transfer and resolve ----

/// `PUT P/transfer {namespace}` (project Owner): moves the project into another namespace where
/// the caller can create projects. The project keeps its id, so its repository stays in place.
async fn transfer(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(OWNER)?;
    let target = p.req("namespace")?;
    let mut map = serde_json::Map::new();
    map.insert("namespace_id".into(), json!(target));
    let ns = super::projects::target_namespace(
        &app,
        &auth,
        &Params::from_map(map),
        "namespace_id",
        &ctx.project.visibility,
    )
    .await?;
    if ns.id == ctx.project.namespace_id {
        return Err(ApiError::bad_request(
            "The project is already in this namespace",
        ));
    }
    let clash: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM projects WHERE namespace_id = ?1 AND path = ?2 COLLATE NOCASE UNION SELECT id FROM namespaces WHERE parent_id = ?1 AND path = ?2 COLLATE NOCASE",
    )
    .bind(ns.id)
    .bind(&ctx.project.path)
    .fetch_optional(&app.db)
    .await?;
    if clash.is_some() {
        return Err(ApiError::bad_request(
            "A project or group with the same path already exists in the target namespace",
        ));
    }
    let root = ns.full_path.split('/').next().unwrap_or_default();
    if let Some(name) = super::packages::npm::name_clash(&app, ctx.id(), root).await? {
        return Err(ApiError::bad_request(format!(
            "The npm package {name} already exists in another project of {root}"
        )));
    }
    if has_images(&app, Some(ctx.id()), "").await? {
        return Err(ApiError::bad_request(
            "The project has container images: delete them before transferring it",
        ));
    }
    sqlx::query("UPDATE projects SET namespace_id = ?, updated_at = ? WHERE id = ?")
        .bind(ns.id)
        .bind(db::now())
        .bind(ctx.id())
        .execute(&app.db)
        .await?;
    let project = crate::events::load_project(&app, ctx.id())
        .await?
        .ok_or_else(|| ApiError::not_found("Project"))?;
    let ctx = perm::ctx_for(&app, &auth, project).await?;
    Ok(Json(super::projects::project_json(&app, &ctx).await?))
}

/// Does the project, or any below a group (its traversal), have tagged images? Their names contain
/// the path.
pub(super) async fn has_images(
    app: &crate::state::App,
    project_id: Option<i64>,
    traversal: &str,
) -> ApiResult<bool> {
    let n: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM registry_tags t JOIN registry_repositories r ON r.id = t.repository_id JOIN projects p ON p.id = r.project_id \
         JOIN namespaces n ON n.id = p.namespace_id WHERE CASE WHEN ?1 IS NULL THEN n.traversal LIKE ?2 || '%' ELSE p.id = ?1 END LIMIT 1",
    )
    .bind(project_id)
    .bind(traversal)
    .fetch_optional(&app.db)
    .await?;
    Ok(n.is_some())
}

/// `GET /-/namespaces/resolve?path=a/b`: what a path without `/-/` is (user, group or project),
/// with the caller's role, for the SPA.
async fn resolve(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Json<Value>> {
    let path = p.req("path")?;
    let path = path.trim_matches('/');
    if let Some(n) = perm::find_namespace(&app, path)
        .await?
        .filter(|_| path.parse::<i64>().is_err())
    {
        if n.is_group() {
            let ctx = perm::group_ctx_for(&app, &auth, n).await?;
            return Ok(Json(
                json!({"kind": "group", "id": ctx.id(), "full_path": ctx.group.full_path, "access_level": ctx.access}),
            ));
        }
        return Ok(Json(
            json!({"kind": "user", "id": n.user_id, "namespace_id": n.id, "full_path": n.full_path}),
        ));
    }
    if path.contains('/') {
        let ctx = perm::project_ctx(&app, &auth, path).await?;
        return Ok(Json(
            json!({"kind": "project", "id": ctx.id(), "full_path": ctx.project.full_path(), "access_level": ctx.access}),
        ));
    }
    Err(ApiError::not_found("Namespace"))
}
