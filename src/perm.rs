//! Project lookup and permission checks (spec §9).

use crate::auth::{Auth, Via};
use crate::error::{ApiError, ApiResult};
use crate::models::{NAMESPACE_COLS, Namespace, OWNER, PROJECT_SELECT, Project, REPORTER, User};
use crate::state::App;

pub struct ProjectCtx {
    pub project: Project,
    /// Effective access level: membership (owner = 50), admins = 50, 0 for non-members.
    pub access: i64,
    /// Membership level as GitLab reports it in `permissions.project_access` (None for non-members).
    pub member_level: Option<i64>,
    pub user: Option<User>,
    /// Set when authenticated with a CI job token of this project.
    pub job_id: Option<i64>,
}

impl ProjectCtx {
    pub fn require(&self, level: i64) -> ApiResult<()> {
        if self.access >= level {
            Ok(())
        } else {
            Err(ApiError::forbidden())
        }
    }
    pub fn user(&self) -> ApiResult<&User> {
        self.user.as_ref().ok_or_else(ApiError::unauthorized)
    }
    /// Code, pipelines, artifacts: Reporter+ on private projects, anyone who can see public/internal ones.
    pub fn can_read_code(&self) -> bool {
        self.access >= REPORTER || self.project.visibility != "private" || self.job_id.is_some()
    }
    pub fn require_code(&self) -> ApiResult<()> {
        if self.can_read_code() {
            Ok(())
        } else {
            Err(ApiError::forbidden())
        }
    }
    /// Issues and comments: any logged-in user who can see the project (Guest+ or non-member of public/internal).
    pub fn require_participate(&self) -> ApiResult<()> {
        self.user()?;
        if self.job_id.is_some() {
            return Err(ApiError::forbidden());
        }
        Ok(())
    }
    pub fn is_reporter(&self) -> bool {
        self.access >= REPORTER
    }
    pub fn is_owner(&self) -> bool {
        self.access >= OWNER
    }
    pub fn id(&self) -> i64 {
        self.project.id
    }
}

pub async fn find_project(app: &App, id_or_path: &str) -> ApiResult<Option<Project>> {
    let id_or_path = id_or_path.trim_end_matches(".git");
    let p: Option<Project> = if let Ok(id) = id_or_path.parse::<i64>() {
        sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
            "{PROJECT_SELECT} WHERE p.id = ?"
        )))
        .bind(id)
        .fetch_optional(&app.db)
        .await?
    } else if let Some((ns, path)) = id_or_path.rsplit_once('/') {
        // `group/sub/project`: the namespace is everything before the last '/'.
        sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
            "{PROJECT_SELECT} WHERE n.full_path = ? AND p.path = ? COLLATE NOCASE"
        )))
        .bind(ns)
        .bind(path)
        .fetch_optional(&app.db)
        .await?
    } else {
        None
    };
    Ok(p)
}

/// The user's role on the project: Owner of a personal project, else the highest of the direct
/// membership and the memberships of the groups above it (E6.1).
pub async fn member_level(app: &App, project: &Project, user_id: i64) -> ApiResult<Option<i64>> {
    if project.owner_id == Some(user_id) {
        return Ok(Some(OWNER));
    }
    let row: Option<(i64,)> = sqlx::query_as(
        "SELECT access_level FROM project_members WHERE project_id = ? AND user_id = ? AND (expires_at IS NULL OR expires_at > date('now'))",
    )
    .bind(project.id)
    .bind(user_id)
    .fetch_optional(&app.db)
    .await?;
    let inherited = group_level(app, &project.group_ids(), user_id).await?;
    Ok(row.map(|r| r.0).max(inherited))
}

/// The highest membership of the user among the given groups.
pub async fn group_level(app: &App, group_ids: &[i64], user_id: i64) -> ApiResult<Option<i64>> {
    if group_ids.is_empty() {
        return Ok(None);
    }
    let ids = group_ids
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT MAX(access_level) FROM group_members WHERE user_id = ? AND namespace_id IN ({ids}) AND (expires_at IS NULL OR expires_at > date('now'))"
    )))
    .bind(user_id)
    .fetch_one(&app.db)
    .await?)
}

/// A namespace by id or full path.
pub async fn find_namespace(app: &App, id_or_path: &str) -> ApiResult<Option<Namespace>> {
    let (col, val) = match id_or_path.parse::<i64>() {
        Ok(_) => ("id", id_or_path),
        Err(_) => ("full_path", id_or_path.trim_matches('/')),
    };
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {NAMESPACE_COLS} FROM namespaces WHERE {col} = ?"
    )))
    .bind(val)
    .fetch_optional(&app.db)
    .await?)
}

pub async fn user_namespace(app: &App, user_id: i64) -> ApiResult<Namespace> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {NAMESPACE_COLS} FROM namespaces WHERE user_id = ?"
    )))
    .bind(user_id)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found("Namespace"))
}

pub struct GroupCtx {
    pub group: Namespace,
    /// Effective role (inherited from ancestors; admins are Owners); 0 for non-members.
    pub access: i64,
}

impl GroupCtx {
    pub fn require(&self, level: i64) -> ApiResult<()> {
        if self.access >= level {
            Ok(())
        } else {
            Err(ApiError::forbidden())
        }
    }
    pub fn id(&self) -> i64 {
        self.group.id
    }
}

/// Resolves a group by id or full path; 404 when the caller can't see it (like GitLab): a group is
/// visible when public, internal to signed-in users, or to members of it, of a group above it, or
/// of anything below it.
pub async fn group_ctx(app: &App, auth: &Auth, id_or_path: &str) -> ApiResult<GroupCtx> {
    let g = find_namespace(app, id_or_path)
        .await?
        .filter(Namespace::is_group)
        .ok_or_else(|| ApiError::not_found("Group"))?;
    group_ctx_for(app, auth, g).await
}

pub async fn group_ctx_for(app: &App, auth: &Auth, g: Namespace) -> ApiResult<GroupCtx> {
    if matches!(auth.via, Via::Job { .. }) {
        return Err(ApiError::not_found("Group"));
    }
    let user = auth.user.clone();
    let access = match &user {
        Some(u) if u.is_admin => OWNER,
        Some(u) => group_level(app, &g.ancestors(), u.id).await?.unwrap_or(0),
        None => 0,
    };
    let below = match &user {
        Some(u) if access == 0 && g.visibility == "private" => {
            let like = format!("{}%", g.traversal);
            let n: i64 = sqlx::query_scalar(
                "SELECT (SELECT COUNT(*) FROM group_members gm JOIN namespaces x ON x.id = gm.namespace_id WHERE gm.user_id = ?1 AND x.traversal LIKE ?2 AND (gm.expires_at IS NULL OR gm.expires_at > date('now'))) \
                 + (SELECT COUNT(*) FROM project_members m JOIN projects p ON p.id = m.project_id JOIN namespaces x ON x.id = p.namespace_id WHERE m.user_id = ?1 AND x.traversal LIKE ?2 AND (m.expires_at IS NULL OR m.expires_at > date('now')))",
            )
            .bind(u.id)
            .bind(&like)
            .fetch_one(&app.db)
            .await?;
            n > 0
        }
        _ => false,
    };
    let visible = access > 0
        || below
        || g.visibility == "public"
        || (g.visibility == "internal" && user.is_some());
    if !visible {
        return Err(ApiError::not_found("Group"));
    }
    Ok(GroupCtx { group: g, access })
}

/// SQL fragment restricting `namespaces g` (groups) to those visible to the user.
pub fn group_visibility_filter(user: Option<&User>) -> String {
    match user {
        Some(u) if u.is_admin => "1=1".into(),
        Some(u) => format!(
            "(g.visibility IN ('public','internal') OR EXISTS (SELECT 1 FROM group_members gm WHERE gm.user_id = {id} AND (gm.expires_at IS NULL OR gm.expires_at > date('now')) \
             AND (instr(g.traversal, '/' || gm.namespace_id || '/') > 0 OR instr((SELECT x.traversal FROM namespaces x WHERE x.id = gm.namespace_id), g.traversal) = 1)) \
             OR EXISTS (SELECT 1 FROM project_members m JOIN projects mp ON mp.id = m.project_id JOIN namespaces x ON x.id = mp.namespace_id \
             WHERE m.user_id = {id} AND (m.expires_at IS NULL OR m.expires_at > date('now')) AND instr(x.traversal, g.traversal) = 1))",
            id = u.id
        ),
        None => "g.visibility = 'public'".into(),
    }
}

/// Can `user` (None = anonymous) see the project at all?
pub fn visible(project: &Project, user: Option<&User>, member: Option<i64>) -> bool {
    member.is_some()
        || user.is_some_and(|u| u.is_admin)
        || project.visibility == "public"
        || (project.visibility == "internal" && user.is_some())
}

/// Resolves `:id` and checks visibility; 404 when the caller can't see the project (like GitLab).
pub async fn project_ctx(app: &App, auth: &Auth, id_or_path: &str) -> ApiResult<ProjectCtx> {
    let project = find_project(app, id_or_path)
        .await?
        .ok_or_else(|| ApiError::not_found("Project"))?;
    ctx_for(app, auth, project).await
}

pub async fn ctx_for(app: &App, auth: &Auth, project: Project) -> ApiResult<ProjectCtx> {
    if let Via::Job { job_id, project_id } = auth.via {
        if project_id != project.id {
            return Err(ApiError::not_found("Project"));
        }
        return Ok(ProjectCtx {
            project,
            access: 0,
            member_level: None,
            user: auth.user.clone(),
            job_id: Some(job_id),
        });
    }
    if let Via::Mcp {
        projects: Some(ids),
        ..
    } = &auth.via
        && !ids.contains(&project.id)
    {
        return Err(ApiError::not_found("Project"));
    }
    let user = auth.user.clone();
    let member = match &user {
        Some(u) => member_level(app, &project, u.id).await?,
        None => None,
    };
    if !visible(&project, user.as_ref(), member) {
        return Err(ApiError::not_found("Project"));
    }
    let mut access = member.unwrap_or(0);
    if user.as_ref().is_some_and(|u| u.is_admin) {
        access = OWNER;
    } else if access == 0 && user.is_some() {
        // Non-members of visible projects act as guests (create issues, comment).
        access = 0;
    }
    Ok(ProjectCtx {
        project,
        access,
        member_level: member,
        user,
        job_id: None,
    })
}

/// SQL fragment restricting `projects p` to those visible to the user.
pub fn visibility_filter(user: Option<&User>) -> String {
    match user {
        Some(u) if u.is_admin => "1=1".into(),
        Some(u) => format!(
            "(p.visibility IN ('public','internal') OR {})",
            membership_filter(u.id)
        ),
        None => "p.visibility = 'public'".into(),
    }
}

/// `visibility_filter` narrowed to projects whose code, and so whose merge requests, the user reads
/// (`ProjectCtx::can_read_code`).
pub fn code_filter(user: Option<&User>) -> String {
    match user {
        Some(u) if u.is_admin => "1=1".into(),
        Some(u) => format!(
            "(p.visibility IN ('public','internal') OR {})",
            access_filter(u.id, REPORTER)
        ),
        None => "p.visibility = 'public'".into(),
    }
}

/// SQL fragment for projects the user is a member of: owner of the personal namespace, direct
/// member, or member of a group above (`projects p` only, no other alias needed).
pub fn membership_filter(user_id: i64) -> String {
    format!(
        "(EXISTS (SELECT 1 FROM namespaces un WHERE un.id = p.namespace_id AND un.user_id = {user_id}) \
         OR EXISTS (SELECT 1 FROM project_members m WHERE m.project_id = p.id AND m.user_id = {user_id} AND (m.expires_at IS NULL OR m.expires_at > date('now'))) \
         OR EXISTS (SELECT 1 FROM namespaces gn JOIN group_members gm ON instr(gn.traversal, '/' || gm.namespace_id || '/') > 0 \
            WHERE gn.id = p.namespace_id AND gm.user_id = {user_id} AND (gm.expires_at IS NULL OR gm.expires_at > date('now'))))"
    )
}

/// `membership_filter` with at least `level` (Owner of a personal namespace counts as 50).
pub fn access_filter(user_id: i64, level: i64) -> String {
    format!(
        "(EXISTS (SELECT 1 FROM namespaces un WHERE un.id = p.namespace_id AND un.user_id = {user_id}) \
         OR EXISTS (SELECT 1 FROM project_members m WHERE m.project_id = p.id AND m.user_id = {user_id} AND m.access_level >= {level} AND (m.expires_at IS NULL OR m.expires_at > date('now'))) \
         OR EXISTS (SELECT 1 FROM namespaces gn JOIN group_members gm ON instr(gn.traversal, '/' || gm.namespace_id || '/') > 0 \
            WHERE gn.id = p.namespace_id AND gm.user_id = {user_id} AND gm.access_level >= {level} AND (gm.expires_at IS NULL OR gm.expires_at > date('now'))))"
    )
}
