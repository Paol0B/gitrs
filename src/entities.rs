//! JSON representations in GitLab API v4 format, shared by several endpoints.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::error::ApiResult;
use crate::git::repo::CommitInfo;
use crate::models::{Project, User};
use crate::state::App;

pub fn user_basic(app: &App, u: &User) -> Value {
    json!({
        "id": u.id, "username": u.username, "public_email": u.public_email, "name": u.name,
        "state": u.state, "locked": u.state == "blocked", "avatar_url": crate::avatars::user_url(app, u), "avatar_path": null,
        "web_url": app.url(&format!("/{}", u.username)),
    })
}

pub fn user_opt(app: &App, u: Option<&User>) -> Value {
    u.map(|u| user_basic(app, u)).unwrap_or(Value::Null)
}

pub fn user_profile(app: &App, u: &User) -> Value {
    let mut v = user_basic(app, u);
    let o = v.as_object_mut().unwrap();
    o.insert("created_at".into(), json!(u.created_at));
    o.insert("bio".into(), json!(u.bio));
    o.insert("bot".into(), json!(false));
    for k in ["linkedin", "twitter", "discord", "github"] {
        o.insert(k.into(), json!(""));
    }
    o.insert("location".into(), json!(u.location));
    o.insert("website_url".into(), json!(u.website_url));
    o.insert("job_title".into(), json!(u.job_title));
    o.insert("pronouns".into(), json!(u.pronouns));
    o.insert("organization".into(), json!(u.organization));
    let work = match (u.job_title.is_empty(), u.organization.is_empty()) {
        (false, false) => format!("{} at {}", u.job_title, u.organization),
        (false, true) => u.job_title.clone(),
        (true, false) => u.organization.clone(),
        (true, true) => String::new(),
    };
    o.insert("work_information".into(), json!(work));
    o.insert("local_time".into(), Value::Null);
    o.insert(
        "bio_html".into(),
        json!(crate::markdown::render(&u.bio, None)),
    );
    v
}

/// `GET /user`: the current user's own view.
pub async fn user_self(app: &App, u: &User) -> ApiResult<Value> {
    let mut v = user_profile(app, u);
    let two_fa = crate::auth::routes::mfa_methods(app, u.id).await?;
    let identities: Vec<(String, String)> =
        sqlx::query_as("SELECT provider, subject FROM oidc_identities WHERE user_id = ?")
            .bind(u.id)
            .fetch_all(&app.db)
            .await?;
    let o = v.as_object_mut().unwrap();
    o.remove("bio_html");
    o.insert("last_sign_in_at".into(), Value::Null);
    o.insert("confirmed_at".into(), json!(u.created_at));
    o.insert("last_activity_on".into(), json!(u.last_activity_on));
    o.insert("email".into(), json!(u.public_email));
    o.insert("theme_id".into(), json!(u.theme_id));
    o.insert("color_scheme_id".into(), json!(u.color_scheme_id));
    o.insert("projects_limit".into(), json!(100000));
    o.insert("current_sign_in_at".into(), Value::Null);
    o.insert(
        "identities".into(),
        json!(
            identities
                .iter()
                .map(|(p, s)| json!({"provider": p, "extern_uid": s}))
                .collect::<Vec<_>>()
        ),
    );
    o.insert("can_create_group".into(), json!(false));
    o.insert("can_create_project".into(), json!(true));
    o.insert("two_factor_enabled".into(), json!(!two_fa.is_empty()));
    o.insert("external".into(), json!(false));
    o.insert("private_profile".into(), json!(false));
    o.insert(
        "commit_email".into(),
        json!(crate::git::cmd::user_email(app, u).await),
    );
    o.insert("commit_email_id".into(), json!(u.commit_email_id));
    o.insert("is_admin".into(), json!(u.is_admin));
    Ok(v)
}

pub async fn users_by_ids(app: &App, ids: &[i64]) -> ApiResult<HashMap<i64, User>> {
    let mut ids: Vec<i64> = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let list = ids
        .iter()
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let users: Vec<User> = sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
        "SELECT * FROM users WHERE id IN ({list})"
    )))
    .fetch_all(&app.db)
    .await?;
    Ok(users.into_iter().map(|u| (u.id, u)).collect())
}

/// GitLab's namespace object; `avatar`: the user's or the group's.
pub fn namespace_json(app: &App, n: &crate::models::Namespace, avatar: Value) -> Value {
    json!({
        "id": n.id, "name": n.name, "path": n.path, "kind": n.kind, "full_path": n.full_path,
        "parent_id": n.parent_id, "avatar_url": avatar, "web_url": namespace_url(app, &n.kind, &n.full_path),
    })
}

/// Groups live under `/groups/<full path>` in the UI, users at `/<username>`.
pub fn namespace_url(app: &App, kind: &str, full_path: &str) -> String {
    if kind == "group" {
        app.url(&format!("/groups/{full_path}"))
    } else {
        app.url(&format!("/{full_path}"))
    }
}

pub fn namespace_of(app: &App, p: &Project) -> Value {
    let ids = crate::models::traversal_ids(&p.namespace_traversal);
    json!({
        "id": p.namespace_id, "name": p.owner_name, "path": p.owner_username.rsplit('/').next(), "kind": p.namespace_kind,
        "full_path": p.owner_username, "parent_id": ids.len().checked_sub(2).map(|i| ids[i]), "avatar_url": null,
        "web_url": namespace_url(app, &p.namespace_kind, &p.owner_username),
    })
}

pub fn project_url(app: &App, p: &Project) -> String {
    app.url(&format!("/{}", p.full_path()))
}

pub fn project_identity(p: &Project) -> Value {
    json!({
        "id": p.id, "description": p.description, "name": p.name, "name_with_namespace": p.full_name(),
        "path": p.path, "path_with_namespace": p.full_path(), "created_at": p.created_at,
    })
}

pub struct ProjectExtras {
    pub empty_repo: bool,
    pub open_issues_count: i64,
    pub member_level: Option<i64>,
    pub owner: Option<User>,
    pub readme: Option<String>,
    pub forks_count: i64,
    pub forked_from: Option<Project>,
}

/// Full project entity (`APIEntities::ProjectWithAccess`).
pub fn project(app: &App, p: &Project, x: &ProjectExtras) -> Value {
    let web = project_url(app, p);
    let base = format!("{}/api/v4/projects/{}", app.cfg.external_url, p.id);
    json!({
        "id": p.id, "description": p.description, "description_html": crate::markdown::render(&p.description, Some(p)),
        "name": p.name, "name_with_namespace": p.full_name(), "path": p.path, "path_with_namespace": p.full_path(),
        "created_at": p.created_at, "updated_at": p.updated_at, "default_branch": p.default_branch,
        "tag_list": [], "topics": [], "ssh_url_to_repo": null,
        "http_url_to_repo": format!("{web}.git"), "web_url": web,
        "readme_url": x.readme.as_ref().map(|r| format!("{web}/-/blob/{}/{r}", p.default_branch.as_deref().unwrap_or("main"))),
        "forks_count": x.forks_count, "license_url": null, "license": null, "avatar_url": crate::avatars::project_url(app, p), "star_count": 0,
        "last_activity_at": p.last_activity_at, "visibility": p.visibility,
        "namespace": namespace_of(app, p), "container_registry_image_prefix": crate::registry::image_prefix(app, p),
        "_links": {
            "self": base, "issues": format!("{base}/issues"), "merge_requests": format!("{base}/merge_requests"),
            "repo_branches": format!("{base}/repository/branches"), "labels": format!("{base}/labels"),
            "events": format!("{base}/events"), "members": format!("{base}/members"),
            "cluster_agents": null,
        },
        "packages_enabled": app.cfg.packages_enabled, "empty_repo": x.empty_repo, "archived": false,
        "owner": x.owner.as_ref().map(|u| user_basic(app, u)),
        "resolve_outdated_diff_discussions": false, "repository_object_format": "sha1",
        "issues_enabled": true, "merge_requests_enabled": true, "wiki_enabled": true, "jobs_enabled": true,
        "snippets_enabled": true, "container_registry_enabled": app.cfg.registry_enabled, "service_desk_enabled": false,
        "can_create_merge_request_in": x.member_level.is_some_and(|l| l >= crate::models::DEVELOPER),
        "issues_access_level": "enabled", "repository_access_level": "enabled", "merge_requests_access_level": "enabled",
        "forking_access_level": "enabled", "wiki_access_level": "enabled", "builds_access_level": "enabled",
        "snippets_access_level": "enabled", "pages_access_level": "disabled", "analytics_access_level": "disabled",
        "container_registry_access_level": if app.cfg.registry_enabled { "enabled" } else { "disabled" }, "security_and_compliance_access_level": "disabled",
        "releases_access_level": "enabled", "environments_access_level": "disabled", "feature_flags_access_level": "disabled",
        "infrastructure_access_level": "disabled", "monitor_access_level": "disabled",
        "model_experiments_access_level": "disabled", "model_registry_access_level": "disabled",
        "package_registry_access_level": if app.cfg.packages_enabled { "enabled" } else { "disabled" },
        "emails_disabled": true, "emails_enabled": false, "shared_runners_enabled": p.shared_runners_enabled,
        "lfs_enabled": p.lfs_enabled && app.cfg.lfs_enabled,
        "forked_from_project": x.forked_from.as_ref().map(project_identity),
        "creator_id": p.created_by_id.or(p.owner_id), "mr_default_target_self": p.forked_from_id.is_none(),
        "import_status": p.import_status, "import_error": p.import_error, "open_issues_count": x.open_issues_count,
        "ci_default_git_depth": 20, "ci_config_path": p.ci_config_path, "public_jobs": true,
        "shared_with_groups": [], "only_allow_merge_if_pipeline_succeeds": p.only_allow_merge_if_pipeline_succeeds,
        "allow_merge_on_skipped_pipeline": false, "request_access_enabled": false,
        "only_allow_merge_if_all_discussions_are_resolved": p.only_allow_merge_if_all_discussions_are_resolved,
        "remove_source_branch_after_merge": p.remove_source_branch_after_merge,
        "printing_merge_request_link_enabled": false, "merge_method": p.merge_method, "squash_option": p.squash_option,
        "autoclose_referenced_issues": true, "approvals_before_merge": p.approvals_before_merge,
        "merge_requests_author_approval": p.merge_requests_author_approval, "reset_approvals_on_push": p.reset_approvals_on_push,
        "build_timeout": app.cfg.default_job_timeout, "max_artifacts_size": app.cfg.max_artifact_size / (1 << 20),
        "permissions": {
            "project_access": x.member_level.map(|l| json!({"access_level": l, "notification_level": 3})),
            "group_access": null,
        },
    })
}

pub async fn project_extras(
    app: &App,
    p: &Project,
    member_level: Option<i64>,
    with_owner: bool,
) -> ApiResult<ProjectExtras> {
    let path = app.cfg.repo_path(p.id);
    let empty_repo = app
        .repos
        .with(path, |r| Ok(crate::git::repo::is_empty(r)))
        .await
        .unwrap_or(true);
    let (open_issues_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM issues WHERE project_id = ? AND state = 'opened'")
            .bind(p.id)
            .fetch_one(&app.db)
            .await?;
    let owner = if with_owner {
        match p.owner_id {
            Some(o) => crate::auth::user_by_id(app, o).await?,
            None => None,
        }
    } else {
        None
    };
    let forks_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM projects WHERE forked_from_id = ?")
            .bind(p.id)
            .fetch_one(&app.db)
            .await?;
    let forked_from = match p.forked_from_id {
        Some(f) => crate::events::load_project(app, f).await?,
        None => None,
    };
    Ok(ProjectExtras {
        empty_repo,
        open_issues_count,
        member_level,
        owner,
        readme: None,
        forks_count,
        forked_from,
    })
}

pub fn commit(app: &App, p: &Project, c: &CommitInfo) -> Value {
    json!({
        "id": c.id, "short_id": c.short_id(), "created_at": c.committer.time, "parent_ids": c.parents,
        "title": c.title(), "message": c.message, "author_name": c.author.name, "author_email": c.author.email,
        "authored_date": c.author.time, "committer_name": c.committer.name, "committer_email": c.committer.email,
        "committed_date": c.committer.time, "trailers": {}, "extended_trailers": {},
        "web_url": format!("{}/-/commit/{}", project_url(app, p), c.id),
    })
}

/// What the noreply addresses of this instance end with, in lower case.
pub fn noreply_suffix(app: &App) -> String {
    format!("@users.noreply.{}", app.cfg.host.to_lowercase())
}

/// Is this the noreply address of some account? It belongs to the account it names: nobody can
/// claim or confirm it.
pub fn is_noreply(app: &App, email: &str) -> bool {
    email.trim().to_lowercase().ends_with(&noreply_suffix(app))
}

/// Users that commit emails belong to: their confirmed emails (E2.1) or the
/// `<username>@users.noreply.<host>` address gitrs writes in web commits. Keys are lowercased
/// emails. One query (C07).
pub async fn users_by_emails(
    app: &App,
    emails: &std::collections::BTreeSet<String>,
) -> ApiResult<HashMap<String, User>> {
    if emails.is_empty() {
        return Ok(HashMap::new());
    }
    let suffix = noreply_suffix(app);
    let names: Vec<&str> = emails
        .iter()
        .filter_map(|e| e.strip_suffix(&suffix))
        .collect();
    let marks = |n: usize| vec!["?"; n.max(1)].join(",");
    let sql = format!(
        "SELECT u.*, lower(e.email) AS matched FROM users u LEFT JOIN user_emails e ON e.user_id = u.id AND e.confirmed_at IS NOT NULL \
         AND lower(e.email) IN ({}) WHERE u.state != 'pending' AND (e.id IS NOT NULL OR lower(u.username) IN ({}))",
        marks(emails.len()),
        marks(names.len())
    );
    let mut q = sqlx::query(sqlx::AssertSqlSafe(&*sql));
    for e in emails {
        q = q.bind(e);
    }
    if names.is_empty() {
        q = q.bind("");
    }
    for n in &names {
        q = q.bind(*n);
    }
    let mut out = HashMap::new();
    for row in q.fetch_all(&app.db).await? {
        use sqlx::{FromRow, Row};
        let u = User::from_row(&row)?;
        if let Some(e) = row.try_get::<Option<String>, _>("matched")?
            && !e.ends_with(&suffix)
        {
            out.insert(e, u.clone());
        }
        let noreply = format!("{}{suffix}", u.username.to_lowercase());
        if emails.contains(&noreply) {
            out.insert(noreply, u);
        }
    }
    Ok(out)
}

/// Sets `author` and `committer` (user or null) on every commit object inside `v` (objects with
/// `author_email` and `committer_email`), with one user query for all of them (C07).
pub async fn attach_commit_users(app: &App, v: &mut [Value]) -> ApiResult<()> {
    fn walk(v: &mut Value, f: &mut dyn FnMut(&mut serde_json::Map<String, Value>)) {
        match v {
            Value::Array(a) => a.iter_mut().for_each(|x| walk(x, f)),
            Value::Object(o) => {
                if o.contains_key("author_email") && o.contains_key("committer_email") {
                    f(o);
                }
                o.values_mut().for_each(|x| walk(x, f));
            }
            _ => {}
        }
    }
    let email = |o: &serde_json::Map<String, Value>, k: &str| {
        o.get(k).and_then(Value::as_str).map(str::to_lowercase)
    };
    let mut emails = std::collections::BTreeSet::new();
    v.iter_mut().for_each(|v| {
        walk(v, &mut |o| {
            emails.extend(email(o, "author_email"));
            emails.extend(email(o, "committer_email"));
        })
    });
    let users = users_by_emails(app, &emails).await?;
    v.iter_mut().for_each(|v| {
        walk(v, &mut |o| {
            for (k, e) in [("author", "author_email"), ("committer", "committer_email")] {
                let u = email(o, e).and_then(|e| users.get(&e));
                o.insert(k.into(), user_opt(app, u));
            }
        })
    });
    Ok(())
}

#[derive(sqlx::FromRow, Clone)]
pub struct MilestoneRow {
    pub id: i64,
    pub project_id: Option<i64>,
    pub group_id: Option<i64>,
    pub iid: i64,
    pub title: String,
    pub description: String,
    pub state: String,
    pub due_date: Option<String>,
    pub start_date: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

pub fn milestone(app: &App, p: &Project, m: &MilestoneRow) -> Value {
    let expired = m
        .due_date
        .as_deref()
        .is_some_and(|d| d < crate::db::today().as_str());
    json!({
        "id": m.id, "iid": m.iid, "project_id": m.project_id, "group_id": m.group_id, "title": m.title, "description": m.description,
        "state": m.state, "created_at": m.created_at, "updated_at": m.updated_at, "due_date": m.due_date,
        "start_date": m.start_date, "expired": expired,
        "web_url": match m.group_id.and_then(|g| p.group_path(g)) {
            Some(g) => app.url(&format!("/groups/{g}/-/milestones/{}", m.iid)),
            None => format!("{}/-/milestones/{}", project_url(app, p), m.iid),
        },
    })
}

pub async fn milestone_by_id(app: &App, id: Option<i64>) -> ApiResult<Option<MilestoneRow>> {
    match id {
        Some(id) => Ok(sqlx::query_as("SELECT * FROM milestones WHERE id = ?")
            .bind(id)
            .fetch_optional(&app.db)
            .await?),
        None => Ok(None),
    }
}

pub fn time_stats() -> Value {
    json!({"time_estimate": 0, "total_time_spent": 0, "human_time_estimate": null, "human_total_time_spent": null})
}

/// GitLab's task list counting on markdown descriptions.
pub fn task_status(text: &str) -> Value {
    let t = crate::markdown::tasks(text);
    json!({"count": t.len(), "completed_count": t.iter().filter(|x| x.0).count()})
}

pub fn references(p: &Project, sigil: char, iid: i64) -> Value {
    json!({"short": format!("{sigil}{iid}"), "relative": format!("{sigil}{iid}"), "full": format!("{}{sigil}{iid}", p.full_path())})
}
