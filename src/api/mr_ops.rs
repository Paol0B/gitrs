//! Server-side history operations without a working copy (SPEC-EVOLUTIVA E3.3): cherry-pick,
//! revert and MR rebase with `git merge-tree --write-tree --merge-base` + `commit-tree`, and MR
//! conflict resolution on the tree with markers that `merge-tree` writes, recomposed in a
//! temporary index (`GIT_INDEX_FILE`).

use std::path::Path as FsPath;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::mrs::{MrRow, load};
use super::repository::{commit_detail, commit_info, oid, resolve};
use crate::auth::Auth;
use crate::error::{ApiError, ApiResult};
use crate::git::cmd;
use crate::git::hooks::RefUpdate;
use crate::git::repo;
use crate::models::{DEVELOPER, User};
use crate::params::Params;
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

/// Conflict resolution in the UI: at most this many files, each at most this big.
const MAX_CONFLICT_FILES: usize = 20;
const MAX_CONFLICT_SIZE: usize = 200 * 1024;

pub fn router() -> Router<AppState> {
    let c = "/api/v4/projects/{id}/repository/commits/{sha}";
    let m = "/-/projects/{id}/merge_requests/{iid}";
    Router::new()
        .route(&format!("{c}/cherry_pick"), post(cherry_pick))
        .route(&format!("{c}/revert"), post(revert))
        .route(
            "/api/v4/projects/{id}/merge_requests/{iid}/rebase",
            put(rebase),
        )
        .route(&format!("{m}/conflicts"), get(conflicts))
        .route(&format!("{m}/conflicts/resolve"), post(resolve_conflicts))
}

pub struct MergeTree {
    pub tree: String,
    pub clean: bool,
    /// (mode, blob, stage, path) of conflicted entries.
    pub entries: Vec<(String, String, u8, String)>,
    pub messages: String,
}

/// `git merge-tree --write-tree [--merge-base=<base>] <ours> <theirs>`.
pub async fn merge_tree(
    app: &App,
    dir: &FsPath,
    base: Option<&str>,
    ours: &str,
    theirs: &str,
) -> ApiResult<MergeTree> {
    let mb = base.map(|b| format!("--merge-base={b}"));
    let mut args = vec!["merge-tree", "--write-tree"];
    if let Some(b) = &mb {
        args.push(b);
    }
    args.extend([ours, theirs]);
    let out = cmd::run(app, dir, &args, None, &[]).await?;
    if out.status > 1 {
        return Err(ApiError::internal(format!(
            "git merge-tree failed: {}",
            out.stderr.trim()
        )));
    }
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let (head, messages) = text.split_once("\n\n").unwrap_or((&text, ""));
    let mut lines = head.lines();
    let tree = lines.next().unwrap_or_default().trim().to_string();
    let entries = lines
        .filter_map(|l| {
            let (meta, path) = l.split_once('\t')?;
            let mut it = meta.split_whitespace();
            Some((
                it.next()?.to_string(),
                it.next()?.to_string(),
                it.next()?.parse().ok()?,
                path.to_string(),
            ))
        })
        .collect();
    Ok(MergeTree {
        tree,
        clean: out.status == 0,
        entries,
        messages: messages.to_string(),
    })
}

/// May the caller push to `branch` (Developer, and the protected-branch push level)?
pub async fn can_push(app: &App, ctx: &ProjectCtx, branch: &str) -> ApiResult<bool> {
    if ctx.access < DEVELOPER {
        return Ok(false);
    }
    let rules = crate::git::hooks::protected_branches(app, ctx.id()).await?;
    Ok(match crate::git::hooks::matching_rule(&rules, branch) {
        Some(r) => r.push_access_level > 0 && ctx.access >= r.push_access_level,
        None => true,
    })
}

/// A context for writing the MR's source branch as the caller: the MR's project, or the fork for
/// MRs from forks, where `allow_collaboration` also lets whoever may merge into the target push to
/// an unprotected source branch (E4.3). None if the caller may not push there.
pub async fn source_ctx(
    app: &App,
    auth: &Auth,
    target: &ProjectCtx,
    mr: &MrRow,
) -> ApiResult<Option<ProjectCtx>> {
    let sp = super::mrs::source_project_id(mr);
    let ctx = if sp == target.id() {
        perm::ctx_for(app, auth, target.project.clone()).await?
    } else {
        let Some(fork) = crate::events::load_project(app, sp).await? else {
            return Ok(None);
        };
        let Ok(mut ctx) = perm::ctx_for(app, auth, fork.clone()).await else {
            return Ok(None);
        };
        if !can_push(app, &ctx, &mr.source_branch).await?
            && mr.allow_collaboration
            && mr.state == "opened"
            && super::mrs::can_merge_target(app, target, &mr.target_branch).await?
        {
            ctx.access = ctx.access.max(DEVELOPER);
        }
        ctx
    };
    Ok(can_push(app, &ctx, &mr.source_branch).await?.then_some(ctx))
}

/// Moves the MR's source branch from `old` to `new` (a commit in the MR's project), in the fork
/// for MRs from forks, then runs the post-push work there.
#[allow(clippy::too_many_arguments)]
pub async fn move_source(
    app: &App,
    target: &ProjectCtx,
    src: &ProjectCtx,
    mr: &MrRow,
    old: &str,
    new: &str,
    user: &User,
    force: bool,
) -> ApiResult<()> {
    let refname = format!("refs/heads/{}", mr.source_branch);
    let sdir = app.cfg.repo_path(src.id());
    if src.id() != target.id() {
        let tdir = app.cfg.repo_path(target.id());
        let mref = format!("refs/merge-requests/{}/head", mr.iid);
        cmd::update_ref(app, &tdir, &mref, new, None).await?;
        let from = tdir.display().to_string();
        cmd::run_ok(
            app,
            &sdir,
            &["fetch", "--no-tags", "--quiet", &from, &mref],
            None,
            &[],
        )
        .await?;
    }
    if !cmd::update_ref(app, &sdir, &refname, new, Some(old)).await? {
        return Err(ApiError::conflict(
            "The source branch changed meanwhile; try again",
        ));
    }
    crate::events::on_push_opts(
        app,
        src.id(),
        Some(user.id),
        vec![RefUpdate {
            old: old.to_string(),
            new: new.to_string(),
            refname,
            force,
        }],
        ci_of(target, src, mr),
    )
    .await
}

/// Who runs the pipelines when the branch of an MR moves from the MR itself.
pub fn ci_of(target: &ProjectCtx, src: &ProjectCtx, mr: &MrRow) -> crate::events::Ci {
    if src.id() == target.id() {
        crate::events::Ci::Pusher
    } else {
        crate::events::Ci::User(mr.author_id)
    }
}

async fn branch_tip(app: &App, project_id: i64, branch: &str) -> ApiResult<Option<gix::ObjectId>> {
    let b = branch.to_string();
    app.repos
        .with(app.cfg.repo_path(project_id), move |r| {
            Ok(repo::resolve_commit(r, &format!("refs/heads/{b}")))
        })
        .await
}

fn tree_of(info: &repo::CommitInfo) -> &str {
    &info.tree
}

fn coded(msg: &str, code: &str) -> ApiError {
    ApiError {
        status: StatusCode::BAD_REQUEST,
        body: json!({"message": msg, "error_code": code}),
    }
}

/// Commits `tree` with `parents` (author defaults to `user`) and moves `branch` from `old`.
#[allow(clippy::too_many_arguments)]
async fn commit_on(
    app: &App,
    ctx: &ProjectCtx,
    user: &User,
    branch: &str,
    old: &str,
    tree: &str,
    parents: &[&str],
    message: &str,
    author: Option<&repo::Signature>,
    force: bool,
) -> ApiResult<String> {
    let dir = app.cfg.repo_path(ctx.id());
    let email = cmd::user_email(app, user).await;
    let mut env = vec![
        ("GIT_COMMITTER_NAME", user.name.clone()),
        ("GIT_COMMITTER_EMAIL", email.clone()),
        (
            "GIT_AUTHOR_NAME",
            author.map_or(user.name.clone(), |a| a.name.clone()),
        ),
        (
            "GIT_AUTHOR_EMAIL",
            author.map_or(email, |a| a.email.clone()),
        ),
    ];
    if let Some(a) = author {
        env.push(("GIT_AUTHOR_DATE", a.time.clone()));
    }
    let mut args = vec!["commit-tree", tree];
    for p in parents {
        args.extend(["-p", p]);
    }
    let new = cmd::run_ok(app, &dir, &args, Some(message.as_bytes()), &env)
        .await?
        .text();
    let refname = format!("refs/heads/{branch}");
    if !cmd::update_ref(app, &dir, &refname, &new, Some(old)).await? {
        return Err(ApiError::conflict(format!(
            "The branch {branch} changed meanwhile; try again"
        )));
    }
    crate::events::on_push(
        app,
        ctx.id(),
        Some(user.id),
        vec![RefUpdate {
            old: old.to_string(),
            new: new.clone(),
            refname,
            force,
        }],
    )
    .await?;
    Ok(new)
}

/// `POST P/repository/commits/:sha/cherry_pick` and `…/revert` (`branch`, `dry_run`, `message`).
async fn pick(
    app: &App,
    auth: &Auth,
    id: &str,
    sha: String,
    p: &Params,
    revert: bool,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(app, auth, id).await?;
    let user = ctx.user()?.clone();
    let branch = p.req("branch")?;
    if !can_push(app, &ctx, &branch).await? {
        return Err(ApiError::forbidden_msg(
            "You are not allowed to push into this branch",
        ));
    }
    let cid = resolve(app, &ctx, Some(sha)).await?;
    let c = commit_info(app, ctx.id(), cid).await?;
    let Some(parent) = c.parents.first().cloned() else {
        return Err(coded(
            "Cannot cherry-pick or revert a root commit",
            "conflict",
        ));
    };
    let head = branch_tip(app, ctx.id(), &branch)
        .await?
        .ok_or_else(|| ApiError::not_found("Branch"))?;
    let h = commit_info(app, ctx.id(), head).await?;
    let dir = app.cfg.repo_path(ctx.id());
    let (base, theirs) = if revert {
        (c.id.clone(), parent.clone())
    } else {
        (parent.clone(), c.id.clone())
    };
    let m = merge_tree(app, &dir, Some(&base), &h.id, &theirs).await?;
    let what = if revert { "revert" } else { "cherry-pick" };
    if !m.clean {
        return Err(coded(
            &format!(
                "Sorry, we cannot {what} this commit automatically. This commit may already have been {what}ed, or a more recent commit may have updated some of its content."
            ),
            "conflict",
        ));
    }
    if m.tree == tree_of(&h) {
        return Err(coded(
            &format!(
                "Sorry, we cannot {what} this commit automatically. It may have already been {what}ed, or a more recent commit may have updated some of its content."
            ),
            "empty",
        ));
    }
    if p.flag("dry_run")? {
        return Ok(Json(json!({"dry_run": "success"})).into_response());
    }
    let message = p.text("message").unwrap_or_else(|| {
        if revert {
            format!("Revert \"{}\"\n\nThis reverts commit {}.", c.title(), c.id)
        } else {
            format!(
                "{}\n\n(cherry picked from commit {})",
                c.message.trim_end(),
                c.id
            )
        }
    });
    let author = (!revert).then_some(&c.author);
    let new = commit_on(
        app,
        &ctx,
        &user,
        &branch,
        &h.id,
        &m.tree,
        &[&h.id],
        &message,
        author,
        false,
    )
    .await?;
    Ok(super::created(commit_detail(app, &ctx, oid(&new)?).await?))
}

async fn cherry_pick(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sha)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    pick(&app, &auth, &id, sha, &p, false).await
}

async fn revert(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sha)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    pick(&app, &auth, &id, sha, &p, true).await
}

// ---- Rebase ----

/// `PUT MR/rebase`: 202, the rebase runs in the background job queue.
async fn rebase(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    let user = ctx.user()?.clone();
    let mr = load(&app, &ctx, iid).await?;
    if mr.state != "opened" {
        return Err(ApiError::method_not_allowed(
            "405 Method Not Allowed".to_string(),
        ));
    }
    if source_ctx(&app, &auth, &ctx, &mr).await?.is_none() {
        return Err(ApiError::forbidden_msg(
            "You are not allowed to push into the source branch",
        ));
    }
    start_rebase(&app, &mr, &user).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"rebase_in_progress": true})),
    )
        .into_response())
}

pub async fn start_rebase(app: &App, mr: &MrRow, user: &User) -> ApiResult<()> {
    let n = sqlx::query("UPDATE merge_requests SET rebase_in_progress = 1, merge_error = NULL WHERE id = ? AND rebase_in_progress = 0")
        .bind(mr.id)
        .execute(&app.db)
        .await?;
    if n.rows_affected() == 1 {
        crate::queue::enqueue(
            app,
            "rebase",
            json!({"mr_id": mr.id, "user_id": user.id}),
            0,
        )
        .await?;
    }
    Ok(())
}

/// The `rebase` background job: replays the source commits on the target, keeping their authors;
/// on the first conflict the branch is left untouched and `merge_error` says why.
pub async fn rebase_job(app: &App, payload: &Value) -> Result<(), String> {
    let mr_id = payload["mr_id"].as_i64().unwrap_or(0);
    let res = rebase_mr(app, mr_id, payload["user_id"].as_i64().unwrap_or(0)).await;
    let err = res.err();
    sqlx::query("UPDATE merge_requests SET rebase_in_progress = 0, merge_error = ? WHERE id = ?")
        .bind(&err)
        .bind(mr_id)
        .execute(&app.db)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

async fn rebase_mr(app: &App, mr_id: i64, user_id: i64) -> Result<(), String> {
    let internal = |e: ApiError| format!("Rebase failed: {}", e.body);
    let mr: MrRow = sqlx::query_as("SELECT * FROM merge_requests WHERE id = ?")
        .bind(mr_id)
        .fetch_one(&app.db)
        .await
        .map_err(|e| e.to_string())?;
    let project = crate::events::load_project(app, mr.project_id)
        .await
        .map_err(internal)?
        .ok_or("project gone")?;
    let user = crate::auth::user_by_id(app, user_id)
        .await
        .map_err(internal)?
        .ok_or("user gone")?;
    let auth = Auth {
        user: Some(user.clone()),
        via: crate::auth::Via::Session,
    };
    let ctx = perm::ctx_for(app, &auth, project).await.map_err(internal)?;
    let src = source_ctx(app, &auth, &ctx, &mr)
        .await
        .map_err(internal)?
        .ok_or("Rebase failed: you are not allowed to push into the source branch")?;
    let dir = app.cfg.repo_path(ctx.id());
    let head = super::mrs::source_head(app, &mr)
        .await
        .map_err(internal)?
        .ok_or("Rebase failed: the source branch does not exist")?;
    let target = branch_tip(app, ctx.id(), &mr.target_branch)
        .await
        .map_err(internal)?
        .ok_or("Rebase failed: the target branch does not exist")?;
    let range = format!("{target}..{head}");
    let list = cmd::run_ok(
        app,
        &dir,
        &[
            "rev-list",
            "--reverse",
            "--topo-order",
            "--no-merges",
            &range,
        ],
        None,
        &[],
    )
    .await
    .map_err(internal)?
    .text();
    let rules = crate::git::hooks::protected_branches(app, src.id())
        .await
        .map_err(|e| e.to_string())?;
    if crate::git::hooks::matching_rule(&rules, &mr.source_branch)
        .is_some_and(|r| !r.allow_force_push)
    {
        return Err("Rebase failed: the source branch is protected from force push".into());
    }
    let mut base = target.to_string();
    for sha in list.lines().filter(|l| !l.is_empty()) {
        let c = commit_info(app, ctx.id(), oid(sha).map_err(internal)?)
            .await
            .map_err(internal)?;
        let parent = c.parents.first().cloned().unwrap_or_default();
        let m = merge_tree(app, &dir, Some(&parent), &base, sha)
            .await
            .map_err(internal)?;
        if !m.clean {
            return Err(format!(
                "Rebase failed: conflict while applying {} ({}). Rebase locally, resolve all conflicts, then push the branch.",
                c.short_id(),
                c.title()
            ));
        }
        let email = cmd::user_email(app, &user).await;
        let env = [
            ("GIT_AUTHOR_NAME", c.author.name.clone()),
            ("GIT_AUTHOR_EMAIL", c.author.email.clone()),
            ("GIT_AUTHOR_DATE", c.author.time.clone()),
            ("GIT_COMMITTER_NAME", user.name.clone()),
            ("GIT_COMMITTER_EMAIL", email),
        ];
        base = cmd::run_ok(
            app,
            &dir,
            &["commit-tree", &m.tree, "-p", &base],
            Some(c.message.as_bytes()),
            &env,
        )
        .await
        .map_err(internal)?
        .text();
    }
    if base == head {
        return Ok(());
    }
    move_source(app, &ctx, &src, &mr, &head.to_string(), &base, &user, true)
        .await
        .map_err(internal)?;
    Ok(())
}

// ---- Conflicts ----

/// Splits a file with conflict markers into text and conflict sections.
pub fn sections(content: &str) -> Vec<Value> {
    let mut out = vec![];
    let (mut text, mut ours, mut theirs) = (String::new(), String::new(), String::new());
    let mut state = 0; // 0 text, 1 ours, 2 theirs
    for line in content.split_inclusive('\n') {
        match (state, line) {
            (0, l) if l.starts_with("<<<<<<< ") || l.trim_end() == "<<<<<<<" => {
                if !text.is_empty() {
                    out.push(json!({"type": "text", "text": std::mem::take(&mut text)}));
                }
                state = 1;
            }
            (1, l) if l.trim_end() == "=======" => state = 2,
            (2, l) if l.starts_with(">>>>>>> ") || l.trim_end() == ">>>>>>>" => {
                out.push(json!({"type": "conflict", "ours": std::mem::take(&mut ours), "theirs": std::mem::take(&mut theirs)}));
                state = 0;
            }
            (0, l) => text.push_str(l),
            (1, l) => ours.push_str(l),
            (_, l) => theirs.push_str(l),
        }
    }
    if !text.is_empty() {
        out.push(json!({"type": "text", "text": text}));
    }
    out
}

struct ConflictState {
    source: String,
    target: String,
    merge: MergeTree,
    files: Vec<(String, String)>, // (path, mode)
    reason: Option<String>,
}

async fn conflict_state(app: &App, ctx: &ProjectCtx, mr: &MrRow) -> ApiResult<ConflictState> {
    let source = super::mrs::source_head(app, mr)
        .await?
        .ok_or_else(|| ApiError::not_found("Source branch"))?
        .to_string();
    let target = branch_tip(app, ctx.id(), &mr.target_branch)
        .await?
        .ok_or_else(|| ApiError::not_found("Target branch"))?
        .to_string();
    let dir = app.cfg.repo_path(ctx.id());
    // The resolution is a merge of the target into the source: ours = source.
    let merge = merge_tree(app, &dir, None, &source, &target).await?;
    let mut paths: Vec<String> = merge.entries.iter().map(|e| e.3.clone()).collect();
    paths.dedup();
    let mut reason = None;
    let mut files = vec![];
    for path in &paths {
        let stages: Vec<&(String, String, u8, String)> =
            merge.entries.iter().filter(|e| &e.3 == path).collect();
        let has = |s: u8| stages.iter().find(|e| e.2 == s);
        match (has(2), has(3)) {
            (Some(o), Some(_)) if o.0.starts_with("100") => files.push((path.clone(), o.0.clone())),
            _ => {
                reason = Some(format!(
                    "{path}: a rename, delete or file type conflict cannot be resolved in the UI"
                ))
            }
        }
    }
    if merge.messages.contains("CONFLICT (rename")
        || merge.messages.contains("CONFLICT (modify/delete)")
    {
        reason.get_or_insert_with(|| {
            "Rename or delete conflicts cannot be resolved in the UI".into()
        });
    }
    if files.len() > MAX_CONFLICT_FILES {
        reason = Some(format!(
            "More than {MAX_CONFLICT_FILES} files are in conflict"
        ));
    }
    Ok(ConflictState {
        source,
        target,
        merge,
        files,
        reason,
    })
}

async fn read_merged(app: &App, project_id: i64, tree: &str, path: &str) -> ApiResult<Vec<u8>> {
    let spec = format!("{tree}:{path}");
    Ok(cmd::run_ok(
        app,
        &app.cfg.repo_path(project_id),
        &["cat-file", "blob", &spec],
        None,
        &[],
    )
    .await?
    .stdout)
}

/// `GET /-/projects/:id/merge_requests/:iid/conflicts`: the conflicted files with their sections,
/// or why they must be resolved locally (with the commands to do so).
async fn conflicts(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    let mr = load(&app, &ctx, iid).await?;
    let st = conflict_state(&app, &ctx, &mr).await?;
    let mut reason = st.reason.clone();
    let mut files = vec![];
    if reason.is_none() {
        for (path, _) in &st.files {
            let data = read_merged(&app, ctx.id(), &st.merge.tree, path).await?;
            if data.len() > MAX_CONFLICT_SIZE {
                reason = Some(format!("{path} is larger than 200 KB"));
                break;
            }
            let Ok(text) = String::from_utf8(data) else {
                reason = Some(format!("{path} is not UTF-8 text"));
                break;
            };
            files.push(json!({"path": path, "content": text, "sections": sections(&text)}));
        }
    }
    // For a shell: branch names may hold any character that git allows, `$(…)` included.
    let quote = |b: &str| format!("'{}'", b.replace('\'', "'\\''"));
    let commands = format!(
        "git fetch origin\ngit checkout {s}\ngit merge {t}\n# resolve the conflicts, then:\ngit commit\ngit push origin {s}",
        s = quote(&mr.source_branch),
        t = quote(&format!("origin/{}", mr.target_branch))
    );
    Ok(Json(json!({
        "conflicts": !st.merge.clean, "resolvable": reason.is_none() && !st.merge.clean, "reason": reason,
        "source_sha": st.source, "target_sha": st.target, "source_branch": mr.source_branch,
        "target_branch": mr.target_branch, "files": if reason.is_none() { files } else { vec![] }, "commands": commands,
        "can_push": source_ctx(&app, &auth, &ctx, &mr).await?.is_some(),
    })))
}

/// `POST /-/projects/:id/merge_requests/:iid/conflicts/resolve` with `source_sha`, `target_sha`
/// (as the user saw them: 409 if they moved), `files: [{path, content}]` and an optional
/// `commit_message`: commits the merge of the target into the source branch.
async fn resolve_conflicts(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let user = ctx.user()?.clone();
    let mr = load(&app, &ctx, iid).await?;
    if mr.state != "opened" {
        return Err(ApiError::method_not_allowed(
            "405 Method Not Allowed".to_string(),
        ));
    }
    let src = source_ctx(&app, &auth, &ctx, &mr).await?.ok_or_else(|| {
        ApiError::forbidden_msg("You are not allowed to push into the source branch")
    })?;
    let st = conflict_state(&app, &ctx, &mr).await?;
    if p.text("source_sha").as_deref() != Some(&st.source)
        || p.text("target_sha").as_deref() != Some(&st.target)
    {
        return Err(ApiError::conflict(
            "The source or target branch changed; reload the conflicts",
        ));
    }
    if let Some(r) = st.reason {
        return Err(ApiError::bad_request(r));
    }
    if st.merge.clean {
        return Err(ApiError::bad_request("There are no conflicts to resolve"));
    }
    let given: Vec<(String, String)> = p
        .value("files")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|f| {
                    Some((
                        f["path"].as_str()?.to_string(),
                        f["content"].as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    for (path, _) in &st.files {
        let Some((_, content)) = given.iter().find(|(gp, _)| gp == path) else {
            return Err(ApiError::param(format!("files: {path} is not resolved")));
        };
        if content
            .lines()
            .any(|l| l.starts_with("<<<<<<< ") || l.starts_with(">>>>>>> "))
        {
            return Err(ApiError::param(format!(
                "files: {path} still has conflict markers"
            )));
        }
    }
    let dir = app.cfg.repo_path(ctx.id());
    let index =
        std::env::temp_dir().join(format!("gitrs-index-{}", crate::crypto::random_alnum(16)));
    let env = [("GIT_INDEX_FILE", index.display().to_string())];
    let result: ApiResult<String> = async {
        cmd::run_ok(&app, &dir, &["read-tree", &st.merge.tree], None, &env).await?;
        for (path, mode) in &st.files {
            let content = &given.iter().find(|(gp, _)| gp == path).expect("checked").1;
            let blob = cmd::run_ok(
                &app,
                &dir,
                &["hash-object", "-w", "--stdin"],
                Some(content.as_bytes()),
                &[],
            )
            .await?
            .text();
            let info = format!("{mode},{blob},{path}");
            cmd::run_ok(
                &app,
                &dir,
                &["update-index", "--cacheinfo", &info],
                None,
                &env,
            )
            .await?;
        }
        Ok(cmd::run_ok(&app, &dir, &["write-tree"], None, &env)
            .await?
            .text())
    }
    .await;
    let _ = std::fs::remove_file(&index);
    let tree = result?;
    let message = p.text("commit_message").unwrap_or_else(|| {
        format!(
            "Merge branch '{}' into '{}'\n\n# Conflicts resolved in gitrs",
            mr.target_branch, mr.source_branch
        )
    });
    let email = cmd::user_email(&app, &user).await;
    let env = [
        ("GIT_AUTHOR_NAME", user.name.clone()),
        ("GIT_AUTHOR_EMAIL", email.clone()),
        ("GIT_COMMITTER_NAME", user.name.clone()),
        ("GIT_COMMITTER_EMAIL", email),
    ];
    let new = cmd::run_ok(
        &app,
        &dir,
        &["commit-tree", &tree, "-p", &st.source, "-p", &st.target],
        Some(message.as_bytes()),
        &env,
    )
    .await?
    .text();
    move_source(&app, &ctx, &src, &mr, &st.source, &new, &user, false).await?;
    Ok(Json(super::mrs::mr_json(&app, &ctx, iid, true).await?))
}
