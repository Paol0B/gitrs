//! What happens after refs change (git push, API branch/tag operations, merges):
//! default branch, MR refs, pipelines, webhooks, maintenance.

use serde_json::json;

use crate::db;
use crate::error::ApiResult;
use crate::git::cmd::{ZERO_SHA, update_ref};
use crate::git::hooks::RefUpdate;
use crate::git::repo;
use crate::models::{PROJECT_SELECT, Project, User};
use crate::state::App;

pub async fn load_project(app: &App, id: i64) -> ApiResult<Option<Project>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
        "{PROJECT_SELECT} WHERE p.id = ?"
    )))
    .bind(id)
    .fetch_optional(&app.db)
    .await?)
}

/// Message printed to the pusher (like GitLab's "create a merge request" hint).
pub async fn post_receive_message(app: &App, project_id: i64, updates: &[RefUpdate]) -> String {
    let Ok(Some(p)) = load_project(app, project_id).await else {
        return String::new();
    };
    let mut out = String::new();
    for u in updates {
        let Some(branch) = u.refname.strip_prefix("refs/heads/") else {
            continue;
        };
        if u.new == ZERO_SHA
            || p.default_branch.as_deref() == Some(branch)
            || p.default_branch.is_none()
        {
            continue;
        }
        let web = crate::entities::project_url(app, &p);
        let mr: Option<(i64,)> = sqlx::query_as(
            "SELECT iid FROM merge_requests WHERE project_id = ? AND source_branch = ? AND state = 'opened' ORDER BY iid DESC LIMIT 1",
        )
        .bind(project_id)
        .bind(branch)
        .fetch_optional(&app.db)
        .await
        .ok()
        .flatten();
        match mr {
            Some((iid,)) => out.push_str(&format!(
                "\nView merge request for {branch}:\n  {web}/-/merge_requests/{iid}\n"
            )),
            None => {
                let q = percent_encoding::utf8_percent_encode(
                    branch,
                    percent_encoding::NON_ALPHANUMERIC,
                );
                out.push_str(&format!(
                    "\nTo create a merge request for {branch}, visit:\n  {web}/-/merge_requests/new?merge_request%5Bsource_branch%5D={q}\n"
                ));
            }
        }
    }
    out
}

/// Processes ref updates. `user_id` is the pusher (None for system updates).
pub async fn on_push(
    app: &App,
    project_id: i64,
    user_id: Option<i64>,
    updates: Vec<RefUpdate>,
) -> ApiResult<()> {
    let path = app.cfg.repo_path(project_id);
    app.repos.forget(&path);
    let Some(mut project) = load_project(app, project_id).await? else {
        return Ok(());
    };
    let user: Option<User> = match user_id {
        Some(id) => crate::auth::user_by_id(app, id).await?,
        None => None,
    };
    let now = db::now();
    sqlx::query("UPDATE projects SET last_activity_at = ? WHERE id = ?")
        .bind(&now)
        .bind(project_id)
        .execute(&app.db)
        .await?;

    // First branch pushed into an empty project becomes the default branch.
    let default_exists = match &project.default_branch {
        Some(b) => {
            let b = b.clone();
            app.repos
                .with(path.clone(), move |r| {
                    Ok(repo::resolve_commit(r, &format!("refs/heads/{b}")).is_some())
                })
                .await?
        }
        None => false,
    };
    if !default_exists
        && let Some(first) = updates
            .iter()
            .find(|u| u.refname.starts_with("refs/heads/") && u.new != ZERO_SHA)
    {
        let branch = first.refname.trim_start_matches("refs/heads/").to_string();
        crate::git::cmd::run(
            app,
            &path,
            &["symbolic-ref", "HEAD", &first.refname],
            None,
            &[],
        )
        .await?;
        sqlx::query("UPDATE projects SET default_branch = ? WHERE id = ?")
            .bind(&branch)
            .bind(project_id)
            .execute(&app.db)
            .await?;
        sqlx::query(
            "INSERT OR IGNORE INTO protected_branches (project_id, name, push_access_level, merge_access_level, allow_force_push) VALUES (?,?,40,40,0)",
        )
        .bind(project_id)
        .bind(&branch)
        .execute(&app.db)
        .await?;
        project.default_branch = Some(branch);
    }

    for u in &updates {
        if let Some(branch) = u.refname.strip_prefix("refs/heads/") {
            update_merge_requests(app, &project, user.as_ref(), branch, u).await?;
        }
    }

    for u in &updates {
        if u.new == ZERO_SHA {
            crate::webhooks::push_event(app, &project, user.as_ref(), u).await?;
            continue;
        }
        crate::webhooks::push_event(app, &project, user.as_ref(), u).await?;
        let (tag, refname) = match (
            u.refname.strip_prefix("refs/heads/"),
            u.refname.strip_prefix("refs/tags/"),
        ) {
            (Some(b), _) => (false, b),
            (_, Some(t)) => (true, t),
            _ => continue,
        };
        let skip = {
            let sha = u.new.clone();
            app.repos
                .with(path.clone(), move |r| {
                    let id = gix::ObjectId::from_hex(sha.as_bytes())
                        .map_err(crate::error::ApiError::internal)?;
                    let c = repo::commit_info(r, id)?;
                    let m = c.message.to_lowercase();
                    Ok([
                        "[skip ci]",
                        "[ci skip]",
                        "[no ci]",
                        "[skip pipeline]",
                        "[pipeline skip]",
                    ]
                    .iter()
                    .any(|s| m.contains(s)))
                })
                .await
                .unwrap_or(false)
        };
        if !skip {
            crate::ci::pipeline::create(
                app,
                &project,
                refname,
                tag,
                &u.new,
                &u.old,
                "push",
                user.as_ref(),
                vec![],
            )
            .await?;
        }
    }
    crate::queue::enqueue_unique(app, "maintenance", json!({"project_id": project_id}), 60).await?;
    Ok(())
}

async fn update_merge_requests(
    app: &App,
    project: &Project,
    user: Option<&User>,
    branch: &str,
    u: &RefUpdate,
) -> ApiResult<()> {
    let path = app.cfg.repo_path(project.id);
    if u.new != ZERO_SHA {
        // Open MRs from this branch: move refs/merge-requests/<iid>/head and note the new commits.
        let mrs: Vec<(i64, i64, Option<String>)> = sqlx::query_as(
            "SELECT id, iid, head_sha FROM merge_requests WHERE project_id = ? AND source_branch = ? AND state = 'opened'",
        )
        .bind(project.id)
        .bind(branch)
        .fetch_all(&app.db)
        .await?;
        for (id, iid, head) in mrs {
            let old = head.clone().unwrap_or_else(|| ZERO_SHA.into());
            update_ref(
                app,
                &path,
                &format!("refs/merge-requests/{iid}/head"),
                &u.new,
                None,
            )
            .await?;
            sqlx::query("UPDATE merge_requests SET head_sha = ?, updated_at = ?, merge_status_key = NULL WHERE id = ?")
                .bind(&u.new)
                .bind(db::now())
                .bind(id)
                .execute(&app.db)
                .await?;
            crate::api::mrs::trace_diff_notes(app, project, id).await?;
            // Approvals are reset when new commits are pushed (GitLab default for new projects).
            sqlx::query("DELETE FROM approvals WHERE merge_request_id = ?")
                .bind(id)
                .execute(&app.db)
                .await?;
            if let Some(user) = user {
                let (newc, oldc) = (u.new.clone(), old.clone());
                let commits = app
                    .repos
                    .with(path.clone(), move |r| {
                        let new = gix::ObjectId::from_hex(newc.as_bytes())
                            .map_err(crate::error::ApiError::internal)?;
                        let old = gix::ObjectId::from_hex(oldc.as_bytes())
                            .ok()
                            .filter(|o| !o.is_null());
                        repo::commits_between(r, old, new, 50)
                    })
                    .await
                    .unwrap_or_default();
                if !commits.is_empty() {
                    let n = commits.len();
                    let list: String = commits
                        .iter()
                        .map(|c| format!("* {} - {}\n", c.short_id(), c.title()))
                        .collect();
                    let body = format!(
                        "added {n} commit{}\n\n{list}",
                        if n == 1 { "" } else { "s" }
                    );
                    crate::api::notes::system_note(
                        app,
                        project.id,
                        "MergeRequest",
                        id,
                        user.id,
                        &body,
                    )
                    .await?;
                }
            }
            crate::webhooks::merge_request_event(app, project, id, user, "update").await?;
        }
        // Open MRs into this branch whose head is now contained in it were merged by a push.
        let into: Vec<(i64, Option<String>)> = sqlx::query_as(
            "SELECT id, head_sha FROM merge_requests WHERE project_id = ? AND target_branch = ? AND state = 'opened' AND head_sha IS NOT NULL",
        )
        .bind(project.id)
        .bind(branch)
        .fetch_all(&app.db)
        .await?;
        for (id, head) in into {
            let Some(head) = head else { continue };
            let (h, t) = (head.clone(), u.new.clone());
            let merged = app
                .repos
                .with(path.clone(), move |r| {
                    let h = gix::ObjectId::from_hex(h.as_bytes())
                        .map_err(crate::error::ApiError::internal)?;
                    let t = gix::ObjectId::from_hex(t.as_bytes())
                        .map_err(crate::error::ApiError::internal)?;
                    repo::is_ancestor(r, h, t)
                })
                .await
                .unwrap_or(false);
            if merged {
                let now = db::now();
                sqlx::query("UPDATE merge_requests SET state = 'merged', merged_at = ?, merged_by_id = ?, merge_commit_sha = ?, updated_at = ? WHERE id = ? AND state = 'opened'")
                    .bind(&now)
                    .bind(user.map(|u| u.id))
                    .bind(&u.new)
                    .bind(&now)
                    .bind(id)
                    .execute(&app.db)
                    .await?;
                if let Some(user) = user {
                    crate::api::notes::system_note(
                        app,
                        project.id,
                        "MergeRequest",
                        id,
                        user.id,
                        "merged",
                    )
                    .await?;
                }
                crate::webhooks::merge_request_event(app, project, id, user, "merge").await?;
            }
        }
    }
    Ok(())
}
