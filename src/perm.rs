//! Project lookup and permission checks (spec §9).

use crate::auth::{Auth, Via};
use crate::error::{ApiError, ApiResult};
use crate::models::{OWNER, PROJECT_SELECT, Project, REPORTER, User};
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
    } else if let Some((ns, path)) = id_or_path.split_once('/') {
        sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
            "{PROJECT_SELECT} WHERE u.username = ? COLLATE NOCASE AND p.path = ? COLLATE NOCASE"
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

pub async fn member_level(app: &App, project: &Project, user_id: i64) -> ApiResult<Option<i64>> {
    if project.owner_id == user_id {
        return Ok(Some(OWNER));
    }
    let row: Option<(i64,)> = sqlx::query_as(
        "SELECT access_level FROM project_members WHERE project_id = ? AND user_id = ? AND (expires_at IS NULL OR expires_at > date('now'))",
    )
    .bind(project.id)
    .bind(user_id)
    .fetch_optional(&app.db)
    .await?;
    Ok(row.map(|r| r.0))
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
            "(p.visibility IN ('public','internal') OR p.owner_id = {id} OR EXISTS (SELECT 1 FROM project_members m WHERE m.project_id = p.id AND m.user_id = {id}))",
            id = u.id
        ),
        None => "p.visibility = 'public'".into(),
    }
}

/// SQL fragment for projects where the user can read code/issues details, used by cross-project lists.
pub fn membership_filter(user_id: i64) -> String {
    format!(
        "(p.owner_id = {user_id} OR EXISTS (SELECT 1 FROM project_members m WHERE m.project_id = p.id AND m.user_id = {user_id}))"
    )
}
