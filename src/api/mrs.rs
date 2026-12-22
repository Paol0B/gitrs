//! Merge requests: CRUD, commits, diffs, approvals, pre-merge checks and the merge itself
//! (`git merge-tree --write-tree`, `commit-tree`, `update-ref`; no working copy).

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::issues::{
    assignee_ids, label_names, label_update, milestone_note, set_assignees, set_labels,
    valid_assignees,
};
use super::notes::{system_note, system_note_tx};
use super::repository::{commit_info, diff, oid};
use super::{created, no_content};
use crate::auth::Auth;
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::git::cmd::{self, ZERO_SHA};
use crate::git::hooks::RefUpdate;
use crate::git::repo;
use crate::models::{DEVELOPER, OWNER, Project, REPORTER, User};
use crate::params::{Params, paginated};
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    let m = "/api/v4/projects/{id}/merge_requests";
    Router::new()
        .route("/api/v4/merge_requests", get(global_list))
        .route(m, get(project_list).post(create))
        .route(
            &format!("{m}/{{iid}}"),
            get(show).put(update).delete(remove),
        )
        .route(&format!("{m}/{{iid}}/commits"), get(commits))
        .route(&format!("{m}/{{iid}}/diffs"), get(diffs))
        .route(
            &format!("{m}/{{iid}}/pipelines"),
            get(pipelines).post(create_mr_pipeline),
        )
        .route(
            &format!("{m}/{{iid}}/cancel_merge_when_pipeline_succeeds"),
            post(cancel_mwps),
        )
        .route(&format!("{m}/{{iid}}/merge"), put(merge))
        .route(&format!("{m}/{{iid}}/approve"), post(approve))
        .route(&format!("{m}/{{iid}}/unapprove"), post(unapprove))
        .route(&format!("{m}/{{iid}}/approvals"), get(approvals))
}

#[derive(sqlx::FromRow, Clone)]
pub struct MrRow {
    pub id: i64,
    pub project_id: i64,
    pub iid: i64,
    pub author_id: i64,
    pub title: String,
    pub description: String,
    pub state: String,
    pub source_branch: String,
    pub target_branch: String,
    pub head_sha: Option<String>,
    pub milestone_id: Option<i64>,
    pub draft: bool,
    pub squash: bool,
    pub should_remove_source_branch: Option<bool>,
    pub force_remove_source_branch: bool,
    pub merge_commit_sha: Option<String>,
    pub squash_commit_sha: Option<String>,
    pub merged_by_id: Option<i64>,
    pub merged_at: Option<String>,
    pub merge_base_sha: Option<String>,
    pub merged_target_sha: Option<String>,
    pub closed_by_id: Option<i64>,
    pub closed_at: Option<String>,
    pub merge_status_key: Option<String>,
    pub has_conflicts: bool,
    pub merge_error: Option<String>,
    pub discussion_locked: bool,
    pub created_at: String,
    pub updated_at: String,
    pub merge_user_id: Option<i64>,
    pub merge_params: Option<String>,
    pub merge_when_pipeline_succeeds: bool,
    pub rebase_in_progress: bool,
    pub source_project_id: Option<i64>,
    pub allow_collaboration: bool,
}

pub async fn load(app: &App, ctx: &ProjectCtx, iid: i64) -> ApiResult<MrRow> {
    sqlx::query_as("SELECT * FROM merge_requests WHERE project_id = ? AND iid = ?")
        .bind(ctx.id())
        .bind(iid)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Merge Request"))
}

/// Fetches a fork's branch into the target's `refs/merge-requests/<iid>/head` (E4.3).
pub async fn sync_fork_head(
    app: &App,
    target_id: i64,
    fork_id: i64,
    branch: &str,
    iid: i64,
) -> ApiResult<()> {
    let spec = format!("+refs/heads/{branch}:refs/merge-requests/{iid}/head");
    let fork = app.cfg.repo_path(fork_id).display().to_string();
    cmd::run_ok(
        app,
        &app.cfg.repo_path(target_id),
        &["fetch", "--no-tags", "--quiet", &fork, &spec],
        None,
        &[],
    )
    .await?;
    app.repos.forget(&app.cfg.repo_path(target_id));
    Ok(())
}

/// The project whose branch the MR merges from (the fork, or the MR's own project).
pub fn source_project_id(mr: &MrRow) -> i64 {
    mr.source_project_id.unwrap_or(mr.project_id)
}

/// The source branch head: in the fork for MRs from forks (if the fork still exists, else the
/// saved `refs/merge-requests/<iid>/head`), else in the project.
pub async fn source_head(app: &App, mr: &MrRow) -> ApiResult<Option<gix::ObjectId>> {
    let sp = source_project_id(mr);
    if sp != mr.project_id {
        if crate::events::load_project(app, sp).await?.is_some() {
            return branch_head(app, sp, &mr.source_branch).await;
        }
        let r = format!("refs/merge-requests/{}/head", mr.iid);
        return app
            .repos
            .with(app.cfg.repo_path(mr.project_id), move |rp| {
                Ok(repo::resolve_commit(rp, &r))
            })
            .await;
    }
    branch_head(app, mr.project_id, &mr.source_branch).await
}

pub async fn target_head(
    app: &App,
    project_id: i64,
    mr: &MrRow,
) -> ApiResult<Option<gix::ObjectId>> {
    branch_head(app, project_id, &mr.target_branch).await
}

async fn branch_head(app: &App, project_id: i64, branch: &str) -> ApiResult<Option<gix::ObjectId>> {
    let b = format!("refs/heads/{branch}");
    app.repos
        .with(app.cfg.repo_path(project_id), move |r| {
            Ok(repo::resolve_commit(r, &b))
        })
        .await
}

/// `diff_refs` of an MR: (base, start, head). Merged MRs keep the refs they were merged with.
pub async fn refs_of(
    app: &App,
    project_id: i64,
    mr: &MrRow,
) -> ApiResult<Option<(String, String, String)>> {
    let Some(head) = mr.head_sha.clone() else {
        return Ok(None);
    };
    if mr.state == "merged"
        && let (Some(b), Some(t)) = (&mr.merge_base_sha, &mr.merged_target_sha)
    {
        return Ok(Some((b.clone(), t.clone(), head)));
    }
    let Some(target) = branch_head(app, project_id, &mr.target_branch).await? else {
        return Ok(None);
    };
    let h = oid(&head)?;
    let base = app
        .repos
        .with(app.cfg.repo_path(project_id), move |r| {
            repo::merge_base(r, target, h)
        })
        .await?;
    Ok(Some((
        base.map(|b| b.to_string())
            .unwrap_or_else(|| target.to_string()),
        target.to_string(),
        head,
    )))
}

pub async fn diff_refs(app: &App, ctx: &ProjectCtx, mr_id: i64) -> ApiResult<Value> {
    let mr: MrRow = sqlx::query_as("SELECT * FROM merge_requests WHERE id = ?")
        .bind(mr_id)
        .fetch_one(&app.db)
        .await?;
    Ok(match refs_of(app, ctx.id(), &mr).await? {
        Some((b, s, h)) => json!({"base_sha": b, "start_sha": s, "head_sha": h}),
        None => Value::Null,
    })
}

/// Conflict check with `git merge-tree`, cached per (source head, target head).
async fn conflicts(app: &App, project_id: i64, mr: &MrRow) -> ApiResult<Option<bool>> {
    if mr.state != "opened" {
        return Ok(Some(false));
    }
    let (Some(head), Some(target)) = (
        mr.head_sha.clone(),
        branch_head(app, project_id, &mr.target_branch).await?,
    ) else {
        return Ok(None);
    };
    let key = format!("{head}:{target}");
    if mr.merge_status_key.as_deref() == Some(key.as_str()) {
        return Ok(Some(mr.has_conflicts));
    }
    let out = cmd::run(
        app,
        &app.cfg.repo_path(project_id),
        &[
            "merge-tree",
            "--write-tree",
            "--no-messages",
            &target.to_string(),
            &head,
        ],
        None,
        &[],
    )
    .await?;
    let conflict = match out.status {
        0 => false,
        1 => true,
        _ => return Ok(None),
    };
    // A cache; MCP `read` tools must not write (SPEC-MCP §7.6), they just recompute.
    if !crate::mcp::read_only() {
        if conflict && !mr.has_conflicts {
            // An open MR entering conflict: `unmergeable` todo for its author (E1.13).
            super::add_todos(
                app,
                project_id,
                mr.author_id,
                "MergeRequest",
                mr.id,
                "unmergeable",
                &[mr.author_id],
                "",
                None,
            )
            .await?;
        }
        sqlx::query(
            "UPDATE merge_requests SET merge_status_key = ?, has_conflicts = ? WHERE id = ?",
        )
        .bind(&key)
        .bind(conflict)
        .bind(mr.id)
        .execute(&app.db)
        .await?;
    }
    Ok(Some(conflict))
}

/// A failed pipeline at the head of open MRs: `build_failed` todo for their authors (E1.13).
pub async fn pipeline_failed(app: &App, pl: &crate::ci::pipeline::PipelineRow) -> ApiResult<()> {
    let mrs: Vec<(i64, i64, Option<i64>)> = sqlx::query_as(
        "SELECT id, author_id, merge_user_id FROM merge_requests WHERE project_id = ? AND state = 'opened' AND head_sha = ? \
         AND (source_branch = ? OR ? = 'refs/merge-requests/' || iid || '/head')",
    )
    .bind(pl.project_id)
    .bind(&pl.sha)
    .bind(&pl.r#ref)
    .bind(&pl.r#ref)
    .fetch_all(&app.db)
    .await?;
    let project = crate::events::load_project(app, pl.project_id).await?;
    for (id, author, merge_user) in mrs {
        let author_of_pipeline = pl.user_id.unwrap_or(author);
        let mut to = vec![author];
        to.extend(merge_user.filter(|m| *m != author));
        super::add_todos(
            app,
            pl.project_id,
            author_of_pipeline,
            "MergeRequest",
            id,
            "build_failed",
            &to,
            "",
            None,
        )
        .await?;
        if let Some(p) = &project {
            cancel_auto_merge(app, p, id, None, "the pipeline failed").await?;
        }
    }
    Ok(())
}

async fn latest_pipeline(
    app: &App,
    project_id: i64,
    mr: &MrRow,
) -> ApiResult<Option<crate::ci::pipeline::PipelineRow>> {
    let Some(head) = &mr.head_sha else {
        return Ok(None);
    };
    Ok(sqlx::query_as(
        // Downstream (child, multi-project) pipelines never stand for the MR.
        "SELECT * FROM pipelines WHERE project_id IN (?, ?) AND sha = ? AND parent_pipeline_id IS NULL ORDER BY id DESC LIMIT 1",
    )
    .bind(project_id)
    .bind(source_project_id(mr))
    .bind(head)
    .fetch_optional(&app.db)
    .await?)
}

async fn unresolved(app: &App, mr_id: i64) -> ApiResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT COUNT(DISTINCT discussion_id) FROM notes WHERE noteable_type = 'MergeRequest' AND noteable_id = ? AND resolvable = 1 AND resolved = 0",
    )
    .bind(mr_id)
    .fetch_one(&app.db)
    .await?)
}

/// GitLab `detailed_merge_status`, first failing check wins.
async fn detailed_status(
    app: &App,
    p: &Project,
    mr: &MrRow,
    check_conflicts: bool,
) -> ApiResult<(&'static str, &'static str, Option<bool>)> {
    if mr.state != "opened" {
        return Ok(("not_open", "cannot_be_merged", Some(false)));
    }
    let conflict = if check_conflicts {
        conflicts(app, p.id, mr).await?
    } else {
        let target = branch_head(app, p.id, &mr.target_branch).await?;
        let key = mr
            .head_sha
            .as_ref()
            .zip(target)
            .map(|(h, t)| format!("{h}:{t}"));
        (key.is_some() && key == mr.merge_status_key).then_some(mr.has_conflicts)
    };
    let merge_status = match conflict {
        Some(true) => "cannot_be_merged",
        Some(false) => "can_be_merged",
        None => "unchecked",
    };
    if mr.head_sha.is_none() || source_head(app, mr).await?.is_none() {
        return Ok(("broken_status", "cannot_be_merged", conflict));
    }
    if mr.draft {
        return Ok(("draft_status", merge_status, conflict));
    }
    if p.only_allow_merge_if_pipeline_succeeds {
        match latest_pipeline(app, p.id, mr).await? {
            Some(pl) if pl.status == "success" => {}
            Some(pl) if crate::ci::pipeline::ACTIVE.contains(&pl.status.as_str()) => {
                return Ok(("ci_still_running", merge_status, conflict));
            }
            _ => return Ok(("ci_must_pass", merge_status, conflict)),
        }
    }
    if p.only_allow_merge_if_all_discussions_are_resolved && unresolved(app, mr.id).await? > 0 {
        return Ok(("discussions_not_resolved", merge_status, conflict));
    }
    let approved = match super::approvals::rules_for(app, p, mr).await {
        Ok(rules) => rules.iter().all(|r| r.approved()),
        // Unknown code owners block this merge request, not the lists that show it.
        Err(e) if e.status.is_client_error() => false,
        Err(e) => return Err(e),
    };
    if !approved {
        return Ok(("not_approved", merge_status, conflict));
    }
    match conflict {
        Some(true) => Ok(("conflict", merge_status, conflict)),
        None => Ok(("unchecked", merge_status, conflict)),
        Some(false) => {
            if p.merge_method == "ff" || p.merge_method == "rebase_merge" {
                let (Some(t), Some(h)) = (
                    branch_head(app, p.id, &mr.target_branch).await?,
                    mr.head_sha.as_ref(),
                ) else {
                    return Ok(("broken_status", merge_status, conflict));
                };
                let h = oid(h)?;
                if !app
                    .repos
                    .with(app.cfg.repo_path(p.id), move |r| repo::is_ancestor(r, t, h))
                    .await?
                {
                    return Ok(("need_rebase", merge_status, conflict));
                }
            }
            Ok(("mergeable", merge_status, conflict))
        }
    }
}

pub async fn mr_entity(app: &App, ctx: &ProjectCtx, mr: &MrRow, full: bool) -> ApiResult<Value> {
    let p = &ctx.project;
    let assignees = assignee_ids(app, "mr_assignees", "merge_request_id", mr.id).await?;
    let reviewers = assignee_ids(app, "mr_reviewers", "merge_request_id", mr.id).await?;
    let mut ids: Vec<i64> = assignees.iter().chain(reviewers.iter()).copied().collect();
    ids.extend(
        [Some(mr.author_id), mr.merged_by_id, mr.closed_by_id]
            .into_iter()
            .flatten(),
    );
    let users = entities::users_by_ids(app, &ids).await?;
    let ujson = |l: &[i64]| -> Vec<Value> {
        l.iter()
            .filter_map(|i| users.get(i))
            .map(|u| entities::user_basic(app, u))
            .collect()
    };
    let milestone = entities::milestone_by_id(app, mr.milestone_id).await?;
    let (notes,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM notes WHERE noteable_type = 'MergeRequest' AND noteable_id = ? AND system = 0")
        .bind(mr.id)
        .fetch_one(&app.db)
        .await?;
    let (detailed, merge_status, conflict) = detailed_status(app, p, mr, full).await?;
    let author = users.get(&mr.author_id).map(|u| {
        let mut v = entities::user_basic(app, u);
        v["bot"] = json!(false);
        v
    });
    let merged_by = entities::user_opt(app, mr.merged_by_id.and_then(|i| users.get(&i)));
    // `merge_user`: who merged, or who set the auto-merge while it is pending.
    let merge_user = match (mr.merged_by_id, mr.merge_user_id) {
        (None, Some(u)) => entities::user_opt(app, crate::auth::user_by_id(app, u).await?.as_ref()),
        _ => merged_by.clone(),
    };
    let remove_source = mr
        .should_remove_source_branch
        .unwrap_or(p.remove_source_branch_after_merge)
        || mr.force_remove_source_branch;
    let (up, down) = super::awards::votes(app, "MergeRequest", mr.id).await?;
    let mut v = json!({
        "id": mr.id, "iid": mr.iid, "project_id": p.id, "title": mr.title, "description": mr.description, "state": mr.state,
        "created_at": mr.created_at, "updated_at": mr.updated_at, "merged_by": merged_by, "merge_user": merge_user,
        "merged_at": mr.merged_at, "closed_by": entities::user_opt(app, mr.closed_by_id.and_then(|i| users.get(&i))),
        "closed_at": mr.closed_at, "target_branch": mr.target_branch, "source_branch": mr.source_branch,
        "user_notes_count": notes, "upvotes": up, "downvotes": down, "author": author,
        "assignees": ujson(&assignees), "assignee": ujson(&assignees).first().cloned().unwrap_or(Value::Null),
        "reviewers": ujson(&reviewers), "source_project_id": source_project_id(mr), "target_project_id": p.id,
        "labels": label_names(app, "mr_labels", "merge_request_id", mr.id).await?, "draft": mr.draft, "imported": false,
        "imported_from": "none", "work_in_progress": mr.draft,
        "milestone": milestone.as_ref().map(|m| entities::milestone(app, p, m)), "merge_when_pipeline_succeeds": mr.merge_when_pipeline_succeeds,
        "auto_merge_enabled": mr.merge_when_pipeline_succeeds,
        "merge_status": merge_status, "detailed_merge_status": detailed, "merge_after": null, "sha": mr.head_sha,
        "merge_commit_sha": mr.merge_commit_sha, "squash_commit_sha": mr.squash_commit_sha, "discussion_locked": mr.discussion_locked,
        "should_remove_source_branch": mr.should_remove_source_branch, "force_remove_source_branch": remove_source,
        "prepared_at": mr.created_at, "allow_collaboration": mr.allow_collaboration, "allow_maintainer_to_push": mr.allow_collaboration,
        "reference": format!("!{}", mr.iid), "references": entities::references(p, '!', mr.iid),
        "web_url": format!("{}/-/merge_requests/{}", entities::project_url(app, p), mr.iid), "time_stats": entities::time_stats(),
        "squash": mr.squash, "squash_on_merge": mr.squash, "task_completion_status": entities::task_status(&mr.description),
        "has_conflicts": conflict.unwrap_or(false), "blocking_discussions_resolved": unresolved(app, mr.id).await? == 0 || !p.only_allow_merge_if_all_discussions_are_resolved,
        "approvals_before_merge": if p.approvals_before_merge > 0 { json!(p.approvals_before_merge) } else { Value::Null },
    });
    if full {
        let pl = latest_pipeline(app, p.id, mr).await?;
        let refs = refs_of(app, p.id, mr).await?;
        let changes = match &refs {
            Some((b, _, h)) => {
                let (files, overflow) = diff(app, p.id, Some(oid(b)?), oid(h)?).await?;
                if overflow {
                    format!("{}+", files.len())
                } else {
                    files.len().to_string()
                }
            }
            None => "0".into(),
        };
        let me = ctx.user.as_ref();
        let o = v.as_object_mut().unwrap();
        o.insert("subscribed".into(), json!(false));
        o.insert("changes_count".into(), json!(changes));
        o.insert(
            "latest_build_started_at".into(),
            json!(pl.as_ref().and_then(|p| p.started_at.clone())),
        );
        o.insert(
            "latest_build_finished_at".into(),
            json!(pl.as_ref().and_then(|p| p.finished_at.clone())),
        );
        o.insert("first_deployed_to_production_at".into(), Value::Null);
        o.insert(
            "pipeline".into(),
            pl.as_ref()
                .map(|x| crate::ci::pipeline::pipeline_basic(app, p, x))
                .unwrap_or(Value::Null),
        );
        let head_pipeline = match &pl {
            Some(x) => crate::ci::pipeline::pipeline_full(app, p, x).await?,
            None => Value::Null,
        };
        o.insert("head_pipeline".into(), head_pipeline);
        o.insert(
            "diff_refs".into(),
            refs.map(|(b, s, h)| json!({"base_sha": b, "start_sha": s, "head_sha": h}))
                .unwrap_or(Value::Null),
        );
        o.insert("merge_error".into(), json!(mr.merge_error));
        o.insert("rebase_in_progress".into(), json!(mr.rebase_in_progress));
        o.insert("diverged_commits_count".into(), Value::Null);
        o.insert("first_contribution".into(), json!(false));
        o.insert(
            "user".into(),
            json!({"can_merge": me.is_some() && can_merge_target(app, ctx, &mr.target_branch).await.unwrap_or(false)}),
        );
    }
    Ok(v)
}

pub async fn mr_json(app: &App, ctx: &ProjectCtx, iid: i64, full: bool) -> ApiResult<Value> {
    let mr = load(app, ctx, iid).await?;
    mr_entity(app, ctx, &mr, full).await
}

/// MR list; `project = None` across visible projects.
pub async fn list(
    app: &App,
    auth: &Auth,
    p: &Params,
    project: Option<&ProjectCtx>,
    search: Option<&str>,
) -> ApiResult<Response> {
    let page = p.page()?;
    let mut f = super::issues::common_filters(
        app,
        p,
        "m",
        "mr_labels",
        "merge_request_id",
        "mr_assignees",
        "merge_request_id",
        auth.user.as_ref().map(|u| u.id),
    )
    .await?;
    match project {
        Some(ctx) => {
            ctx.require_code()?;
            f.sql.push(format!("m.project_id = {}", ctx.id()));
        }
        None => {
            let user = auth.user()?;
            f.sql.push(format!(
                "m.project_id IN (SELECT p.id FROM projects p WHERE {})",
                perm::code_filter(Some(user))
            ));
            // Set by `GET /groups/:id/merge_requests`: the group's traversal prefix.
            let group = p
                .str("__group")
                .filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit() || c == '/'));
            if let Some(t) = &group {
                f.sql.push(format!("m.project_id IN (SELECT p.id FROM projects p JOIN namespaces x ON x.id = p.namespace_id WHERE x.traversal LIKE '{t}%')"));
            }
            match p.str("scope").as_deref().unwrap_or(if search.is_some() || group.is_some() { "all" } else { "created_by_me" }) {
                "created_by_me" | "created-by-me" => f.sql.push(format!("m.author_id = {}", user.id)),
                "assigned_to_me" | "assigned-to-me" => {
                    f.sql.push(format!("EXISTS (SELECT 1 FROM mr_assignees a WHERE a.merge_request_id = m.id AND a.user_id = {})", user.id))
                }
                "all" => {}
                _ => return Err(ApiError::param("scope does not have a valid value")),
            }
        }
    }
    if let Some(r) = p.i64("reviewer_id")? {
        f.sql.push(format!("EXISTS (SELECT 1 FROM mr_reviewers r WHERE r.merge_request_id = m.id AND r.user_id = {r})"));
    }
    if let Some(r) = p.text("reviewer_username") {
        f.sql.push("EXISTS (SELECT 1 FROM mr_reviewers r JOIN users ru ON ru.id = r.user_id WHERE r.merge_request_id = m.id AND ru.username = ? COLLATE NOCASE)".into());
        f.binds.push(r);
    }
    for (k, col) in [
        ("source_branch", "m.source_branch"),
        ("target_branch", "m.target_branch"),
    ] {
        if let Some(b) = p.text(k) {
            f.sql.push(format!("{col} = ?"));
            f.binds.push(b);
        }
    }
    if let Some(d) = p.bool("draft")?.or(p.bool("wip")?) {
        f.sql.push(format!("m.draft = {}", d as i32));
    }
    if let Some(s) = search.map(str::to_string).or_else(|| p.text("search")) {
        f.sql
            .push("(m.title LIKE ? ESCAPE '\\' OR m.description LIKE ? ESCAPE '\\')".into());
        f.binds.push(db::like_pattern(&s));
        f.binds.push(db::like_pattern(&s));
    }
    let order = super::issues::order_clause(p, "m", &[("merged_at", "merged_at")])?;
    let where_ = if f.sql.is_empty() {
        "1=1".into()
    } else {
        f.sql.join(" AND ")
    };
    let sql = format!(
        "SELECT m.* FROM merge_requests m WHERE {where_} ORDER BY {order} LIMIT ? OFFSET ?"
    );
    let mut q = sqlx::query_as::<_, MrRow>(sqlx::AssertSqlSafe(&*sql));
    for b in &f.binds {
        q = q.bind(b);
    }
    let rows = q
        .bind(page.limit())
        .bind(page.offset())
        .fetch_all(&app.db)
        .await?;
    let csql = format!("SELECT COUNT(*) FROM merge_requests m WHERE {where_}");
    let mut cq = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(&*csql));
    for b in &f.binds {
        cq = cq.bind(b);
    }
    let total = cq.fetch_one(&app.db).await?;
    let mut items = vec![];
    for mr in &rows {
        let ctx = match project {
            Some(c) => ProjectCtx {
                project: c.project.clone(),
                access: c.access,
                member_level: c.member_level,
                user: c.user.clone(),
                job_id: None,
            },
            None => {
                let pr = crate::events::load_project(app, mr.project_id)
                    .await?
                    .ok_or_else(|| ApiError::internal("project vanished"))?;
                perm::ctx_for(app, auth, pr).await?
            }
        };
        items.push(mr_entity(app, &ctx, mr, false).await?);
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
    ctx.require_code()?;
    Ok(Json(mr_json(&app, &ctx, iid, true).await?))
}

fn draft_title(title: &str) -> (String, bool) {
    let t = title.trim();
    for prefix in [
        "Draft:", "Draft -", "[Draft]", "(Draft)", "draft:", "[draft]", "(draft)",
    ] {
        if let Some(rest) = t.strip_prefix(prefix) {
            return (format!("Draft: {}", rest.trim_start()), true);
        }
    }
    (t.to_string(), false)
}

fn undraft(title: &str) -> String {
    let (t, d) = draft_title(title);
    if d {
        t.trim_start_matches("Draft:").trim_start().to_string()
    } else {
        t
    }
}

fn check_unsupported(p: &Params, ctx: &ProjectCtx, creating: bool) -> ApiResult<()> {
    if !creating
        && let Some(t) = p.i64("target_project_id")?
        && t != ctx.id()
    {
        return Err(ApiError::bad_request(
            "the target project of a merge request cannot be changed",
        ));
    }
    for k in ["merge_when_pipeline_succeeds", "auto_merge"] {
        if p.flag(k)? {
            return Err(ApiError::bad_request(format!(
                "{k} is not supported by gitrs"
            )));
        }
    }
    if p.has("approvals_before_merge") {
        return Err(ApiError::bad_request(
            "per-merge-request approvals_before_merge is not supported; set it on the project",
        ));
    }
    Ok(())
}

async fn create(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    check_unsupported(&p, &ctx, true)?;
    let user = ctx.user()?.clone();
    // An MR from a fork is created on the fork with `target_project_id`; it belongs to the target
    // and its commits are fetched into `refs/merge-requests/<iid>/head` there (E4.3).
    let source_id = ctx.id();
    let ctx = match p.i64("target_project_id")?.filter(|t| *t != ctx.id()) {
        Some(t) => {
            if ctx.project.forked_from_id != Some(t) {
                return Err(ApiError::validation(
                    "validate_fork",
                    "Source project is not a fork of the target project",
                ));
            }
            let tctx = perm::project_ctx(&app, &auth, &t.to_string()).await?;
            tctx.require_code()?;
            tctx
        }
        None => ctx,
    };
    let fork = (source_id != ctx.id()).then_some(source_id);
    let source = p.req("source_branch")?;
    let target = p.req("target_branch")?;
    let (mut title, mut draft) = draft_title(&p.req("title")?);
    if p.flag("draft")? && !draft {
        title = format!("Draft: {title}");
        draft = true;
    }
    if source == target && fork.is_none() {
        return Err(ApiError::validation(
            "validate_branches",
            "You can't use same project/branch for source and target",
        ));
    }
    let head = branch_head(&app, source_id, &source)
        .await?
        .ok_or_else(|| ApiError::validation("source_branch", "is invalid"))?;
    branch_head(&app, ctx.id(), &target)
        .await?
        .ok_or_else(|| ApiError::validation("target_branch", "is invalid"))?;
    let dup: Option<(i64,)> = sqlx::query_as("SELECT iid FROM merge_requests WHERE project_id = ? AND source_branch = ? AND target_branch = ? AND state = 'opened' AND COALESCE(source_project_id, project_id) = ?")
        .bind(ctx.id())
        .bind(&source)
        .bind(&target)
        .bind(source_id)
        .fetch_optional(&app.db)
        .await?;
    if let Some((iid,)) = dup {
        return Err(ApiError::conflict(format!(
            "Another open merge request already exists for this source branch: !{iid}"
        )));
    }
    let (description, cmds) = super::quick::extract(
        &p.str("description").unwrap_or_default(),
        "MergeRequest",
        &ctx,
        user.id,
    );
    let manage = ctx.access >= REPORTER;
    let milestone = p.i64("milestone_id")?.filter(|m| *m != 0);
    if let Some(m) = milestone {
        super::issues::check_milestone(&app, &ctx, m).await?;
    }
    let mut assignee_list = p.ids("assignee_ids")?.unwrap_or_default();
    if let Some(a) = p.i64("assignee_id")? {
        assignee_list.push(a);
    }
    let assignees = valid_assignees(&app, &ctx, &assignee_list).await?;
    let reviewers =
        valid_assignees(&app, &ctx, &p.ids("reviewer_ids")?.unwrap_or_default()).await?;
    let squash = match ctx.project.squash_option.as_str() {
        "always" => true,
        "never" => false,
        "default_on" => p.bool("squash")?.unwrap_or(true),
        _ => p.flag("squash")?,
    };
    let now = db::now();
    let mut tx = app.db.begin().await?;
    let iid: i64 = sqlx::query_scalar(
        "UPDATE projects SET mr_iid_seq = mr_iid_seq + 1 WHERE id = ? RETURNING mr_iid_seq",
    )
    .bind(ctx.id())
    .fetch_one(&mut *tx)
    .await?;
    let mr_id: i64 = sqlx::query_scalar(
        "INSERT INTO merge_requests (project_id, iid, author_id, title, description, source_branch, target_branch, head_sha, milestone_id, draft, squash, \
         should_remove_source_branch, created_at, updated_at, source_project_id, allow_collaboration) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(ctx.id())
    .bind(iid)
    .bind(user.id)
    .bind(&title)
    .bind(&description)
    .bind(&source)
    .bind(&target)
    .bind(head.to_string())
    .bind(milestone)
    .bind(draft)
    .bind(squash)
    .bind(p.bool("remove_source_branch")?)
    .bind(&now)
    .bind(&now)
    .bind(fork)
    .bind(p.flag("allow_collaboration")? || p.flag("allow_maintainer_to_push")?)
    .fetch_one(&mut *tx)
    .await?;
    for a in &assignees {
        sqlx::query("INSERT INTO mr_assignees (merge_request_id, user_id) VALUES (?,?)")
            .bind(mr_id)
            .bind(a.id)
            .execute(&mut *tx)
            .await?;
    }
    for r in &reviewers {
        sqlx::query("INSERT INTO mr_reviewers (merge_request_id, user_id) VALUES (?,?)")
            .bind(mr_id)
            .bind(r.id)
            .execute(&mut *tx)
            .await?;
    }
    let labels = if manage {
        let l =
            super::issues::label_ids(&mut tx, &ctx.project, &p.list("labels").unwrap_or_default())
                .await?;
        super::issues::exclusive_scopes(&mut tx, &[], l).await?
    } else {
        vec![]
    };
    for l in &labels {
        sqlx::query("INSERT INTO mr_labels (merge_request_id, label_id) VALUES (?,?)")
            .bind(mr_id)
            .bind(l)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    // Keeps the MR's commits reachable even if the source branch is deleted.
    match fork {
        Some(f) => sync_fork_head(&app, ctx.id(), f, &source, iid).await?,
        None => {
            cmd::update_ref(
                &app,
                &app.cfg.repo_path(ctx.id()),
                &format!("refs/merge-requests/{iid}/head"),
                &head.to_string(),
                None,
            )
            .await?;
        }
    }
    super::add_todos(
        &app,
        ctx.id(),
        user.id,
        "MergeRequest",
        mr_id,
        "assigned",
        &assignees.iter().map(|u| u.id).collect::<Vec<_>>(),
        &title,
        None,
    )
    .await?;
    super::add_todos(
        &app,
        ctx.id(),
        user.id,
        "MergeRequest",
        mr_id,
        "review_requested",
        &reviewers.iter().map(|u| u.id).collect::<Vec<_>>(),
        &title,
        None,
    )
    .await?;
    super::mention_todos(
        &app,
        &ctx.project,
        user.id,
        "MergeRequest",
        mr_id,
        "",
        &description,
        None,
    )
    .await?;
    crate::webhooks::merge_request_event(&app, &ctx.project, mr_id, Some(&user), "open").await?;
    let mr = load(&app, &ctx, iid).await?;
    mr_pipeline(&app, &ctx.project, &mr, &user).await?;
    // Approvers a rule requires get an `approval_required` todo (E1.13).
    let rules = match super::approvals::rules_for(&app, &ctx.project, &mr).await {
        // The merge request is stored already: this blocks its merge, not its creation.
        Err(e) if e.status.is_client_error() => vec![],
        r => r?,
    };
    for r in rules {
        if r.required > 0 && r.rule_type != "any_approver" {
            let ids: Vec<i64> = r
                .eligible
                .iter()
                .map(|(u, _)| u.id)
                .filter(|u| *u != user.id)
                .collect();
            super::add_todos(
                &app,
                ctx.id(),
                user.id,
                "MergeRequest",
                mr_id,
                "approval_required",
                &ids,
                &title,
                None,
            )
            .await?;
        }
    }
    if !cmds.is_empty() {
        super::quick::apply(&app, &auth, &ctx, "MergeRequest", iid, &cmds, None).await?;
    }
    Ok(created(mr_json(&app, &ctx, iid, true).await?))
}

async fn update(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    check_unsupported(&p, &ctx, false)?;
    let user = ctx.user()?.clone();
    let mr = load(&app, &ctx, iid).await?;
    if ctx.access < DEVELOPER && mr.author_id != user.id {
        return Err(ApiError::forbidden());
    }
    let mut title = match p.text("title") {
        Some(t) => t,
        None if p.has("title") => return Err(ApiError::param("title is empty")),
        None => mr.title.clone(),
    };
    let mut draft = mr.draft;
    if p.has("title") {
        let (t, d) = draft_title(&title);
        title = t;
        draft = d;
    }
    if let Some(d) = p.bool("draft")? {
        draft = d;
        title = if d {
            draft_title(&format!("Draft: {}", undraft(&title))).0
        } else {
            undraft(&title)
        };
    }
    let (description, cmds) = match p.str("description") {
        Some(d) => {
            let (text, cmds) = super::quick::extract(&d, "MergeRequest", &ctx, mr.author_id);
            // In somebody else's description the commands go away without running.
            (
                text,
                if user.id == mr.author_id {
                    cmds
                } else {
                    vec![]
                },
            )
        }
        None => (mr.description.clone(), vec![]),
    };
    let mut target = mr.target_branch.clone();
    if let Some(t) = p.text("target_branch")
        && t != mr.target_branch
    {
        branch_head(&app, ctx.id(), &t)
            .await?
            .ok_or_else(|| ApiError::validation("target_branch", "is invalid"))?;
        if t == mr.source_branch {
            return Err(ApiError::validation(
                "validate_branches",
                "You can't use same project/branch for source and target",
            ));
        }
        target = t;
    }
    let mut milestone = mr.milestone_id;
    if ctx.access >= REPORTER && p.has("milestone_id") {
        milestone = p.i64("milestone_id")?.filter(|m| *m != 0);
        if let Some(m) = milestone {
            super::issues::check_milestone(&app, &ctx, m).await?;
        }
    }
    let assignees = if p.has("assignee_ids") || p.has("assignee_id") {
        let mut ids = p.ids("assignee_ids")?.unwrap_or_default();
        if let Some(a) = p.i64("assignee_id")?.filter(|a| *a != 0) {
            ids = vec![a];
        }
        Some(valid_assignees(&app, &ctx, &ids).await?)
    } else {
        None
    };
    let reviewers = if p.has("reviewer_ids") {
        Some(valid_assignees(&app, &ctx, &p.ids("reviewer_ids")?.unwrap_or_default()).await?)
    } else {
        None
    };
    let squash = match ctx.project.squash_option.as_str() {
        "always" => true,
        "never" => false,
        _ => p.bool("squash")?.unwrap_or(mr.squash),
    };
    let remove_source = if p.has("remove_source_branch") {
        p.bool("remove_source_branch")?
    } else {
        mr.should_remove_source_branch
    };
    let locked = if ctx.access >= DEVELOPER {
        p.bool("discussion_locked")?.unwrap_or(mr.discussion_locked)
    } else {
        mr.discussion_locked
    };
    if !matches!(
        p.str("state_event").as_deref(),
        None | Some("close" | "reopen")
    ) {
        return Err(ApiError::param("state_event does not have a valid value"));
    }
    // Reopening fetches the fork's branch, and so does every later push to it.
    if p.str("state_event").as_deref() == Some("reopen")
        && mr.state == "closed"
        && source_project_id(&mr) != ctx.id()
    {
        let fork = crate::events::load_project(&app, source_project_id(&mr))
            .await?
            .ok_or_else(|| ApiError::bad_request("The source project no longer exists"))?;
        perm::ctx_for(&app, &auth, fork)
            .await
            .and_then(|c| c.require_code())
            .map_err(|_| ApiError::forbidden_msg("You cannot read the source project"))?;
    }
    // The author may withdraw the write access to the fork.
    let withdrawn = mr.author_id == user.id
        && (p.bool("allow_collaboration")? == Some(false)
            || p.bool("allow_maintainer_to_push")? == Some(false));
    let mut tx = app.db.begin().await?;
    if draft != mr.draft {
        system_note_tx(
            &mut tx,
            ctx.id(),
            "MergeRequest",
            mr.id,
            user.id,
            if draft {
                "marked this merge request as **draft**"
            } else {
                "marked this merge request as **ready**"
            },
        )
        .await?;
    } else if title != mr.title {
        system_note_tx(
            &mut tx,
            ctx.id(),
            "MergeRequest",
            mr.id,
            user.id,
            &format!("changed title from **{}** to **{}**", mr.title, title),
        )
        .await?;
    }
    if description != mr.description {
        let note = system_note_tx(
            &mut tx,
            ctx.id(),
            "MergeRequest",
            mr.id,
            user.id,
            "changed the description",
        )
        .await?;
        super::issuable::save_version(
            &mut tx,
            ctx.id(),
            "MergeRequest",
            mr.id,
            user.id,
            &mr.description,
            note,
        )
        .await?;
    }
    if target != mr.target_branch {
        system_note_tx(
            &mut tx,
            ctx.id(),
            "MergeRequest",
            mr.id,
            user.id,
            &format!(
                "changed target branch from `{}` to `{target}`",
                mr.target_branch
            ),
        )
        .await?;
    }
    if milestone != mr.milestone_id {
        milestone_note(&mut tx, &app, &ctx, "MergeRequest", mr.id, milestone, &user).await?;
    }
    if locked != mr.discussion_locked {
        let body = super::issues::lock_note(locked, "merge request");
        system_note_tx(&mut tx, ctx.id(), "MergeRequest", mr.id, user.id, body).await?;
    }
    let mut fresh = vec![];
    for (users, table, kind) in [
        (&assignees, "mr_assignees", "assignee"),
        (&reviewers, "mr_reviewers", "reviewer"),
    ] {
        if let Some(users) = users
            && let Some(f) = set_assignees(
                &mut tx,
                &app,
                &ctx,
                table,
                "merge_request_id",
                "MergeRequest",
                mr.id,
                users,
                &user,
                kind,
            )
            .await?
        {
            fresh.push((f, kind));
        }
    }
    if ctx.access >= REPORTER {
        let current: Vec<i64> =
            sqlx::query_scalar("SELECT label_id FROM mr_labels WHERE merge_request_id = ?")
                .bind(mr.id)
                .fetch_all(&mut *tx)
                .await?;
        if let Some(set) = label_update(&mut tx, &ctx, &p, current).await? {
            set_labels(
                &mut tx,
                &ctx,
                "mr_labels",
                "merge_request_id",
                "MergeRequest",
                mr.id,
                &set,
                &user,
            )
            .await?;
        }
    }
    let now = db::now();
    sqlx::query(
        "UPDATE merge_requests SET title = ?, description = ?, draft = ?, target_branch = ?, milestone_id = ?, squash = ?, \
         should_remove_source_branch = ?, discussion_locked = ?, allow_collaboration = allow_collaboration AND NOT ?, merge_status_key = CASE WHEN ? != target_branch THEN NULL ELSE merge_status_key END, updated_at = ? WHERE id = ?",
    )
    .bind(&title)
    .bind(&description)
    .bind(draft)
    .bind(&target)
    .bind(milestone)
    .bind(squash)
    .bind(remove_source)
    .bind(locked)
    .bind(withdrawn)
    .bind(&target)
    .bind(&now)
    .bind(mr.id)
    .execute(&mut *tx)
    .await?;
    // Whoever approved saw the changes against the old target.
    if target != mr.target_branch && ctx.project.reset_approvals_on_push {
        sqlx::query("DELETE FROM approvals WHERE merge_request_id = ?")
            .bind(mr.id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE mr_reviewers SET state = 'unreviewed' WHERE merge_request_id = ? AND state = 'approved'")
            .bind(mr.id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    // Whoever set the auto-merge agreed to merge into the old target.
    if target != mr.target_branch {
        cancel_auto_merge(
            &app,
            &ctx.project,
            mr.id,
            Some(&user),
            "the target branch was changed",
        )
        .await?;
    }
    super::resolve_todos(&app, user.id, "MergeRequest", mr.id).await?;
    for (f, kind) in &fresh {
        super::issues::assignee_todos(&app, &ctx, "MergeRequest", mr.id, f, &user, kind).await?;
    }
    if description != mr.description {
        super::mention_todos(
            &app,
            &ctx.project,
            user.id,
            "MergeRequest",
            mr.id,
            &mr.description,
            &description,
            None,
        )
        .await?;
    }
    let mut action = "update";
    match p.str("state_event").as_deref() {
        Some("close") if mr.state == "opened" => {
            sqlx::query("UPDATE merge_requests SET state = 'closed', closed_at = ?, closed_by_id = ?, updated_at = ? WHERE id = ?")
                .bind(&now)
                .bind(user.id)
                .bind(&now)
                .bind(mr.id)
                .execute(&app.db)
                .await?;
            system_note(&app, ctx.id(), "MergeRequest", mr.id, user.id, "closed").await?;
            cancel_auto_merge(
                &app,
                &ctx.project,
                mr.id,
                Some(&user),
                "the merge request was closed",
            )
            .await?;
            action = "close";
        }
        Some("reopen") if mr.state == "closed" => {
            let head = source_head(&app, &mr).await?.ok_or_else(|| {
                ApiError::bad_request("Cannot reopen: the source branch does not exist")
            })?;
            // Pushes to a closed merge request leave its head and approvals alone: they move here.
            if Some(head.to_string()) != mr.head_sha {
                move_head(&app, &ctx.project, mr.id, &head.to_string()).await?;
            }
            sqlx::query("UPDATE merge_requests SET state = 'opened', closed_at = NULL, closed_by_id = NULL, merge_status_key = NULL, updated_at = ? WHERE id = ?")
                .bind(&now)
                .bind(mr.id)
                .execute(&app.db)
                .await?;
            if source_project_id(&mr) != ctx.id() {
                sync_fork_head(
                    &app,
                    ctx.id(),
                    source_project_id(&mr),
                    &mr.source_branch,
                    iid,
                )
                .await?;
            } else {
                cmd::update_ref(
                    &app,
                    &app.cfg.repo_path(ctx.id()),
                    &format!("refs/merge-requests/{iid}/head"),
                    &head.to_string(),
                    None,
                )
                .await?;
            }
            system_note(&app, ctx.id(), "MergeRequest", mr.id, user.id, "reopened").await?;
            action = "reopen";
        }
        Some("close" | "reopen") | None => {}
        Some(_) => return Err(ApiError::param("state_event does not have a valid value")),
    }
    crate::webhooks::merge_request_event(&app, &ctx.project, mr.id, Some(&user), action).await?;
    if !cmds.is_empty() {
        super::quick::apply(&app, &auth, &ctx, "MergeRequest", iid, &cmds, None).await?;
    }
    Ok(Json(mr_json(&app, &ctx, iid, true).await?))
}

async fn remove(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(OWNER)?;
    let mr = load(&app, &ctx, iid).await?;
    sqlx::query("DELETE FROM notes WHERE noteable_type = 'MergeRequest' AND noteable_id = ?")
        .bind(mr.id)
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM discussions WHERE noteable_type = 'MergeRequest' AND noteable_id = ?")
        .bind(mr.id)
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM todos WHERE target_type = 'MergeRequest' AND target_id = ?")
        .bind(mr.id)
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM merge_requests WHERE id = ?")
        .bind(mr.id)
        .execute(&app.db)
        .await?;
    cmd::update_ref(
        &app,
        &app.cfg.repo_path(ctx.id()),
        &format!("refs/merge-requests/{iid}/head"),
        ZERO_SHA,
        None,
    )
    .await?;
    Ok(no_content())
}

async fn mr_commits(app: &App, ctx: &ProjectCtx, mr: &MrRow) -> ApiResult<Vec<repo::CommitInfo>> {
    let Some((base, _, head)) = refs_of(app, ctx.id(), mr).await? else {
        return Ok(vec![]);
    };
    let (b, h) = (oid(&base)?, oid(&head)?);
    app.repos
        .with(app.cfg.repo_path(ctx.id()), move |r| {
            repo::commits_between(r, Some(b), h, 1000)
        })
        .await
}

async fn commits(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    let page = p.page()?;
    let mr = load(&app, &ctx, iid).await?;
    let list = mr_commits(&app, &ctx, &mr).await?;
    let total = list.len() as i64;
    let mut items: Vec<Value> = list
        .iter()
        .skip(page.offset() as usize)
        .take(page.limit() as usize)
        .map(|c| entities::commit(&app, &ctx.project, c))
        .collect();
    entities::attach_commit_users(&app, &mut items).await?;
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

async fn diffs(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    let page = p.page()?;
    let mr = load(&app, &ctx, iid).await?;
    let (files, overflow) = match refs_of(&app, ctx.id(), &mr).await? {
        Some((b, _, h)) => diff(&app, ctx.id(), Some(oid(&b)?), oid(&h)?).await?,
        None => (vec![], false),
    };
    let total = files.len() as i64;
    let items = files
        .iter()
        .skip(page.offset() as usize)
        .take(page.limit() as usize)
        .map(|f| {
            json!({"diff": f.diff, "collapsed": f.collapsed, "too_large": f.too_large, "new_path": f.new_path, "old_path": f.old_path,
                "a_mode": f.a_mode, "b_mode": f.b_mode, "new_file": f.new_file, "renamed_file": f.renamed_file,
                "deleted_file": f.deleted_file, "generated_file": false})
        })
        .collect();
    let mut r = paginated(&app.cfg.external_url, &p, page, items, Some(total));
    super::repository::mark_overflow(&mut r, overflow);
    Ok(r)
}

async fn pipelines(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    let page = p.page()?;
    let mr = load(&app, &ctx, iid).await?;
    let shas: Vec<String> = mr_commits(&app, &ctx, &mr)
        .await?
        .into_iter()
        .map(|c| c.id)
        .collect();
    let rows: Vec<crate::ci::pipeline::PipelineRow> = if shas.is_empty() {
        vec![]
    } else {
        let list = shas
            .iter()
            .map(|s| format!("'{s}'"))
            .collect::<Vec<_>>()
            .join(",");
        // Branch pipelines of the source and MR pipelines (`refs/merge-requests/<iid>/head`, or the
        // fork's branch for MRs from forks).
        sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
            "SELECT * FROM pipelines WHERE project_id IN (?1, ?2) AND ref IN (?3, ?4) AND sha IN ({list}) AND parent_pipeline_id IS NULL ORDER BY id DESC"
        )))
        .bind(ctx.id())
        .bind(source_project_id(&mr))
        .bind(&mr.source_branch)
        .bind(format!("refs/merge-requests/{}/head", mr.iid))
        .fetch_all(&app.db)
        .await?
    };
    let total = rows.len() as i64;
    let items = rows
        .iter()
        .skip(page.offset() as usize)
        .take(page.limit() as usize)
        .map(|pl| crate::ci::pipeline::pipeline_basic(&app, &ctx.project, pl))
        .collect();
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

async fn approvals_json(app: &App, ctx: &ProjectCtx, mr: &MrRow) -> ApiResult<Value> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT user_id, created_at FROM approvals WHERE merge_request_id = ? ORDER BY created_at",
    )
    .bind(mr.id)
    .fetch_all(&app.db)
    .await?;
    let users = entities::users_by_ids(app, &rows.iter().map(|r| r.0).collect::<Vec<_>>()).await?;
    let rules = super::approvals::rules_for(app, &ctx.project, mr).await?;
    let required: i64 = rules.iter().map(|r| r.required).sum();
    let left: i64 = rules
        .iter()
        .map(|r| (r.required - r.approved_by.len() as i64).max(0))
        .sum();
    let me = ctx.user.as_ref().map(|u| u.id);
    let (_, merge_status, _) = detailed_status(app, &ctx.project, mr, false).await?;
    let author_blocked = me == Some(mr.author_id) && !ctx.project.merge_requests_author_approval;
    Ok(json!({
        "id": mr.id, "iid": mr.iid, "project_id": ctx.id(), "title": mr.title, "description": mr.description, "state": mr.state,
        "created_at": mr.created_at, "updated_at": mr.updated_at, "merge_status": merge_status,
        "approved": rules.iter().all(|r| r.approved()), "approvals_required": required, "approvals_left": left,
        "require_password_to_approve": false,
        "approved_by": rows.iter().filter_map(|(u, at)| users.get(u).map(|x| json!({"user": entities::user_basic(app, x), "approved_at": at}))).collect::<Vec<_>>(),
        "suggested_approvers": [], "approvers": [], "approver_groups": [],
        "user_has_approved": me.is_some_and(|m| rows.iter().any(|r| r.0 == m)),
        "user_can_approve": me.is_some() && ctx.access >= DEVELOPER && mr.state == "opened" && !author_blocked
            && !me.is_some_and(|m| rows.iter().any(|r| r.0 == m)),
        "approval_rules_left": rules.iter().filter(|r| !r.approved()).map(|r| json!({"id": r.id, "name": r.name, "rule_type": r.rule_type})).collect::<Vec<_>>(),
        "has_approval_rules": !rules.is_empty(), "merge_request_approvers_available": true,
        "multiple_approval_rules_available": true, "invalid_approvers_rules": [],
    }))
}

async fn approvals(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    let mr = load(&app, &ctx, iid).await?;
    Ok(Json(approvals_json(&app, &ctx, &mr).await?))
}

async fn approve(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let user = ctx.user()?.clone();
    let mr = load(&app, &ctx, iid).await?;
    if mr.state != "opened" {
        return Err(ApiError::unauthorized());
    }
    if p.has("approval_password") {
        return Err(ApiError::bad_request(
            "approval_password is not supported (the server never sees passwords)",
        ));
    }
    if let Some(sha) = p.text("sha")
        && Some(&sha) != mr.head_sha.as_ref()
    {
        return Err(ApiError::conflict(
            "SHA does not match HEAD of source branch",
        ));
    }
    // The author may not approve their own MR unless the project allows it (E3.4).
    if mr.author_id == user.id && !ctx.project.merge_requests_author_approval {
        return Err(ApiError::unauthorized());
    }
    let res = sqlx::query(
        "INSERT OR IGNORE INTO approvals (merge_request_id, user_id, created_at) VALUES (?,?,?)",
    )
    .bind(mr.id)
    .bind(user.id)
    .bind(db::now())
    .execute(&app.db)
    .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::unauthorized());
    }
    system_note(
        &app,
        ctx.id(),
        "MergeRequest",
        mr.id,
        user.id,
        "approved this merge request",
    )
    .await?;
    sqlx::query(
        "UPDATE mr_reviewers SET state = 'approved' WHERE merge_request_id = ? AND user_id = ?",
    )
    .bind(mr.id)
    .bind(user.id)
    .execute(&app.db)
    .await?;
    super::resolve_todos(&app, user.id, "MergeRequest", mr.id).await?;
    crate::webhooks::merge_request_event(&app, &ctx.project, mr.id, Some(&user), "approved")
        .await?;
    Ok(created(approvals_json(&app, &ctx, &mr).await?))
}

async fn unapprove(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let user = ctx.user()?.clone();
    let mr = load(&app, &ctx, iid).await?;
    let res = sqlx::query("DELETE FROM approvals WHERE merge_request_id = ? AND user_id = ?")
        .bind(mr.id)
        .bind(user.id)
        .execute(&app.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("Approval"));
    }
    system_note(
        &app,
        ctx.id(),
        "MergeRequest",
        mr.id,
        user.id,
        "unapproved this merge request",
    )
    .await?;
    sqlx::query("UPDATE mr_reviewers SET state = 'unreviewed' WHERE merge_request_id = ? AND user_id = ? AND state = 'approved'")
        .bind(mr.id)
        .bind(user.id)
        .execute(&app.db)
        .await?;
    crate::webhooks::merge_request_event(&app, &ctx.project, mr.id, Some(&user), "unapproved")
        .await?;
    Ok(created(approvals_json(&app, &ctx, &mr).await?))
}

/// Moves an MR to a new head. Its approvals end in the same transaction (unless the project keeps
/// them), so that none counts for commits nobody approved.
pub async fn move_head(app: &App, project: &Project, mr_id: i64, head: &str) -> ApiResult<()> {
    let mut tx = app.db.begin().await?;
    sqlx::query("UPDATE merge_requests SET head_sha = ?, updated_at = ?, merge_status_key = NULL WHERE id = ?")
        .bind(head)
        .bind(db::now())
        .bind(mr_id)
        .execute(&mut *tx)
        .await?;
    if project.reset_approvals_on_push {
        sqlx::query("DELETE FROM approvals WHERE merge_request_id = ?")
            .bind(mr_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE mr_reviewers SET state = 'unreviewed' WHERE merge_request_id = ? AND state = 'approved'")
            .bind(mr_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// May the current user merge into `target` (protected branch merge level or Developer)?
pub(super) async fn can_merge_target(app: &App, ctx: &ProjectCtx, target: &str) -> ApiResult<bool> {
    let rules = crate::git::hooks::protected_branches(app, ctx.id()).await?;
    Ok(match crate::git::hooks::matching_rule(&rules, target) {
        Some(r) => r.merge_access_level > 0 && ctx.access >= r.merge_access_level,
        None => ctx.access >= DEVELOPER,
    })
}

fn not_allowed(msg: &str) -> ApiError {
    ApiError::method_not_allowed(msg.to_string())
}

async fn merge(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    merge_mr(&app, &auth, &id, iid, &p).await
}

/// The target branch a merge was agreed on, set by the auto-merge and by the MCP tool (which checks
/// it against the token's patterns): the merge is refused if the target changed since.
pub const AGREED_TARGET: &str = "__target_branch";

/// The projects of the limited MCP token that set the auto-merge.
const PERIMETER: &str = "__mcp_projects";

/// `PUT MR/merge`, also run by the auto-merge job as the user who set it.
pub async fn merge_mr(
    app: &App,
    auth: &Auth,
    id: &str,
    iid: i64,
    p: &Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(app, auth, id).await?;
    ctx.require_code()?;
    let user = ctx.user()?.clone();
    let auto = p.flag("merge_when_pipeline_succeeds")? || p.flag("auto_merge")?;
    let mut mr = load(app, &ctx, iid).await?;
    if p.str(AGREED_TARGET).is_some_and(|t| t != mr.target_branch) {
        return Err(ApiError::conflict("The target branch was changed"));
    }
    // Auto-merge: while the head pipeline runs, remember who asked and with which options (E3.4).
    if auto
        && mr.state == "opened"
        && can_merge_target(app, &ctx, &mr.target_branch).await?
        && latest_pipeline(app, ctx.id(), &mr)
            .await?
            .is_some_and(|pl| crate::ci::pipeline::ACTIVE.contains(&pl.status.as_str()))
    {
        if p.text("sha")
            .is_some_and(|s| Some(&s) != mr.head_sha.as_ref())
        {
            return Err(ApiError::conflict(
                "SHA does not match HEAD of source branch",
            ));
        }
        let mut opts = p.map.clone();
        opts.remove("merge_when_pipeline_succeeds");
        opts.remove("auto_merge");
        if let Some(h) = &mr.head_sha {
            opts.insert("sha".into(), json!(h));
        }
        opts.insert(AGREED_TARGET.into(), json!(mr.target_branch));
        opts.remove(PERIMETER);
        if let Some(ids) = crate::mcp::perimeter() {
            opts.insert(PERIMETER.into(), json!(ids));
        }
        sqlx::query("UPDATE merge_requests SET merge_when_pipeline_succeeds = 1, merge_user_id = ?, merge_params = ?, updated_at = ? WHERE id = ?")
            .bind(user.id)
            .bind(Value::Object(opts).to_string())
            .bind(db::now())
            .bind(mr.id)
            .execute(&app.db)
            .await?;
        system_note(
            app,
            ctx.id(),
            "MergeRequest",
            mr.id,
            user.id,
            "enabled an automatic merge when the pipeline for this merge request succeeds",
        )
        .await?;
        return Ok(Json(mr_json(app, &ctx, iid, true).await?));
    }
    if !can_merge_target(app, &ctx, &mr.target_branch).await? {
        return Err(ApiError::unauthorized());
    }
    if mr.state != "opened" {
        return Err(not_allowed("405 Method Not Allowed"));
    }
    // The MR head follows the source branch; refresh it in case a push is still being processed.
    if let Some(h) = source_head(app, &mr).await?
        && Some(h.to_string()) != mr.head_sha
    {
        if source_project_id(&mr) != ctx.id() {
            sync_fork_head(
                app,
                ctx.id(),
                source_project_id(&mr),
                &mr.source_branch,
                mr.iid,
            )
            .await?;
        }
        move_head(app, &ctx.project, mr.id, &h.to_string()).await?;
        mr.head_sha = Some(h.to_string());
        mr.merge_status_key = None;
    }
    if let Some(sha) = p.text("sha")
        && Some(&sha) != mr.head_sha.as_ref()
    {
        return Err(ApiError::conflict(
            "SHA does not match HEAD of source branch",
        ));
    }
    let (status, _, _) = detailed_status(app, &ctx.project, &mr, true).await?;
    match status {
        "mergeable" => {}
        "conflict" => {
            return Err(ApiError::new(
                StatusCode::NOT_ACCEPTABLE,
                "Branch cannot be merged",
            ));
        }
        "need_rebase" => {
            return Err(ApiError::new(
                StatusCode::NOT_ACCEPTABLE,
                "Fast-forward merge is not possible. Rebase the source branch onto the target branch.",
            ));
        }
        other => {
            return Err(not_allowed(&format!(
                "405 Method Not Allowed - merge request is not mergeable ({other})"
            )));
        }
    }
    let squash = match ctx.project.squash_option.as_str() {
        "always" => true,
        "never" => false,
        _ => p.bool("squash")?.unwrap_or(mr.squash),
    };
    let dir = app.cfg.repo_path(ctx.id());
    let head = mr
        .head_sha
        .clone()
        .ok_or_else(|| not_allowed("405 Method Not Allowed"))?;
    let target = branch_head(app, ctx.id(), &mr.target_branch)
        .await?
        .ok_or_else(|| not_allowed("405 Method Not Allowed"))?
        .to_string();
    let (h, t) = (oid(&head)?, oid(&target)?);
    let base = app
        .repos
        .with(dir.clone(), move |r| repo::merge_base(r, t, h))
        .await?
        .map(|b| b.to_string())
        .unwrap_or(target.clone());
    let env = cmd::identity_env(&user.name, &cmd::user_email(app, &user).await);
    let source_tree = commit_info(app, ctx.id(), h).await?.tree;
    let squash_msg = p
        .str("squash_commit_message")
        .unwrap_or_else(|| undraft(&mr.title));
    let mut squash_sha = None;
    let new_target = if ctx.project.merge_method == "ff" {
        if squash {
            let s = cmd::run_ok(
                app,
                &dir,
                &[
                    "commit-tree",
                    &source_tree,
                    "-p",
                    &target,
                    "-m",
                    &squash_msg,
                ],
                None,
                &env,
            )
            .await?
            .text();
            squash_sha = Some(s.clone());
            s
        } else {
            head.clone()
        }
    } else {
        let tip = if squash {
            let s = cmd::run_ok(
                app,
                &dir,
                &["commit-tree", &source_tree, "-p", &base, "-m", &squash_msg],
                None,
                &env,
            )
            .await?
            .text();
            squash_sha = Some(s.clone());
            s
        } else {
            head.clone()
        };
        let out = cmd::run(
            app,
            &dir,
            &["merge-tree", "--write-tree", "--no-messages", &target, &tip],
            None,
            &[],
        )
        .await?;
        if out.status != 0 {
            return Err(ApiError::new(
                StatusCode::NOT_ACCEPTABLE,
                "Branch cannot be merged",
            ));
        }
        let tree = out.text().lines().next().unwrap_or("").to_string();
        let default_msg = format!(
            "Merge branch '{}' into '{}'\n\n{}\n\nSee merge request {}!{}",
            mr.source_branch,
            mr.target_branch,
            undraft(&mr.title),
            ctx.project.full_path(),
            mr.iid
        );
        let msg = p.str("merge_commit_message").unwrap_or(default_msg);
        cmd::run_ok(
            app,
            &dir,
            &["commit-tree", &tree, "-p", &target, "-p", &tip, "-m", &msg],
            None,
            &env,
        )
        .await?
        .text()
    };
    let refname = format!("refs/heads/{}", mr.target_branch);
    if !cmd::update_ref(app, &dir, &refname, &new_target, Some(&target)).await? {
        sqlx::query("UPDATE merge_requests SET merge_error = ? WHERE id = ?")
            .bind("The target branch changed during the merge, try again")
            .bind(mr.id)
            .execute(&app.db)
            .await?;
        return Err(ApiError::conflict(
            "The target branch changed during the merge, try again",
        ));
    }
    let now = db::now();
    sqlx::query(
        "UPDATE merge_requests SET state = 'merged', merged_at = ?, merged_by_id = ?, merge_commit_sha = ?, squash_commit_sha = ?, squash = ?, \
         merge_base_sha = ?, merged_target_sha = ?, merge_error = NULL, updated_at = ? WHERE id = ?",
    )
    .bind(&now)
    .bind(user.id)
    .bind(if ctx.project.merge_method == "ff" { None } else { Some(new_target.clone()) })
    .bind(&squash_sha)
    .bind(squash)
    .bind(&base)
    .bind(&target)
    .bind(&now)
    .bind(mr.id)
    .execute(&app.db)
    .await?;
    system_note(app, ctx.id(), "MergeRequest", mr.id, user.id, "merged").await?;
    super::resolve_todos(app, user.id, "MergeRequest", mr.id).await?;
    sqlx::query("UPDATE todos SET state = 'done', updated_at = ? WHERE target_type = 'MergeRequest' AND target_id = ? AND state = 'pending'")
        .bind(&now)
        .bind(mr.id)
        .execute(&app.db)
        .await?;
    // `Closes #N` in the description closes issues when merging into the default branch.
    if ctx.project.default_branch.as_deref() == Some(mr.target_branch.as_str()) {
        for n in crate::markdown::closing_issue_refs(&mr.description) {
            let issue: Option<i64> =
                sqlx::query_scalar("SELECT id FROM issues WHERE project_id = ? AND iid = ?")
                    .bind(ctx.id())
                    .bind(n)
                    .fetch_optional(&app.db)
                    .await?;
            if let Some(issue_id) = issue {
                super::issues::close_issue(
                    app,
                    &ctx.project,
                    issue_id,
                    &user,
                    Some(format!("merge request !{}", mr.iid)),
                )
                .await?;
            }
        }
    }
    let mut updates = vec![RefUpdate {
        old: target.clone(),
        new: new_target.clone(),
        refname,
        force: false,
    }];
    let remove_source = p
        .bool("should_remove_source_branch")?
        .or(mr.should_remove_source_branch)
        .unwrap_or(ctx.project.remove_source_branch_after_merge)
        || mr.force_remove_source_branch;
    if remove_source
        && source_project_id(&mr) == ctx.id()
        && ctx.project.default_branch.as_deref() != Some(mr.source_branch.as_str())
    {
        let rules = crate::git::hooks::protected_branches(app, ctx.id()).await?;
        if crate::git::hooks::matching_rule(&rules, &mr.source_branch).is_none()
            && ctx.access >= DEVELOPER
        {
            let src = format!("refs/heads/{}", mr.source_branch);
            if cmd::update_ref(app, &dir, &src, ZERO_SHA, Some(&head)).await? {
                updates.push(RefUpdate {
                    old: head.clone(),
                    new: ZERO_SHA.into(),
                    refname: src,
                    force: false,
                });
            }
        }
    }
    sqlx::query("UPDATE merge_requests SET merge_when_pipeline_succeeds = 0 WHERE id = ?")
        .bind(mr.id)
        .execute(&app.db)
        .await?;
    crate::webhooks::merge_request_event(app, &ctx.project, mr.id, Some(&user), "merge").await?;
    crate::events::on_push(app, ctx.id(), Some(user.id), updates).await?;
    Ok(Json(mr_json(app, &ctx, iid, true).await?))
}

/// Turns off a pending auto-merge, with a system note saying why.
pub async fn cancel_auto_merge(
    app: &App,
    project: &Project,
    mr_id: i64,
    user: Option<&User>,
    reason: &str,
) -> ApiResult<()> {
    let row: Option<Option<i64>> = sqlx::query_scalar("SELECT merge_user_id FROM merge_requests WHERE id = ? AND merge_when_pipeline_succeeds = 1")
        .bind(mr_id)
        .fetch_optional(&app.db)
        .await?;
    let Some(merge_user) = row else { return Ok(()) };
    sqlx::query("UPDATE merge_requests SET merge_when_pipeline_succeeds = 0, merge_user_id = NULL, merge_params = NULL WHERE id = ?")
        .bind(mr_id)
        .execute(&app.db)
        .await?;
    if let Some(author) = user.map(|u| u.id).or(merge_user) {
        system_note(
            app,
            project.id,
            "MergeRequest",
            mr_id,
            author,
            &format!("aborted the automatic merge because {reason}"),
        )
        .await?;
    }
    Ok(())
}

/// A successful pipeline at the head of MRs with auto-merge: queue their merge (a job, so the
/// merge runs as the user who set it, outside the pipeline update).
pub async fn pipeline_succeeded(app: &App, pl: &crate::ci::pipeline::PipelineRow) -> ApiResult<()> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM merge_requests WHERE project_id = ? AND state = 'opened' AND merge_when_pipeline_succeeds = 1 AND head_sha = ?",
    )
    .bind(pl.project_id)
    .bind(&pl.sha)
    .fetch_all(&app.db)
    .await?;
    for id in ids {
        crate::queue::enqueue(app, "auto_merge", json!({"mr_id": id}), 0).await?;
    }
    Ok(())
}

/// The `auto_merge` job: merges with the stored options, rechecking permissions and conditions.
pub async fn auto_merge_job(app: &App, payload: &Value) -> Result<(), String> {
    let mr_id = payload["mr_id"].as_i64().unwrap_or(0);
    let mr: Option<MrRow> = sqlx::query_as("SELECT * FROM merge_requests WHERE id = ? AND merge_when_pipeline_succeeds = 1 AND state = 'opened'")
        .bind(mr_id)
        .fetch_optional(&app.db)
        .await
        .map_err(|e| e.to_string())?;
    let Some(mr) = mr else { return Ok(()) };
    let head = latest_pipeline(app, mr.project_id, &mr)
        .await
        .map_err(|e| format!("{:?}", e.body))?;
    if head.is_none_or(|pl| pl.status != "success") {
        return Ok(()); // the head's own pipeline queues it again
    }
    let project = crate::events::load_project(app, mr.project_id)
        .await
        .map_err(|e| format!("{:?}", e.body))?
        .ok_or("project gone")?;
    let user = match mr.merge_user_id {
        Some(u) => crate::auth::user_by_id(app, u)
            .await
            .map_err(|e| format!("{:?}", e.body))?,
        None => None,
    };
    let Some(user) = user.filter(|u| u.active()) else {
        return cancel_auto_merge(
            app,
            &project,
            mr.id,
            None,
            "the user who set it is no longer active",
        )
        .await
        .map_err(|e| format!("{:?}", e.body));
    };
    let opts: serde_json::Map<String, Value> = mr
        .merge_params
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let perimeter = opts
        .get(PERIMETER)
        .and_then(|p| crate::mcp::stored_perimeter(Some(&p.to_string())));
    let auth = Auth {
        user: Some(user.clone()),
        via: crate::mcp::via(perimeter.clone()),
    };
    if let Err(e) = crate::mcp::within(
        perimeter,
        merge_mr(
            app,
            &auth,
            &mr.project_id.to_string(),
            mr.iid,
            &Params::from_map(opts),
        ),
    )
    .await
    {
        let why = e.body["message"]
            .as_str()
            .or(e.body["error"].as_str())
            .unwrap_or("the merge failed")
            .to_string();
        cancel_auto_merge(
            app,
            &project,
            mr.id,
            Some(&user),
            &format!("it could not merge: {why}"),
        )
        .await
        .map_err(|e| format!("{:?}", e.body))?;
    }
    Ok(())
}

/// MR pipeline (source `merge_request_event` on `refs/merge-requests/<iid>/head`), created only
/// if some job accepts it in its `rules` (E3.4).
pub async fn mr_pipeline(
    app: &App,
    project: &Project,
    mr: &MrRow,
    user: &User,
) -> ApiResult<Option<i64>> {
    let Some(head) = mr.head_sha.clone() else {
        return Ok(None);
    };
    let base = match refs_of(app, project.id, mr).await? {
        Some((b, _, _)) => b,
        None => String::new(),
    };
    let vars = [
        ("CI_MERGE_REQUEST_IID", mr.iid.to_string()),
        (
            "CI_MERGE_REQUEST_SOURCE_BRANCH_NAME",
            mr.source_branch.clone(),
        ),
        (
            "CI_MERGE_REQUEST_TARGET_BRANCH_NAME",
            mr.target_branch.clone(),
        ),
        ("CI_MERGE_REQUEST_TITLE", mr.title.clone()),
        ("CI_MERGE_REQUEST_PROJECT_ID", project.id.to_string()),
        ("CI_MERGE_REQUEST_DIFF_BASE_SHA", base),
        ("CI_COMMIT_REF_NAME", mr.source_branch.clone()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v, "env_var".to_string()))
    .collect();
    if source_project_id(mr) != project.id {
        // MRs from forks run their pipelines in the fork (E4.3), on the source branch.
        let Some(fork) = crate::events::load_project(app, source_project_id(mr)).await? else {
            return Ok(None);
        };
        // As for any pipeline there, the branch may be protected.
        let access = if user.is_admin {
            OWNER
        } else {
            perm::member_level(app, &fork, user.id).await?.unwrap_or(0)
        };
        if !crate::ci::pipeline::can_run(app, fork.id, &mr.source_branch, false, access).await? {
            return Ok(None);
        }
        return crate::ci::pipeline::create(
            app,
            &fork,
            &mr.source_branch,
            false,
            &head,
            "",
            "merge_request_event",
            Some(user),
            vars,
        )
        .await;
    }
    crate::ci::pipeline::create(
        app,
        project,
        &format!("refs/merge-requests/{}/head", mr.iid),
        false,
        &head,
        "",
        "merge_request_event",
        Some(user),
        vars,
    )
    .await
}

/// `POST MR/pipelines`: runs an MR pipeline now. That of an MR from a fork runs the fork's code and
/// configuration, so it runs as the MR's author: the caller's rights stay out of its reach.
async fn create_mr_pipeline(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let user = ctx.user()?.clone();
    let mr = load(&app, &ctx, iid).await?;
    let fork = source_project_id(&mr);
    let runner = if fork == ctx.id() {
        user
    } else {
        let author = crate::auth::user_by_id(&app, mr.author_id).await?;
        match author {
            Some(a) if crate::auth::active_developer(&app, fork, &a).await? => a,
            _ => {
                return Err(ApiError::forbidden_msg(
                    "The author of this merge request can no longer run pipelines in the fork",
                ));
            }
        }
    };
    let pid = mr_pipeline(&app, &ctx.project, &mr, &runner)
        .await?
        .ok_or_else(|| ApiError::bad_request("No jobs accept merge request pipelines (rules with CI_PIPELINE_SOURCE == \"merge_request_event\")"))?;
    let pl = crate::ci::pipeline::pipeline(&app, pid)
        .await?
        .ok_or_else(|| ApiError::internal("pipeline vanished"))?;
    Ok(created(crate::ci::pipeline::pipeline_basic(
        &app,
        &ctx.project,
        &pl,
    )))
}

/// `POST MR/cancel_merge_when_pipeline_succeeds`.
async fn cancel_mwps(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    let user = ctx.user()?.clone();
    let mr = load(&app, &ctx, iid).await?;
    if !mr.merge_when_pipeline_succeeds {
        return Err(ApiError::method_not_allowed(
            "405 Method Not Allowed".to_string(),
        ));
    }
    if !can_merge_target(&app, &ctx, &mr.target_branch).await? && mr.merge_user_id != Some(user.id)
    {
        return Err(ApiError::forbidden());
    }
    sqlx::query("UPDATE merge_requests SET merge_when_pipeline_succeeds = 0, merge_user_id = NULL, merge_params = NULL WHERE id = ?")
        .bind(mr.id)
        .execute(&app.db)
        .await?;
    system_note(
        &app,
        ctx.id(),
        "MergeRequest",
        mr.id,
        user.id,
        "canceled the automatic merge",
    )
    .await?;
    Ok(created(mr_json(&app, &ctx, iid, true).await?))
}

/// After new commits on an MR, re-anchor diff notes whose line still exists; the rest stay on
/// their original SHAs and show as outdated.
pub async fn trace_diff_notes(app: &App, project: &Project, mr_id: i64) -> ApiResult<()> {
    let mr: MrRow = sqlx::query_as("SELECT * FROM merge_requests WHERE id = ?")
        .bind(mr_id)
        .fetch_one(&app.db)
        .await?;
    let Some((base, start, head)) = refs_of(app, project.id, &mr).await? else {
        return Ok(());
    };
    let notes: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, position FROM notes WHERE noteable_type = 'MergeRequest' AND noteable_id = ? AND position IS NOT NULL",
    )
    .bind(mr_id)
    .fetch_all(&app.db)
    .await?;
    for (note_id, pos_s) in notes {
        let Ok(mut pos) = serde_json::from_str::<Value>(&pos_s) else {
            continue;
        };
        if pos["head_sha"].as_str() == Some(head.as_str()) {
            continue;
        }
        let new_pos = if let Some(line) = pos["new_line"].as_i64() {
            let (old_head, path) = (
                pos["head_sha"].as_str().unwrap_or("").to_string(),
                pos["new_path"].as_str().unwrap_or("").to_string(),
            );
            let new_head = head.clone();
            app.repos
                .with(app.cfg.repo_path(project.id), move |r| {
                    let text = |sha: &str| -> Option<Vec<String>> {
                        let c = gix::ObjectId::from_hex(sha.as_bytes()).ok()?;
                        let m = repo::blob_meta(r, c, &path).ok()??;
                        let d = repo::read_blob(r, m.id).ok()?;
                        Some(
                            String::from_utf8_lossy(&d)
                                .lines()
                                .map(str::to_string)
                                .collect(),
                        )
                    };
                    let (Some(old), Some(new)) = (text(&old_head), text(&new_head)) else {
                        return Ok(None);
                    };
                    let Some(wanted) = old.get((line - 1).max(0) as usize) else {
                        return Ok(None);
                    };
                    let found = new
                        .iter()
                        .enumerate()
                        .filter(|(_, l)| *l == wanted)
                        .min_by_key(|(i, _)| (*i as i64 - (line - 1)).abs())
                        .map(|(i, _)| i as i64 + 1);
                    Ok(found)
                })
                .await?
        } else if pos["base_sha"].as_str() == Some(base.as_str()) {
            pos["old_line"].as_i64().map(|_| -1)
        } else {
            None
        };
        if let Some(n) = new_pos {
            if n > 0 {
                pos["new_line"] = json!(n);
            }
            pos["base_sha"] = json!(base);
            pos["start_sha"] = json!(start);
            pos["head_sha"] = json!(head);
            sqlx::query("UPDATE notes SET position = ? WHERE id = ?")
                .bind(pos.to_string())
                .bind(note_id)
                .execute(&app.db)
                .await?;
        }
    }
    Ok(())
}
