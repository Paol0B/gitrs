//! Projects, uploads, members, protected branches, CI variables, webhooks.

use axum::extract::{Multipart, Path, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::{created, no_content};
use crate::auth::Auth;
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::git::cmd;
use crate::models::{
    MAINTAINER, Namespace, OWNER, Project, User, valid_access_level, valid_path, visibility_rank,
};
use crate::params::{Params, paginated};
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v4/projects", get(list).post(create))
        .route(
            "/api/v4/projects/{id}",
            get(show).put(update).delete(remove),
        )
        .route("/api/v4/projects/{id}/languages", get(languages))
        .route(
            "/api/v4/projects/{id}/uploads",
            post(upload).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route(
            "/api/v4/projects/{id}/members",
            get(members).post(add_member),
        )
        .route("/api/v4/projects/{id}/members/all", get(members_all))
        .route(
            "/api/v4/projects/{id}/members/{user_id}",
            get(get_member).put(update_member).delete(remove_member),
        )
        .route(
            "/api/v4/projects/{id}/protected_branches",
            get(list_protected).post(protect),
        )
        .route(
            "/api/v4/projects/{id}/protected_branches/{name}",
            get(get_protected).delete(unprotect).patch(update_protected),
        )
        .route(
            "/api/v4/projects/{id}/variables",
            get(list_vars).post(create_var),
        )
        .route(
            "/api/v4/projects/{id}/variables/{key}",
            get(get_var).put(update_var).delete(delete_var),
        )
        .route(
            "/api/v4/projects/{id}/hooks",
            get(list_hooks).post(create_hook),
        )
        .route(
            "/api/v4/projects/{id}/hooks/{hook_id}",
            get(get_hook).put(update_hook).delete(delete_hook),
        )
}

async fn list(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    super::project_list(&app, &auth, &p, None).await
}

pub async fn project_json(app: &App, ctx: &ProjectCtx) -> ApiResult<Value> {
    let mut x = entities::project_extras(app, &ctx.project, ctx.member_level, true).await?;
    if !x.empty_repo
        && let Some(b) = ctx.project.default_branch.clone()
    {
        x.readme = app
            .repos
            .with(app.cfg.repo_path(ctx.project.id), move |r| {
                let Some(c) = crate::git::repo::resolve_commit(r, &b) else {
                    return Ok(None);
                };
                let entries = crate::git::repo::tree(r, c, "", false)?.unwrap_or_default();
                Ok(entries
                    .into_iter()
                    .find(|e| e.kind == "blob" && e.name.to_lowercase().starts_with("readme"))
                    .map(|e| e.name))
            })
            .await?;
    }
    // A job token reads its own project only.
    let viewer = ctx.user.as_ref().filter(|_| ctx.job_id.is_none());
    hide_origin(app, viewer, &mut x).await?;
    Ok(entities::project(app, &ctx.project, &x))
}

/// The fork's origin is named only to those who can see it.
pub async fn hide_origin(
    app: &App,
    user: Option<&User>,
    x: &mut entities::ProjectExtras,
) -> ApiResult<()> {
    if let Some(f) = &x.forked_from {
        let member = match user {
            Some(u) => perm::member_level(app, f, u.id).await?,
            None => None,
        };
        if !perm::visible(f, user, member) {
            x.forked_from = None;
        }
    }
    Ok(())
}

/// GitLab's `GET /projects/:id/languages`: each language's share of the default branch, in percent.
async fn languages(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ctx = super::repository::code_ctx(&app, &auth, &id).await?;
    let mut out = serde_json::Map::new();
    if let Some(head) = super::repository::default_head(&app, &ctx).await {
        let pid = ctx.id();
        let langs = app
            .repos
            .with(app.cfg.repo_path(pid), move |r| {
                crate::git::languages::breakdown(r, pid, head)
            })
            .await?;
        for (lang, share) in langs {
            out.insert(lang.to_string(), json!(share));
        }
    }
    Ok(Json(Value::Object(out)))
}

async fn show(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let mut v = project_json(&app, &ctx).await?;
    if p.flag("statistics")? && ctx.can_read_code() {
        v["statistics"] = statistics(&app, &ctx.project).await?;
    }
    Ok(Json(v))
}

/// `statistics=true`: commit count of the default branch (`git rev-list --count`, a full-history
/// walk done by the git binary) and on-disk sizes.
async fn statistics(app: &App, p: &Project) -> ApiResult<Value> {
    let dir = app.cfg.repo_path(p.id);
    let commits = match &p.default_branch {
        Some(b) => {
            let out = cmd::run(
                app,
                &dir,
                &["rev-list", "--count", &format!("refs/heads/{b}"), "--"],
                None,
                &[],
            )
            .await?;
            if out.ok() {
                out.text().trim().parse::<i64>().unwrap_or(0)
            } else {
                0
            }
        }
        None => 0,
    };
    fn du(path: &std::path::Path) -> u64 {
        let Ok(rd) = std::fs::read_dir(path) else {
            return 0;
        };
        rd.flatten()
            .map(|e| match e.file_type() {
                Ok(t) if t.is_dir() => du(&e.path()),
                Ok(_) => e.metadata().map(|m| m.len()).unwrap_or(0),
                Err(_) => 0,
            })
            .sum()
    }
    let data = app.cfg.data_dir.clone();
    let id = p.id;
    let (repo, artifacts, uploads) = tokio::task::spawn_blocking(move || {
        (
            du(&data.join("repos").join(format!("{id}.git"))),
            du(&data.join("artifacts").join(id.to_string())),
            du(&data.join("uploads").join(id.to_string())),
        )
    })
    .await
    .map_err(ApiError::internal)?;
    Ok(json!({
        "commit_count": commits, "storage_size": repo + artifacts + uploads, "repository_size": repo,
        "wiki_size": 0, "lfs_objects_size": 0, "job_artifacts_size": artifacts, "pipeline_artifacts_size": 0,
        "packages_size": 0, "snippets_size": 0, "uploads_size": uploads, "container_registry_size": 0,
    }))
}

fn visibility(p: &Params) -> ApiResult<Option<String>> {
    match p.str("visibility") {
        None => Ok(None),
        Some(v) if matches!(v.as_str(), "private" | "internal" | "public") => Ok(Some(v)),
        Some(_) => Err(ApiError::param("visibility does not have a valid value")),
    }
}

fn path_from_name(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    s.trim_matches(|c: char| !c.is_ascii_alphanumeric())
        .to_string()
}

async fn create(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    let user = auth.user()?.clone();
    let name = p.text("name");
    let path = p.text("path");
    let (name, path) = match (name, path) {
        (Some(n), Some(pa)) => (n, pa),
        (Some(n), None) => {
            let pa = path_from_name(&n);
            (n, pa)
        }
        (None, Some(pa)) => (pa.clone(), pa),
        (None, None) => {
            return Err(ApiError::param(
                "name, path are missing, at least one parameter must be provided",
            ));
        }
    };
    if !valid_path(&path) {
        return Err(ApiError::validation(
            "path",
            "can contain only letters, digits, '_', '-' and '.'. Cannot start with '-', end in '.git' or end in '.atom'",
        ));
    }
    let vis = visibility(&p)?.unwrap_or_else(|| "private".into());
    let ns = target_namespace(&app, &auth, &p, "namespace_id", &vis).await?;
    let project = create_project(
        &app,
        &ns,
        &user,
        &name,
        &path,
        &p.str("description").unwrap_or_default(),
        &vis,
        p.text("default_branch").as_deref(),
    )
    .await?;
    apply_settings(&app, &project, &p, true).await?;
    if p.flag("initialize_with_readme")? {
        init_readme(&app, &project, &user).await?;
    }
    let project = crate::events::load_project(&app, project.id)
        .await?
        .ok_or_else(|| ApiError::internal("project vanished"))?;
    let ctx = perm::ctx_for(&app, &auth, project).await?;
    Ok(created(project_json(&app, &ctx).await?))
}

/// Where a new project goes (`key`: `namespace_id`, an id or a full path; default the caller's
/// personal namespace). Another user's namespace needs an admin; a group needs Maintainer there.
/// The project may not be more visible than its group.
pub async fn target_namespace(
    app: &App,
    auth: &Auth,
    p: &Params,
    key: &str,
    visibility: &str,
) -> ApiResult<Namespace> {
    let user = auth.user()?;
    let ns = match p.text(key).or_else(|| p.text("namespace_path")) {
        Some(k) => perm::find_namespace(app, &k)
            .await?
            .ok_or_else(|| ApiError::not_found("Namespace"))?,
        None => perm::user_namespace(app, user.id).await?,
    };
    if ns.is_group() {
        let ctx = perm::group_ctx_for(app, auth, ns.clone())
            .await
            .map_err(|_| ApiError::not_found("Namespace"))?;
        ctx.require(MAINTAINER)?;
        check_group_visibility(&ns, visibility)?;
    } else if ns.user_id != Some(user.id) {
        auth.admin()?;
    }
    Ok(ns)
}

/// A project is never more visible than its group.
fn check_group_visibility(ns: &Namespace, visibility: &str) -> ApiResult<()> {
    if ns.is_group() && visibility_rank(visibility) > visibility_rank(&ns.visibility) {
        return Err(ApiError::validation(
            "visibility_level",
            format!("{visibility} is not allowed in a {} group", ns.visibility),
        ));
    }
    Ok(())
}

/// A project and a subgroup of the same group can't share a path.
async fn check_subgroup_path(app: &App, namespace_id: i64, path: &str) -> ApiResult<()> {
    let clash: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM namespaces WHERE parent_id = ? AND path = ? COLLATE NOCASE",
    )
    .bind(namespace_id)
    .bind(path)
    .fetch_optional(&app.db)
    .await?;
    if clash.is_some() {
        return Err(ApiError::validation("path", "has already been taken"));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn create_project(
    app: &App,
    ns: &Namespace,
    creator: &User,
    name: &str,
    path: &str,
    description: &str,
    visibility: &str,
    default_branch: Option<&str>,
) -> ApiResult<Project> {
    let now = db::now();
    let branch = default_branch.unwrap_or("main");
    if !crate::api::repository::valid_ref_name(branch) {
        return Err(ApiError::validation("default_branch", "is invalid"));
    }
    if !valid_path(path) {
        return Err(ApiError::validation("path", "is invalid"));
    }
    check_subgroup_path(app, ns.id, path).await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO projects (namespace_id, path, name, description, visibility, default_branch, created_by_id, created_at, updated_at, last_activity_at) \
         VALUES (?,?,?,?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(ns.id)
    .bind(path)
    .bind(name.chars().take(255).collect::<String>())
    .bind(description)
    .bind(visibility)
    .bind(branch)
    .bind(creator.id)
    .bind(&now)
    .bind(&now)
    .bind(&now)
    .fetch_one(&app.db)
    .await
    .map_err(|e| match ApiError::from(e) {
        e if e.status == axum::http::StatusCode::CONFLICT => ApiError::validation("path", "has already been taken"),
        e => e,
    })?;
    // Ids are never reused, but a database restored from a backup can be behind the files: `git init`
    // would hand out the repository it finds.
    if app.cfg.repo_path(id).exists() || app.cfg.wiki_path(id).exists() {
        sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(id)
            .execute(&app.db)
            .await?;
        tracing::error!(
            id,
            "a repository with this id is already in the data directory"
        );
        return Err(ApiError::conflict(
            "The project id is already in use on disk: try again",
        ));
    }
    // The default branch is born protected: push and merge for Maintainers, no force push.
    sqlx::query("INSERT INTO protected_branches (project_id, name, push_access_level, merge_access_level, allow_force_push) VALUES (?,?,40,40,0)")
        .bind(id)
        .bind(branch)
        .execute(&app.db)
        .await?;
    let dir = app.cfg.repo_path(id);
    if let Err(e) = cmd::init_bare(app, &dir, branch).await {
        sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(id)
            .execute(&app.db)
            .await?;
        return Err(e);
    }
    crate::events::load_project(app, id)
        .await?
        .ok_or_else(|| ApiError::internal("project vanished"))
}

/// First commit with a README on the default branch.
pub async fn init_readme(app: &App, p: &Project, user: &User) -> ApiResult<()> {
    let dir = app.cfg.repo_path(p.id);
    let branch = p.default_branch.clone().unwrap_or_else(|| "main".into());
    let mut text = format!("# {}\n", p.name);
    if !p.description.is_empty() {
        text.push_str(&format!("\n{}\n", p.description));
    }
    let blob = cmd::run_ok(
        app,
        &dir,
        &["hash-object", "-w", "--stdin"],
        Some(text.as_bytes()),
        &[],
    )
    .await?
    .text();
    let tree = cmd::run_ok(
        app,
        &dir,
        &["mktree"],
        Some(format!("100644 blob {blob}\tREADME.md\n").as_bytes()),
        &[],
    )
    .await?
    .text();
    let env = cmd::identity_env(&user.name, &cmd::user_email(app, user).await);
    let commit = cmd::run_ok(
        app,
        &dir,
        &["commit-tree", &tree, "-m", "Initial commit"],
        None,
        &env,
    )
    .await?
    .text();
    let refname = format!("refs/heads/{branch}");
    if !cmd::update_ref(app, &dir, &refname, &commit, Some(cmd::ZERO_SHA)).await? {
        return Err(ApiError::internal("could not create the initial commit"));
    }
    crate::events::on_push(
        app,
        p.id,
        Some(user.id),
        vec![crate::git::hooks::RefUpdate {
            old: cmd::ZERO_SHA.into(),
            new: commit,
            refname,
            force: false,
        }],
    )
    .await
}

/// Settings shared by create and update.
async fn apply_settings(app: &App, p: &Project, params: &Params, creating: bool) -> ApiResult<()> {
    let mut sets: Vec<(&str, Value)> = vec![];
    if let Some(m) = params.str("merge_method") {
        match m.as_str() {
            "merge" | "ff" | "rebase_merge" => sets.push(("merge_method", json!(m))),
            _ => return Err(ApiError::param("merge_method does not have a valid value")),
        }
    }
    if let Some(s) = params.str("squash_option") {
        if !matches!(
            s.as_str(),
            "never" | "always" | "default_on" | "default_off"
        ) {
            return Err(ApiError::param("squash_option does not have a valid value"));
        }
        sets.push(("squash_option", json!(s)));
    }
    for k in [
        "only_allow_merge_if_pipeline_succeeds",
        "only_allow_merge_if_all_discussions_are_resolved",
        "remove_source_branch_after_merge",
        "merge_requests_author_approval",
        "reset_approvals_on_push",
        "lfs_enabled",
        "shared_runners_enabled",
    ] {
        if let Some(b) = params.bool(k)? {
            sets.push((k, json!(b)));
        }
    }
    if let Some(n) = params.i64("approvals_before_merge")? {
        if n < 0 {
            return Err(ApiError::param("approvals_before_merge is invalid"));
        }
        sets.push(("approvals_before_merge", json!(n)));
        super::approvals::sync_any_approver(app, p.id, n).await?;
    }
    if let Some(c) = params.str("ci_config_path") {
        let c = if c.trim().is_empty() {
            ".gitlab-ci.yml".to_string()
        } else {
            c.trim().to_string()
        };
        if c.contains('@') || c.contains("..") || c.starts_with('/') {
            return Err(ApiError::bad_request(
                "ci_config_path must be a file path inside the repository",
            ));
        }
        sets.push(("ci_config_path", json!(c)));
    }
    if let Some(d) = params.str("description").filter(|_| !creating) {
        sets.push(("description", json!(d)));
    }
    // Explicitly reject features gitrs does not have rather than silently ignoring them.
    if params.bool("service_desk_enabled")? == Some(true) {
        return Err(ApiError::bad_request(
            "service_desk_enabled is not supported by gitrs",
        ));
    }
    if params.has("import_url") || params.has("mirror") {
        return Err(ApiError::bad_request(
            "import and mirroring are not supported by gitrs",
        ));
    }
    if sets.is_empty() {
        return Ok(());
    }
    let cols = sets
        .iter()
        .map(|(k, _)| format!("{k} = ?"))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!("UPDATE projects SET {cols}, updated_at = ? WHERE id = ?");
    let mut q = sqlx::query(sqlx::AssertSqlSafe(&*sql));
    for (_, v) in &sets {
        q = match v {
            Value::Bool(b) => q.bind(*b),
            Value::Number(n) => q.bind(n.as_i64()),
            Value::String(s) => q.bind(s.clone()),
            _ => q.bind(None::<String>),
        };
    }
    q.bind(db::now()).bind(p.id).execute(&app.db).await?;
    Ok(())
}

async fn update(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let pr = &ctx.project;
    let name = p.text("name");
    let path = p.text("path");
    let vis = visibility(&p)?;
    let renaming = name.as_ref().is_some_and(|n| *n != pr.name)
        || path.as_ref().is_some_and(|x| *x != pr.path);
    if renaming || vis.as_ref().is_some_and(|v| *v != pr.visibility) {
        ctx.require(OWNER)?;
    }
    if let Some(pa) = &path
        && !valid_path(pa)
    {
        return Err(ApiError::validation("path", "is invalid"));
    }
    if let Some(v) = vis.as_ref().filter(|v| **v != pr.visibility) {
        let ns = perm::find_namespace(&app, &pr.namespace_id.to_string())
            .await?
            .ok_or_else(|| ApiError::not_found("Namespace"))?;
        check_group_visibility(&ns, v)?;
        if let Some(f) = pr.forked_from_id
            && let Some(origin) = crate::events::load_project(&app, f).await?
            && visibility_rank(v)
                > visibility_rank(&origin.visibility).max(visibility_rank(&pr.visibility))
        {
            return Err(ApiError::validation(
                "visibility_level",
                "can not be more permissive than the source project",
            ));
        }
    }
    if let Some(pa) = path.as_ref().filter(|x| **x != pr.path) {
        check_subgroup_path(&app, pr.namespace_id, pa).await?;
        if !pa.eq_ignore_ascii_case(&pr.path)
            && super::groups::has_images(&app, Some(pr.id), "").await?
        {
            return Err(ApiError::bad_request(
                "The project has container images: delete them before changing its path",
            ));
        }
    }
    if let Some(b) = p.text("default_branch")
        && Some(&b) != pr.default_branch.as_ref()
    {
        let dir = app.cfg.repo_path(pr.id);
        let bb = b.clone();
        let exists = app
            .repos
            .with(dir.clone(), move |r| {
                Ok(crate::git::repo::resolve_commit(r, &format!("refs/heads/{bb}")).is_some())
            })
            .await?;
        if !exists {
            return Err(ApiError::validation("default_branch", "does not exist"));
        }
        cmd::run_ok(
            &app,
            &dir,
            &["symbolic-ref", "HEAD", &format!("refs/heads/{b}")],
            None,
            &[],
        )
        .await?;
        sqlx::query("UPDATE projects SET default_branch = ? WHERE id = ?")
            .bind(&b)
            .bind(pr.id)
            .execute(&app.db)
            .await?;
    }
    sqlx::query(
        "UPDATE projects SET name = ?, path = ?, visibility = ?, description = ?, updated_at = ? WHERE id = ?",
    )
    .bind(name.unwrap_or(pr.name.clone()))
    .bind(path.unwrap_or(pr.path.clone()))
    .bind(vis.unwrap_or(pr.visibility.clone()))
    .bind(p.str("description").unwrap_or(pr.description.clone()))
    .bind(db::now())
    .bind(pr.id)
    .execute(&app.db)
    .await
    .map_err(|e| match ApiError::from(e) {
        e if e.status == axum::http::StatusCode::CONFLICT => {
            ApiError::validation("path", "has already been taken")
        }
        e => e,
    })?;
    apply_settings(&app, pr, &p, false).await?;
    super::prune_todos(&app, pr.id).await?;
    let ctx = perm::project_ctx(&app, &auth, &pr.id.to_string()).await?;
    Ok(Json(project_json(&app, &ctx).await?))
}

async fn remove(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(OWNER)?;
    sqlx::query("DELETE FROM projects WHERE id = ?")
        .bind(ctx.id())
        .execute(&app.db)
        .await?;
    crate::queue::enqueue(&app, "delete_project", json!({"project_id": ctx.id()}), 0).await?;
    Ok(axum::response::IntoResponse::into_response((
        axum::http::StatusCode::ACCEPTED,
        Json(json!({"message": "202 Accepted"})),
    )))
}

/// Removes everything a deleted project left on disk (rows are already gone).
pub async fn purge(app: &App, project_id: i64) -> ApiResult<()> {
    app.repos.forget(&app.cfg.repo_path(project_id));
    for dir in [
        app.cfg.repo_path(project_id),
        app.cfg.wiki_path(project_id),
        app.cfg
            .data_dir
            .join("artifacts")
            .join(project_id.to_string()),
        app.cfg
            .data_dir
            .join("job-logs")
            .join(project_id.to_string()),
        app.cfg
            .data_dir
            .join("uploads")
            .join(project_id.to_string()),
        app.cfg
            .data_dir
            .join("packages")
            .join(project_id.to_string()),
    ] {
        if dir.exists() {
            tokio::fs::remove_dir_all(&dir).await?;
        }
    }
    // LFS objects no other project references go with it (E4.4).
    crate::git::lfs::collect_garbage(app).await
}

pub fn upload_dir(app: &App, project_id: i64, secret: &str) -> std::path::PathBuf {
    app.cfg
        .data_dir
        .join("uploads")
        .join(project_id.to_string())
        .join(secret)
}

pub fn safe_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let s: String = base
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim_start_matches('.').to_string();
    if s.is_empty() {
        "file".into()
    } else {
        s.chars().take(200).collect()
    }
}

async fn upload(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    mut mp: Multipart,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_participate()?;
    let user = ctx.user()?.clone();
    let secret = hex::encode(crate::crypto::random_bytes::<16>());
    let dir = upload_dir(&app, ctx.id(), &secret);
    let mut saved = None;
    while let Some(mut field) = mp
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?
    {
        if field.name() != Some("file") {
            continue;
        }
        let filename = safe_filename(field.file_name().unwrap_or("file"));
        tokio::fs::create_dir_all(&dir).await?;
        let path = dir.join(&filename);
        let mut f = tokio::fs::File::create(&path).await?;
        let mut size: u64 = 0;
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|e| ApiError::bad_request(e.to_string()))?
        {
            size += chunk.len() as u64;
            if size > app.cfg.max_upload_size {
                drop(f);
                let _ = tokio::fs::remove_dir_all(&dir).await;
                crate::params::drain_field(
                    field,
                    crate::params::drain_cap(app.cfg.max_upload_size),
                )
                .await;
                return Err(ApiError::too_large("File is too big"));
            }
            tokio::io::AsyncWriteExt::write_all(&mut f, &chunk).await?;
        }
        tokio::io::AsyncWriteExt::flush(&mut f).await?;
        saved = Some((filename, size));
        break;
    }
    let (filename, size) = saved.ok_or_else(|| ApiError::param("file is missing"))?;
    let upload_id: i64 = sqlx::query_scalar(
        "INSERT INTO uploads (project_id, secret, filename, size, created_by, created_at) VALUES (?,?,?,?,?,?) RETURNING id",
    )
    .bind(ctx.id())
    .bind(&secret)
    .bind(&filename)
    .bind(size as i64)
    .bind(user.id)
    .bind(db::now())
    .fetch_one(&app.db)
    .await?;
    let url = format!("/uploads/{secret}/{filename}");
    let alt = filename
        .rsplit_once('.')
        .map(|(a, _)| a.to_string())
        .unwrap_or(filename.clone());
    let is_image = mime_guess::from_path(&filename)
        .first()
        .is_some_and(|m| m.type_() == "image");
    let markdown = if is_image {
        format!("![{alt}]({url})")
    } else {
        format!("[{filename}]({url})")
    };
    Ok(created(json!({
        "id": upload_id, "alt": alt, "url": url,
        "full_path": format!("/-/project/{}/uploads/{secret}/{filename}", ctx.id()), "markdown": markdown,
    })))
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

/// Direct members (and the owner of a personal project); with `inherited`, also the members of
/// the groups above, each with their highest role (`members/all`).
async fn member_rows(app: &App, p: &Project, inherited: bool) -> ApiResult<Vec<MemberRow>> {
    let mut rows: Vec<MemberRow> = sqlx::query_as(
        "SELECT user_id, access_level, expires_at, created_by_id, created_at FROM project_members WHERE project_id = ? ORDER BY user_id",
    )
    .bind(p.id)
    .fetch_all(&app.db)
    .await?;
    let groups = p.group_ids();
    if inherited && !groups.is_empty() {
        let ids = groups
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let from_groups: Vec<MemberRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT user_id, MAX(access_level) AS access_level, MAX(expires_at) AS expires_at, NULL AS created_by_id, MIN(created_at) AS created_at \
             FROM group_members WHERE namespace_id IN ({ids}) AND (expires_at IS NULL OR expires_at > date('now')) GROUP BY user_id"
        )))
        .fetch_all(&app.db)
        .await?;
        for g in from_groups {
            match rows.iter_mut().find(|r| r.user_id == g.user_id) {
                Some(r) => r.access_level = r.access_level.max(g.access_level),
                None => rows.push(g),
            }
        }
        rows.sort_by_key(|r| r.user_id);
    }
    if let Some(owner) = p.owner_id {
        rows.retain(|r| r.user_id != owner);
        rows.insert(
            0,
            MemberRow {
                user_id: owner,
                access_level: OWNER,
                expires_at: None,
                created_by_id: None,
                created_at: p.created_at.clone(),
            },
        );
    }
    Ok(rows)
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
    let o = v.as_object_mut().unwrap();
    o.insert("access_level".into(), json!(m.access_level));
    o.insert("created_at".into(), json!(m.created_at));
    o.insert(
        "created_by".into(),
        entities::user_opt(app, creator.as_ref()),
    );
    o.insert("expires_at".into(), json!(m.expires_at));
    o.insert("membership_state".into(), json!("active"));
    Ok(Some(v))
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

async fn list_members(
    app: &App,
    auth: &Auth,
    id: &str,
    p: &Params,
    inherited: bool,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(app, auth, id).await?;
    auth.user()?;
    let page = p.page()?;
    let mut rows = member_rows(app, &ctx.project, inherited).await?;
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
        if let Some(v) = member_json(app, m).await? {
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

async fn find_member(app: &App, ctx: &ProjectCtx, user_id: i64) -> ApiResult<MemberRow> {
    member_rows(app, &ctx.project, false)
        .await?
        .into_iter()
        .find(|m| m.user_id == user_id)
        .ok_or_else(|| ApiError::not_found("Member"))
}

async fn get_member(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, uid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    auth.user()?;
    let m = find_member(&app, &ctx, uid).await?;
    Ok(Json(
        member_json(&app, &m)
            .await?
            .ok_or_else(|| ApiError::not_found("Member"))?,
    ))
}

fn check_level(ctx: &ProjectCtx, level: i64) -> ApiResult<()> {
    if !valid_access_level(level) {
        return Err(ApiError::param("access_level does not have a valid value"));
    }
    if level == OWNER && !ctx.is_owner() {
        return Err(ApiError::forbidden());
    }
    Ok(())
}

/// The end date of a membership, stored as YYYY-MM-DD: the queries compare it as text.
pub fn member_expiry(p: &Params) -> ApiResult<Option<String>> {
    let Some(e) = p.text("expires_at") else {
        return Ok(None);
    };
    chrono::NaiveDate::parse_from_str(&e, "%Y-%m-%d")
        .ok()
        .or_else(|| db::parse_time(&e).map(|t| t.date_naive()))
        .map(|d| Some(d.to_string()))
        .ok_or_else(|| ApiError::param("expires_at is invalid"))
}

async fn add_member(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let level = p.req_i64("access_level")?;
    check_level(&ctx, level)?;
    let target = match (p.i64("user_id")?, p.text("username")) {
        (Some(uid), _) => crate::auth::user_by_id(&app, uid).await?,
        (None, Some(name)) => crate::auth::user_by_username(&app, &name).await?,
        _ => {
            return Err(ApiError::param(
                "user_id, username are missing, exactly one parameter must be provided",
            ));
        }
    }
    .filter(|u| u.state != "pending")
    .ok_or_else(|| ApiError::not_found("User"))?;
    if Some(target.id) == ctx.project.owner_id {
        return Err(ApiError::conflict("Member already exists"));
    }
    let res = sqlx::query("INSERT INTO project_members (project_id, user_id, access_level, expires_at, created_by_id, created_at) VALUES (?,?,?,?,?,?)")
        .bind(ctx.id())
        .bind(target.id)
        .bind(level)
        .bind(member_expiry(&p)?)
        .bind(auth.user_id())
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
    let m = find_member(&app, &ctx, target.id).await?;
    Ok(created(member_json(&app, &m).await?.unwrap_or(Value::Null)))
}

async fn update_member(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, uid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    if Some(uid) == ctx.project.owner_id {
        return Err(ApiError::forbidden_msg(
            "The namespace owner's access level cannot be changed",
        ));
    }
    let m = find_member(&app, &ctx, uid).await?;
    let level = p.req_i64("access_level")?;
    check_level(&ctx, level)?;
    if m.access_level == OWNER && !ctx.is_owner() {
        return Err(ApiError::forbidden());
    }
    sqlx::query("UPDATE project_members SET access_level = ?, expires_at = ? WHERE project_id = ? AND user_id = ?")
        .bind(level)
        .bind(if p.has("expires_at") { member_expiry(&p)? } else { m.expires_at.clone() })
        .bind(ctx.id())
        .bind(uid)
        .execute(&app.db)
        .await?;
    let m = find_member(&app, &ctx, uid).await?;
    Ok(Json(member_json(&app, &m).await?.unwrap_or(Value::Null)))
}

async fn remove_member(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, uid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let me = auth.user()?;
    if me.id != uid {
        ctx.require(MAINTAINER)?;
    }
    if Some(uid) == ctx.project.owner_id {
        return Err(ApiError::forbidden_msg(
            "The namespace owner cannot be removed",
        ));
    }
    let m = find_member(&app, &ctx, uid).await?;
    if m.access_level == OWNER && !ctx.is_owner() {
        return Err(ApiError::forbidden());
    }
    sqlx::query("DELETE FROM project_members WHERE project_id = ? AND user_id = ?")
        .bind(ctx.id())
        .bind(uid)
        .execute(&app.db)
        .await?;
    super::prune_todos(&app, ctx.id()).await?;
    Ok(no_content())
}

// ---- Protected branches ----

fn level_desc(l: i64) -> &'static str {
    match l {
        0 => "No one",
        30 => "Developers + Maintainers",
        40 => "Maintainers",
        _ => "Admins",
    }
}

fn protected_json(b: &crate::git::hooks::ProtectedBranch) -> Value {
    let access = |kind: i64, l: i64| {
        json!([{"id": b.id * 10 + kind, "access_level": l, "access_level_description": level_desc(l),
        "deploy_key_id": null, "user_id": null, "group_id": null}])
    };
    json!({
        "id": b.id, "name": b.name, "push_access_levels": access(1, b.push_access_level), "merge_access_levels": access(2, b.merge_access_level),
        "allow_force_push": b.allow_force_push, "unprotect_access_levels": [], "code_owner_approval_required": b.code_owner_approval_required, "inherited": false,
    })
}

async fn list_protected(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let page = p.page()?;
    let mut rows = crate::git::hooks::protected_branches(&app, ctx.id()).await?;
    if let Some(s) = p.text("search") {
        rows.retain(|r| r.name.contains(&s));
    }
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    let total = rows.len() as i64;
    let items = rows
        .iter()
        .skip(page.offset() as usize)
        .take(page.limit() as usize)
        .map(protected_json)
        .collect();
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

fn protect_level(p: &Params, k: &str) -> ApiResult<i64> {
    let l = p.i64(k)?.unwrap_or(MAINTAINER);
    if !matches!(l, 0 | 30 | 40 | 60) {
        return Err(ApiError::param(format!("{k} does not have a valid value")));
    }
    Ok(l)
}

async fn protect(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let name = p.req("name")?;
    for k in [
        "allowed_to_push",
        "allowed_to_merge",
        "allowed_to_unprotect",
    ] {
        if p.value(k).is_some_and(|v| v != &Value::Bool(false)) {
            return Err(ApiError::bad_request(format!(
                "{k} is not supported by gitrs"
            )));
        }
    }
    let res = sqlx::query("INSERT INTO protected_branches (project_id, name, push_access_level, merge_access_level, allow_force_push, code_owner_approval_required) VALUES (?,?,?,?,?,?)")
        .bind(ctx.id())
        .bind(&name)
        .bind(protect_level(&p, "push_access_level")?)
        .bind(protect_level(&p, "merge_access_level")?)
        .bind(p.flag("allow_force_push")?)
        .bind(p.flag("code_owner_approval_required")?)
        .execute(&app.db)
        .await;
    if let Err(e) = res {
        let e = ApiError::from(e);
        return Err(if e.status == axum::http::StatusCode::CONFLICT {
            ApiError::conflict("Protected branch 'name' has already been taken")
        } else {
            e
        });
    }
    let rows = crate::git::hooks::protected_branches(&app, ctx.id()).await?;
    let b = rows
        .iter()
        .find(|r| r.name == name)
        .ok_or_else(|| ApiError::internal("protected branch vanished"))?;
    Ok(created(protected_json(b)))
}

/// `PATCH P/protected_branches/:name`: `allow_force_push`, `code_owner_approval_required`.
async fn update_protected(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, name)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let rows = crate::git::hooks::protected_branches(&app, ctx.id()).await?;
    let b = rows
        .iter()
        .find(|r| r.name == name)
        .ok_or_else(|| ApiError::not_found("Protected Branch"))?;
    sqlx::query("UPDATE protected_branches SET allow_force_push = ?, code_owner_approval_required = ? WHERE id = ?")
        .bind(p.bool("allow_force_push")?.unwrap_or(b.allow_force_push))
        .bind(p.bool("code_owner_approval_required")?.unwrap_or(b.code_owner_approval_required))
        .bind(b.id)
        .execute(&app.db)
        .await?;
    let rows = crate::git::hooks::protected_branches(&app, ctx.id()).await?;
    let b = rows
        .iter()
        .find(|r| r.name == name)
        .ok_or_else(|| ApiError::internal("protected branch vanished"))?;
    Ok(Json(protected_json(b)))
}

async fn get_protected(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let rows = crate::git::hooks::protected_branches(&app, ctx.id()).await?;
    let b = rows
        .iter()
        .find(|r| r.name == name)
        .ok_or_else(|| ApiError::not_found("Protected Branch"))?;
    Ok(Json(protected_json(b)))
}

async fn unprotect(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, name)): Path<(String, String)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let res = sqlx::query("DELETE FROM protected_branches WHERE project_id = ? AND name = ?")
        .bind(ctx.id())
        .bind(&name)
        .execute(&app.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("Protected Branch"));
    }
    Ok(no_content())
}

// ---- CI/CD variables ----

#[derive(sqlx::FromRow)]
pub(super) struct VarRow {
    pub key: String,
    pub value_enc: Vec<u8>,
    pub variable_type: String,
    pub protected: bool,
    pub masked: bool,
    pub raw: bool,
    pub description: Option<String>,
}

pub(super) fn var_json(app: &App, v: &VarRow) -> Value {
    json!({
        "variable_type": v.variable_type, "key": v.key, "value": app.key.decrypt_str(&v.value_enc).unwrap_or_default(),
        "hidden": false, "protected": v.protected, "masked": v.masked, "raw": v.raw, "environment_scope": "*",
        "description": v.description,
    })
}

async fn load_var(app: &App, project_id: i64, key: &str) -> ApiResult<VarRow> {
    sqlx::query_as("SELECT key, value_enc, variable_type, protected, masked, raw, description FROM ci_variables WHERE project_id = ? AND key = ?")
        .bind(project_id)
        .bind(key)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Variable"))
}

pub(super) fn check_scope(p: &Params) -> ApiResult<()> {
    match p.str("environment_scope").as_deref() {
        None | Some("*") => {}
        Some(_) => {
            return Err(ApiError::bad_request(
                "environment_scope is not supported by gitrs (only *)",
            ));
        }
    }
    if p.flag("masked_and_hidden")? {
        return Err(ApiError::bad_request(
            "masked_and_hidden is not supported by gitrs",
        ));
    }
    if p.has("filter") {
        return Err(ApiError::bad_request("filter is not supported by gitrs"));
    }
    Ok(())
}

pub(super) fn check_var(key: &str, value: &str, masked: bool, vtype: &str) -> ApiResult<()> {
    if key.is_empty()
        || key.len() > 255
        || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(ApiError::validation(
            "key",
            "can contain only letters, digits and '_'.",
        ));
    }
    if !matches!(vtype, "env_var" | "file") {
        return Err(ApiError::param("variable_type does not have a valid value"));
    }
    // GitLab's masking requirements: one line, at least 8 characters, no spaces.
    if masked && (value.len() < 8 || value.contains(['\n', '\r', ' '])) {
        return Err(ApiError::validation("value", "is invalid"));
    }
    Ok(())
}

async fn list_vars(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let page = p.page()?;
    let rows: Vec<VarRow> = sqlx::query_as(
        "SELECT key, value_enc, variable_type, protected, masked, raw, description FROM ci_variables WHERE project_id = ? ORDER BY key LIMIT ? OFFSET ?",
    )
    .bind(ctx.id())
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let (total,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM ci_variables WHERE project_id = ?")
        .bind(ctx.id())
        .fetch_one(&app.db)
        .await?;
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        rows.iter().map(|v| var_json(&app, v)).collect(),
        Some(total),
    ))
}

async fn create_var(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    check_scope(&p)?;
    let key = p.req("key")?;
    let value = p
        .str("value")
        .ok_or_else(|| ApiError::param("value is missing"))?;
    let masked = p.flag("masked")?;
    let vtype = p.str("variable_type").unwrap_or_else(|| "env_var".into());
    check_var(&key, &value, masked, &vtype)?;
    let res = sqlx::query(
        "INSERT INTO ci_variables (project_id, key, value_enc, variable_type, protected, masked, raw, description) VALUES (?,?,?,?,?,?,?,?)",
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
    Ok(created(var_json(
        &app,
        &load_var(&app, ctx.id(), &key).await?,
    )))
}

async fn get_var(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    Ok(Json(var_json(&app, &load_var(&app, ctx.id(), &key).await?)))
}

async fn update_var(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, key)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    check_scope(&p)?;
    let cur = load_var(&app, ctx.id(), &key).await?;
    let value = p
        .str("value")
        .unwrap_or_else(|| app.key.decrypt_str(&cur.value_enc).unwrap_or_default());
    let masked = p.bool("masked")?.unwrap_or(cur.masked);
    let vtype = p.str("variable_type").unwrap_or(cur.variable_type.clone());
    check_var(&key, &value, masked, &vtype)?;
    sqlx::query("UPDATE ci_variables SET value_enc = ?, variable_type = ?, protected = ?, masked = ?, raw = ?, description = ? WHERE project_id = ? AND key = ?")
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
    Ok(Json(var_json(&app, &load_var(&app, ctx.id(), &key).await?)))
}

async fn delete_var(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    load_var(&app, ctx.id(), &key).await?;
    sqlx::query("DELETE FROM ci_variables WHERE project_id = ? AND key = ?")
        .bind(ctx.id())
        .bind(&key)
        .execute(&app.db)
        .await?;
    Ok(no_content())
}

// ---- Webhooks ----

#[derive(sqlx::FromRow)]
pub struct HookRow {
    pub id: i64,
    pub project_id: i64,
    pub url: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub token_enc: Option<Vec<u8>>,
    pub push_events: bool,
    pub push_events_branch_filter: Option<String>,
    pub tag_push_events: bool,
    pub issues_events: bool,
    pub merge_requests_events: bool,
    pub note_events: bool,
    pub pipeline_events: bool,
    pub job_events: bool,
    pub releases_events: bool,
    pub deployment_events: bool,
    pub wiki_page_events: bool,
    pub enable_ssl_verification: bool,
    pub created_at: String,
}

const HOOK_EVENTS: &[&str] = &[
    "push_events",
    "tag_push_events",
    "issues_events",
    "merge_requests_events",
    "note_events",
    "pipeline_events",
    "job_events",
    "releases_events",
    "deployment_events",
    "wiki_page_events",
];

const UNSUPPORTED_HOOK_EVENTS: &[&str] = &[
    "confidential_issues_events",
    "confidential_note_events",
    "feature_flag_events",
    "repository_update_events",
    "milestone_events",
    "emoji_events",
    "resource_access_token_events",
    "resource_deploy_token_events",
    "vulnerability_events",
    "member_events",
];

fn hook_json(h: &HookRow) -> Value {
    let v = json!({
        "id": h.id, "url": h.url, "name": h.name, "description": h.description, "created_at": h.created_at,
        "push_events": h.push_events, "tag_push_events": h.tag_push_events, "merge_requests_events": h.merge_requests_events,
        "repository_update_events": false, "enable_ssl_verification": h.enable_ssl_verification, "alert_status": "executable",
        "disabled_until": null, "url_variables": [], "push_events_branch_filter": h.push_events_branch_filter,
        "branch_filter_strategy": "wildcard", "custom_webhook_template": null, "custom_headers": [],
        "token_present": h.token_enc.is_some(), "signing_token_present": false, "project_id": h.project_id,
        "issues_events": h.issues_events, "confidential_issues_events": false, "note_events": h.note_events,
        "confidential_note_events": false, "pipeline_events": h.pipeline_events, "wiki_page_events": h.wiki_page_events,
        "deployment_events": h.deployment_events, "feature_flag_events": false, "job_events": h.job_events, "releases_events": h.releases_events,
        "milestone_events": false, "emoji_events": false, "resource_access_token_events": false,
        "resource_deploy_token_events": false, "vulnerability_events": false,
    });
    v
}

pub async fn load_hook(app: &App, project_id: i64, hook_id: i64) -> ApiResult<HookRow> {
    sqlx::query_as("SELECT * FROM webhooks WHERE id = ? AND project_id = ?")
        .bind(hook_id)
        .bind(project_id)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Hook"))
}

async fn list_hooks(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let page = p.page()?;
    let rows: Vec<HookRow> =
        sqlx::query_as("SELECT * FROM webhooks WHERE project_id = ? ORDER BY id LIMIT ? OFFSET ?")
            .bind(ctx.id())
            .bind(page.limit())
            .bind(page.offset())
            .fetch_all(&app.db)
            .await?;
    let (total,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM webhooks WHERE project_id = ?")
        .bind(ctx.id())
        .fetch_one(&app.db)
        .await?;
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        rows.iter().map(hook_json).collect(),
        Some(total),
    ))
}

fn check_hook_params(p: &Params) -> ApiResult<()> {
    for k in UNSUPPORTED_HOOK_EVENTS {
        if p.bool(k)? == Some(true) {
            return Err(ApiError::bad_request(format!(
                "{k} are not supported by gitrs"
            )));
        }
    }
    for k in [
        "custom_headers",
        "url_variables",
        "custom_webhook_template",
        "signing_token",
    ] {
        if p.value(k)
            .is_some_and(|v| v.as_array().is_none_or(|a| !a.is_empty()) && v != &json!(""))
        {
            return Err(ApiError::bad_request(format!(
                "{k} is not supported by gitrs"
            )));
        }
    }
    if p.str("branch_filter_strategy")
        .is_some_and(|s| s != "wildcard" && s != "all_branches")
    {
        return Err(ApiError::bad_request(
            "only the wildcard branch filter strategy is supported",
        ));
    }
    Ok(())
}

fn valid_hook_url(u: &str) -> ApiResult<()> {
    match url::Url::parse(u) {
        Ok(x) if matches!(x.scheme(), "http" | "https") && x.host_str().is_some() => Ok(()),
        _ => Err(ApiError::validation(
            "url",
            "is blocked: Only allowed schemes are http, https",
        )),
    }
}

async fn create_hook(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    check_hook_params(&p)?;
    let url = p.req("url")?;
    valid_hook_url(&url)?;
    let mut flags = vec![];
    for k in HOOK_EVENTS {
        flags.push(p.bool(k)?.unwrap_or(*k == "push_events"));
    }
    let hid: i64 = sqlx::query_scalar(
        "INSERT INTO webhooks (project_id, url, name, description, token_enc, push_events, push_events_branch_filter, tag_push_events, issues_events, \
         merge_requests_events, note_events, pipeline_events, job_events, releases_events, deployment_events, wiki_page_events, enable_ssl_verification, created_at) \
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(ctx.id())
    .bind(&url)
    .bind(p.str("name"))
    .bind(p.str("description"))
    .bind(p.text("token").map(|t| app.key.encrypt_str(&t)))
    .bind(flags[0])
    .bind(p.text("push_events_branch_filter"))
    .bind(flags[1])
    .bind(flags[2])
    .bind(flags[3])
    .bind(flags[4])
    .bind(flags[5])
    .bind(flags[6])
    .bind(flags[7])
    .bind(flags[8])
    .bind(flags[9])
    .bind(p.bool("enable_ssl_verification")?.unwrap_or(true))
    .bind(db::now())
    .fetch_one(&app.db)
    .await?;
    Ok(created(hook_json(&load_hook(&app, ctx.id(), hid).await?)))
}

async fn get_hook(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, hid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    Ok(Json(hook_json(&load_hook(&app, ctx.id(), hid).await?)))
}

async fn update_hook(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, hid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    check_hook_params(&p)?;
    let h = load_hook(&app, ctx.id(), hid).await?;
    let url = p.text("url").unwrap_or(h.url.clone());
    valid_hook_url(&url)?;
    let cur = [
        h.push_events,
        h.tag_push_events,
        h.issues_events,
        h.merge_requests_events,
        h.note_events,
        h.pipeline_events,
        h.job_events,
        h.releases_events,
        h.deployment_events,
        h.wiki_page_events,
    ];
    let mut flags = vec![];
    for (i, k) in HOOK_EVENTS.iter().enumerate() {
        flags.push(p.bool(k)?.unwrap_or(cur[i]));
    }
    // The secret belongs to the receiver it was set for: a new URL needs it given again.
    let token = if p.has("token") {
        p.text("token").map(|t| app.key.encrypt_str(&t))
    } else if url == h.url {
        h.token_enc.clone()
    } else {
        None
    };
    sqlx::query(
        "UPDATE webhooks SET url = ?, name = ?, description = ?, token_enc = ?, push_events = ?, push_events_branch_filter = ?, tag_push_events = ?, \
         issues_events = ?, merge_requests_events = ?, note_events = ?, pipeline_events = ?, job_events = ?, releases_events = ?, deployment_events = ?, wiki_page_events = ?, enable_ssl_verification = ? WHERE id = ?",
    )
    .bind(&url)
    .bind(if p.has("name") { p.str("name") } else { h.name.clone() })
    .bind(if p.has("description") { p.str("description") } else { h.description.clone() })
    .bind(token)
    .bind(flags[0])
    .bind(if p.has("push_events_branch_filter") { p.text("push_events_branch_filter") } else { h.push_events_branch_filter.clone() })
    .bind(flags[1])
    .bind(flags[2])
    .bind(flags[3])
    .bind(flags[4])
    .bind(flags[5])
    .bind(flags[6])
    .bind(flags[7])
    .bind(flags[8])
    .bind(flags[9])
    .bind(p.bool("enable_ssl_verification")?.unwrap_or(h.enable_ssl_verification))
    .bind(hid)
    .execute(&app.db)
    .await?;
    Ok(Json(hook_json(&load_hook(&app, ctx.id(), hid).await?)))
}

async fn delete_hook(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, hid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    load_hook(&app, ctx.id(), hid).await?;
    sqlx::query("DELETE FROM webhooks WHERE id = ?")
        .bind(hid)
        .execute(&app.db)
        .await?;
    Ok(no_content())
}
