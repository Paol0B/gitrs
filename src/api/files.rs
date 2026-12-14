//! Writing to repositories through the API: GitLab's `POST /repository/commits` (several file
//! actions in one commit) and the single-file `POST|PUT|DELETE /repository/files/:path`.
//! Commits are built with git plumbing on a temporary index; there is never a working tree.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use serde_json::{Value, json};

use super::repository::{commit_detail, last_commit_for, valid_ref_name};
use super::{created, no_content};
use crate::auth::Auth;
use crate::error::{ApiError, ApiResult};
use crate::events::Ci;
use crate::git::cmd::{self, ZERO_SHA};
use crate::git::hooks::RefUpdate;
use crate::git::repo;
use crate::models::DEVELOPER;
use crate::params::Params;
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Create,
    Update,
    Delete,
    Move,
    Chmod,
}

#[derive(Debug)]
struct Action {
    kind: Kind,
    path: String,
    previous_path: Option<String>,
    content: Option<Vec<u8>>,
    exec: Option<bool>,
    last_commit_id: Option<String>,
}

/// An index entry: (mode, blob id).
type Entries = BTreeMap<String, (String, String)>;

pub(super) async fn create_commit(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let branch = p.req("branch")?;
    let message = p.req("commit_message")?;
    let list = p
        .value("actions")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| ApiError::param("actions is missing"))?;
    let mut actions = Vec::with_capacity(list.len());
    for a in list {
        let a = Params::from_map(a.as_object().cloned().unwrap_or_default());
        let kind = match a.req("action")?.as_str() {
            "create" => Kind::Create,
            "update" => Kind::Update,
            "delete" => Kind::Delete,
            "move" => Kind::Move,
            "chmod" => Kind::Chmod,
            _ => {
                return Err(ApiError::validation(
                    "actions[action]",
                    "does not have a valid value",
                ));
            }
        };
        actions.push(action(kind, a.req("file_path")?, &a)?);
    }
    let sha = write(
        &app,
        &ctx,
        &auth,
        &branch,
        p.text("start_branch"),
        &message,
        author(&p)?,
        actions,
        Ci::Pusher,
    )
    .await?;
    Ok(created(commit_detail(&app, &ctx, sha).await?))
}

pub(super) async fn create_file(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, file_path)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    single(app, auth, id, file_path, p, Kind::Create).await
}

pub(super) async fn update_file(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, file_path)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    single(app, auth, id, file_path, p, Kind::Update).await
}

pub(super) async fn delete_file(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, file_path)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    single(app, auth, id, file_path, p, Kind::Delete).await
}

async fn single(
    app: AppState,
    auth: Auth,
    id: String,
    path: String,
    p: Params,
    kind: Kind,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let branch = p.req("branch")?;
    let message = p.req("commit_message")?;
    if kind != Kind::Delete && !p.has("content") {
        return Err(ApiError::param("content is missing"));
    }
    let act = action(kind, path.clone(), &p)?;
    write(
        &app,
        &ctx,
        &auth,
        &branch,
        p.text("start_branch"),
        &message,
        author(&p)?,
        vec![act],
        Ci::Pusher,
    )
    .await?;
    Ok(match kind {
        Kind::Delete => no_content(),
        Kind::Create => created(json!({"file_path": path, "branch": branch})),
        _ => (
            StatusCode::OK,
            Json(json!({"file_path": path, "branch": branch})),
        )
            .into_response(),
    })
}

fn action(kind: Kind, path: String, a: &Params) -> ApiResult<Action> {
    let content = match a.str("content") {
        None => None,
        Some(c) => Some(match a.str("encoding").as_deref() {
            None | Some("text") => c.into_bytes(),
            Some("base64") => base64::engine::general_purpose::STANDARD
                .decode(c.as_bytes())
                .map_err(|_| ApiError::bad_request("content is not valid base64"))?,
            Some(_) => {
                return Err(ApiError::validation(
                    "encoding",
                    "does not have a valid value",
                ));
            }
        }),
    };
    if matches!(kind, Kind::Create | Kind::Update) && content.is_none() {
        return Err(ApiError::param("content is missing"));
    }
    let previous_path = a.text("previous_path");
    if kind == Kind::Move && previous_path.is_none() {
        return Err(ApiError::param("previous_path is missing"));
    }
    let exec = a.bool("execute_filemode")?;
    if kind == Kind::Chmod && exec.is_none() {
        return Err(ApiError::param("execute_filemode is missing"));
    }
    for p in std::iter::once(&path).chain(previous_path.as_ref()) {
        if !valid_file_path(p) {
            return Err(ApiError::bad_request(format!("Invalid file path: {p}")));
        }
    }
    Ok(Action {
        kind,
        path,
        previous_path,
        content,
        exec,
        last_commit_id: a.text("last_commit_id"),
    })
}

/// Optional `author_name`/`author_email` (GitLab lets the API set the author; the committer is
/// always the authenticated user).
fn author(p: &Params) -> ApiResult<Option<(String, String)>> {
    match (p.text("author_name"), p.text("author_email")) {
        (None, None) => Ok(None),
        (Some(n), Some(e)) if n.len() <= 255 && e.len() <= 255 && e.contains('@') => {
            Ok(Some((n, e)))
        }
        _ => Err(ApiError::bad_request(
            "author_name and author_email must be given together and be valid",
        )),
    }
}

/// A repository-relative file path git would store: no absolute, empty, `.`/`..` or `.git` parts.
fn valid_file_path(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 4096
        && !p.chars().any(char::is_control)
        && p.split('/')
            .all(|c| !c.is_empty() && c != "." && c != ".." && !c.eq_ignore_ascii_case(".git"))
}

/// Applies `actions` on top of `branch` (or `start_branch`, or nothing in an empty repository),
/// commits as the user and moves the branch with a compare-and-swap. Returns the new commit.
#[allow(clippy::too_many_arguments)]
async fn write(
    app: &App,
    ctx: &ProjectCtx,
    auth: &Auth,
    branch: &str,
    start_branch: Option<String>,
    message: &str,
    author: Option<(String, String)>,
    actions: Vec<Action>,
    ci: Ci,
) -> ApiResult<gix::ObjectId> {
    ctx.require(DEVELOPER)?;
    let user = auth.user()?;
    if !valid_ref_name(branch) {
        return Err(ApiError::bad_request("Branch name is invalid"));
    }
    let rules = crate::git::hooks::protected_branches(app, ctx.id()).await?;
    if let Some(r) = crate::git::hooks::matching_rule(&rules, branch)
        && (r.push_access_level == 0 || ctx.access < r.push_access_level)
    {
        return Err(ApiError::forbidden_msg(
            "You are not allowed to push into this branch",
        ));
    }
    let dir = app.cfg.repo_path(ctx.id());
    let tip = |name: String| {
        app.repos.with(dir.clone(), move |r| {
            Ok(repo::resolve_commit(r, &format!("refs/heads/{name}")))
        })
    };
    let current = tip(branch.to_string()).await?;
    let parent = match (current, start_branch) {
        (Some(_), Some(s)) if s != branch => {
            return Err(refused(format!(
                "A branch called '{branch}' already exists. Switch to that branch in order to make changes"
            )));
        }
        (Some(t), _) => Some(t),
        (None, Some(s)) => Some(
            tip(s)
                .await?
                .ok_or_else(|| ApiError::not_found("Start branch"))?,
        ),
        (None, None) => {
            let any = cmd::run_ok(
                app,
                &dir,
                &["for-each-ref", "--count=1", "refs/heads"],
                None,
                &[],
            )
            .await?;
            if !any.text().is_empty() {
                return Err(ApiError::not_found("Branch"));
            }
            None
        }
    };

    let index =
        std::env::temp_dir().join(format!("gitrs-index-{}", crate::crypto::random_alnum(16)));
    let result = build(app, ctx.id(), &index, parent, &actions).await;
    let _ = std::fs::remove_file(&index);
    let tree = result?;

    let email = cmd::user_email(app, user).await;
    let (an, ae) = author.unwrap_or_else(|| (user.name.clone(), email.clone()));
    let env = [
        ("GIT_AUTHOR_NAME", an),
        ("GIT_AUTHOR_EMAIL", ae),
        ("GIT_COMMITTER_NAME", user.name.clone()),
        ("GIT_COMMITTER_EMAIL", email),
    ];
    let mut args = vec!["commit-tree".to_string(), tree];
    if let Some(p) = parent {
        args.extend(["-p".into(), p.to_string()]);
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = cmd::run_ok(app, &dir, &args, Some(message.as_bytes()), &env).await?;
    let new = out.text();
    let old = current.map_or(ZERO_SHA.to_string(), |c| c.to_string());
    let refname = format!("refs/heads/{branch}");
    if !cmd::update_ref(app, &dir, &refname, &new, Some(&old)).await? {
        return Err(ApiError::bad_request(format!(
            "The branch {branch} was changed by someone else while committing; try again"
        )));
    }
    crate::events::on_push_opts(
        app,
        ctx.id(),
        Some(user.id),
        vec![RefUpdate {
            old,
            new: new.clone(),
            refname,
            force: false,
        }],
        ci,
    )
    .await?;
    gix::ObjectId::from_hex(new.as_bytes()).map_err(|e| ApiError::internal(e.to_string()))
}

/// Commits new contents of existing files on `branch` as the caller, through the same checks as
/// the web editor (used to apply MR suggestions).
pub(super) async fn update_files(
    app: &App,
    ctx: &ProjectCtx,
    auth: &Auth,
    branch: &str,
    message: &str,
    files: Vec<(String, Vec<u8>)>,
    ci: Ci,
) -> ApiResult<gix::ObjectId> {
    let actions = files
        .into_iter()
        .map(|(path, content)| Action {
            kind: Kind::Update,
            path,
            previous_path: None,
            content: Some(content),
            exec: None,
            last_commit_id: None,
        })
        .collect();
    write(app, ctx, auth, branch, None, message, None, actions, ci).await
}

/// Builds the new tree in a temporary index and returns its id.
async fn build(
    app: &App,
    project_id: i64,
    index: &std::path::Path,
    parent: Option<gix::ObjectId>,
    actions: &[Action],
) -> ApiResult<String> {
    let dir = &app.cfg.repo_path(project_id);
    let env = [("GIT_INDEX_FILE", index.to_string_lossy().into_owned())];
    let parent_s = parent.map(|p| p.to_string());
    match &parent_s {
        Some(p) => cmd::run_ok(app, dir, &["read-tree", p], None, &env).await?,
        None => cmd::run_ok(app, dir, &["read-tree", "--empty"], None, &env).await?,
    };
    let listing = cmd::run_ok(app, dir, &["ls-files", "-s", "-z"], None, &env).await?;
    let mut files: Entries = BTreeMap::new();
    for rec in listing.stdout.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let rec = String::from_utf8_lossy(rec);
        if let Some((meta, path)) = rec.split_once('\t') {
            let mut m = meta.split(' ');
            if let (Some(mode), Some(sha)) = (m.next(), m.next()) {
                files.insert(path.to_string(), (mode.to_string(), sha.to_string()));
            }
        }
    }
    let before = files.clone();

    for a in actions {
        if let (Some(want), Some(p)) = (&a.last_commit_id, &parent)
            && matches!(
                a.kind,
                Kind::Update | Kind::Delete | Kind::Move | Kind::Chmod
            )
        {
            let src = a.previous_path.as_ref().unwrap_or(&a.path);
            if last_commit_for(app, project_id, *p, src).await?.as_deref() != Some(want.as_str()) {
                return Err(refused(
                    "You are attempting to update a file that has changed since you started editing it.",
                ));
            }
        }
        let blob = match &a.content {
            Some(c) => Some(
                cmd::run_ok(app, dir, &["hash-object", "-w", "--stdin"], Some(c), &[])
                    .await?
                    .text(),
            ),
            None => None,
        };
        let mode = |cur: Option<&str>| match (a.exec, cur) {
            (Some(true), _) => "100755".to_string(),
            (Some(false), _) => "100644".to_string(),
            (None, Some(m)) => m.to_string(),
            (None, None) => "100644".to_string(),
        };
        match a.kind {
            Kind::Create => {
                ensure_free(&files, &a.path)?;
                files.insert(a.path.clone(), (mode(None), blob.expect("content checked")));
            }
            Kind::Update => {
                let (m, _) = existing(&files, &a.path)?;
                files.insert(
                    a.path.clone(),
                    (mode(Some(&m)), blob.expect("content checked")),
                );
            }
            Kind::Delete => {
                existing(&files, &a.path)?;
                files.remove(&a.path);
            }
            Kind::Move => {
                let from = a.previous_path.as_ref().expect("checked");
                let (m, sha) = existing(&files, from)?;
                files.remove(from);
                ensure_free(&files, &a.path)?;
                files.insert(a.path.clone(), (mode(Some(&m)), blob.unwrap_or(sha)));
            }
            Kind::Chmod => {
                let (m, sha) = existing(&files, &a.path)?;
                files.insert(a.path.clone(), (mode(Some(&m)), sha));
            }
        }
    }
    if files == before {
        return Err(refused("No changes"));
    }

    // Rewrite the changed entries: mode 0 removes a path.
    let mut info = Vec::new();
    for (path, (mode, sha)) in &before {
        if !files.contains_key(path) {
            info.extend_from_slice(format!("0 {ZERO_SHA}\t{path}\0").as_bytes());
        } else if files.get(path) != Some(&(mode.clone(), sha.clone())) {
            let (m, s) = &files[path];
            info.extend_from_slice(format!("{m} {s}\t{path}\0").as_bytes());
        }
    }
    for (path, (m, s)) in &files {
        if !before.contains_key(path) {
            info.extend_from_slice(format!("{m} {s}\t{path}\0").as_bytes());
        }
    }
    cmd::run_ok(
        app,
        dir,
        &["update-index", "-z", "--index-info"],
        Some(&info),
        &env,
    )
    .await?;
    Ok(cmd::run_ok(app, dir, &["write-tree"], None, &env)
        .await?
        .text())
}

/// A 400 with GitLab's plain message (its `render_api_error!`, no "400 Bad request" prefix).
fn refused(msg: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, msg.into())
}

/// A regular file or symlink at `path` (submodules cannot be edited here).
fn existing(files: &Entries, path: &str) -> ApiResult<(String, String)> {
    match files.get(path) {
        Some((m, _)) if m == "160000" => Err(refused(format!("{path} is a submodule"))),
        Some(e) => Ok(e.clone()),
        None => Err(refused("A file with this name doesn't exist")),
    }
}

/// Neither `path` itself, a directory at `path`, nor a file at one of its parent directories.
fn ensure_free(files: &Entries, path: &str) -> ApiResult<()> {
    let dir = format!("{path}/");
    let under_dir = files
        .range(dir.clone()..)
        .next()
        .is_some_and(|(k, _)| k.starts_with(&dir));
    if files.contains_key(path) || under_dir {
        return Err(refused("A file with this name already exists"));
    }
    let mut prefix = String::new();
    for part in path
        .split('/')
        .collect::<Vec<_>>()
        .split_last()
        .map_or(&[][..], |(_, d)| d)
    {
        prefix.push_str(part);
        if files.contains_key(&prefix) {
            return Err(refused(format!("A file named {prefix} already exists")));
        }
        prefix.push('/');
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_conflicts() {
        assert!(valid_file_path("src/main.rs"));
        assert!(!valid_file_path("/etc/passwd"));
        assert!(!valid_file_path("a/../b"));
        assert!(!valid_file_path(".git/config"));
        assert!(!valid_file_path("sub/.GIT/x"));
        assert!(!valid_file_path("a//b"));
        assert!(!valid_file_path("a/"));
        let mut f = Entries::new();
        f.insert("a/b.txt".into(), ("100644".into(), "x".into()));
        f.insert("c".into(), ("100644".into(), "y".into()));
        assert!(ensure_free(&f, "a/b.txt").is_err());
        assert!(ensure_free(&f, "a").is_err());
        assert!(ensure_free(&f, "c/d").is_err());
        assert!(ensure_free(&f, "a/c.txt").is_ok());
        assert!(ensure_free(&f, "ab").is_ok());
    }
}
