//! Project webhooks: GitLab payloads and headers, delivered from the persistent queue with
//! retries and history. Loopback/link-local targets are always blocked, private networks
//! unless `webhooks.allow_local_network`.

use std::net::IpAddr;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::db;
use crate::entities;
use crate::error::ApiResult;
use crate::git::cmd::ZERO_SHA;
use crate::git::hooks::RefUpdate;
use crate::git::repo;
use crate::models::{Project, User};
use crate::state::App;

pub fn visibility_level(v: &str) -> i64 {
    match v {
        "public" => 20,
        "internal" => 10,
        _ => 0,
    }
}

pub fn project_json(app: &App, p: &Project) -> Value {
    let web = entities::project_url(app, p);
    json!({
        "id": p.id, "name": p.name, "description": p.description, "web_url": web, "avatar_url": crate::avatars::project_url(app, p),
        "git_ssh_url": null, "git_http_url": format!("{web}.git"), "namespace": p.owner_name,
        "visibility_level": visibility_level(&p.visibility), "path_with_namespace": p.full_path(),
        "default_branch": p.default_branch, "ci_config_path": p.ci_config_path, "homepage": web,
        "url": format!("{web}.git"), "ssh_url": null, "http_url": format!("{web}.git"),
    })
}

fn repository_json(app: &App, p: &Project) -> Value {
    let web = entities::project_url(app, p);
    json!({"name": p.name, "url": format!("{web}.git"), "description": p.description, "homepage": web,
           "git_http_url": format!("{web}.git"), "git_ssh_url": null, "visibility_level": visibility_level(&p.visibility)})
}

pub fn user_json(app: &App, u: Option<&User>) -> Value {
    match u {
        Some(u) => {
            json!({"id": u.id, "name": u.name, "username": u.username, "avatar_url": crate::avatars::user_url(app, u), "email": "[REDACTED]"})
        }
        None => Value::Null,
    }
}

/// Queues a delivery for every hook of the project subscribed to `column`.
pub async fn trigger(
    app: &App,
    project_id: i64,
    column: &str,
    event: &str,
    body: Value,
    branch: Option<&str>,
) -> ApiResult<()> {
    let hooks: Vec<(i64, Option<String>)> = sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
        "SELECT id, push_events_branch_filter FROM webhooks WHERE project_id = ? AND {column} = 1"
    )))
    .bind(project_id)
    .fetch_all(&app.db)
    .await?;
    for (id, filter) in hooks {
        if let (Some(f), Some(b)) = (filter.as_deref().filter(|f| !f.is_empty()), branch)
            && !glob::Pattern::new(f).is_ok_and(|p| p.matches(b))
        {
            continue;
        }
        crate::queue::enqueue(
            app,
            "webhook",
            json!({"hook_id": id, "project_id": project_id, "event": event, "body": body}),
            0,
        )
        .await?;
    }
    Ok(())
}

fn commit_hook(
    app: &App,
    p: &Project,
    c: &repo::CommitInfo,
    files: Option<(Vec<String>, Vec<String>, Vec<String>)>,
) -> Value {
    let (added, modified, removed) = files.unwrap_or_default();
    json!({
        "id": c.id, "message": c.message, "title": c.title(), "timestamp": c.committer.time,
        "url": format!("{}/-/commit/{}", entities::project_url(app, p), c.id),
        "author": {"name": c.author.name, "email": c.author.email},
        "added": added, "modified": modified, "removed": removed,
    })
}

pub async fn push_payload(
    app: &App,
    p: &Project,
    user: Option<&User>,
    u: &RefUpdate,
) -> ApiResult<Value> {
    let tag = u.refname.starts_with("refs/tags/");
    let path = app.cfg.repo_path(p.id);
    let (old, new) = (u.old.clone(), u.new.clone());
    let (commits, total) = if new == ZERO_SHA {
        (vec![], 0)
    } else {
        app.repos
            .with(path, move |r| {
                let new = gix::ObjectId::from_hex(new.as_bytes())
                    .map_err(crate::error::ApiError::internal)?;
                let old = gix::ObjectId::from_hex(old.as_bytes())
                    .ok()
                    .filter(|o| !o.is_null());
                let all = repo::commits_between(r, old, new, if tag { 1 } else { 1000 })?;
                let total = all.len();
                let limits = repo::DiffLimits {
                    max_files: 1000,
                    max_lines: usize::MAX,
                    max_bytes: 0,
                };
                let mut out = vec![];
                // GitLab sends at most 20 commits, oldest first.
                for c in all.iter().take(20).rev() {
                    let parent = c
                        .parents
                        .first()
                        .and_then(|p| gix::ObjectId::from_hex(p.as_bytes()).ok());
                    let id = gix::ObjectId::from_hex(c.id.as_bytes())
                        .map_err(crate::error::ApiError::internal)?;
                    let files = repo::diff(r, parent, id, &limits).ok().map(|(fs, _)| {
                        let mut a = vec![];
                        let mut m = vec![];
                        let mut d = vec![];
                        for f in fs {
                            if f.new_file {
                                a.push(f.new_path)
                            } else if f.deleted_file {
                                d.push(f.old_path)
                            } else {
                                m.push(f.new_path)
                            }
                        }
                        (a, m, d)
                    });
                    out.push((c.clone(), files));
                }
                Ok((out, total))
            })
            .await?
    };
    let checkout = if u.new == ZERO_SHA {
        Value::Null
    } else {
        json!(u.new)
    };
    let protected = match u.refname.strip_prefix("refs/heads/") {
        Some(b) => {
            let rules = crate::git::hooks::protected_branches(app, p.id).await?;
            crate::git::hooks::matching_rule(&rules, b).is_some()
        }
        None => false,
    };
    let message = if tag && u.new != ZERO_SHA {
        let name = u.refname.trim_start_matches("refs/tags/").to_string();
        let tags = app.repos.with(app.cfg.repo_path(p.id), repo::tags).await?;
        tags.into_iter()
            .find(|t| t.name == name)
            .and_then(|t| t.annotation.map(|a| a.0))
            .map(Value::String)
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    Ok(json!({
        "object_kind": if tag { "tag_push" } else { "push" }, "event_name": if tag { "tag_push" } else { "push" },
        "before": u.old, "after": u.new, "ref": u.refname, "ref_protected": protected, "checkout_sha": checkout,
        "message": message,
        "user_id": user.map(|u| u.id), "user_name": user.map(|u| &u.name), "user_username": user.map(|u| &u.username),
        "user_email": user.and_then(|u| u.public_email.clone()).unwrap_or_default(), "user_avatar": null,
        "project_id": p.id, "project": project_json(app, p),
        "commits": commits.iter().map(|(c, f)| commit_hook(app, p, c, f.clone())).collect::<Vec<_>>(),
        "total_commits_count": total, "push_options": {}, "repository": repository_json(app, p),
    }))
}

pub async fn push_event(
    app: &App,
    p: &Project,
    user: Option<&User>,
    u: &RefUpdate,
) -> ApiResult<()> {
    let tag = u.refname.starts_with("refs/tags/");
    let (col, ev) = if tag {
        ("tag_push_events", "Tag Push Hook")
    } else {
        ("push_events", "Push Hook")
    };
    let any: Option<(i64,)> = sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
        "SELECT id FROM webhooks WHERE project_id = ? AND {col} = 1 LIMIT 1"
    )))
    .bind(p.id)
    .fetch_optional(&app.db)
    .await?;
    if any.is_none() {
        return Ok(());
    }
    let body = push_payload(app, p, user, u).await?;
    trigger(
        app,
        p.id,
        col,
        ev,
        body,
        u.refname.strip_prefix("refs/heads/"),
    )
    .await
}

async fn labels_json(app: &App, table: &str, col: &str, id: i64) -> ApiResult<Vec<Value>> {
    let rows: Vec<(i64, String, String, Option<String>, String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
        "SELECT l.id, l.name, l.color, l.description, l.created_at, l.updated_at FROM labels l JOIN {table} x ON x.label_id = l.id WHERE x.{col} = ?"
    )))
    .bind(id)
    .fetch_all(&app.db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(lid, name, color, desc, c, u)| {
            json!({"id": lid, "title": name, "color": color, "project_id": null, "created_at": c, "updated_at": u,
                   "template": false, "description": desc, "type": "ProjectLabel", "group_id": null})
        })
        .collect())
}

async fn user_ids(app: &App, table: &str, col: &str, id: i64) -> ApiResult<Vec<i64>> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(&*format!(
        "SELECT user_id FROM {table} WHERE {col} = ?"
    )))
    .bind(id)
    .fetch_all(&app.db)
    .await?)
}

async fn users_json(app: &App, ids: &[i64]) -> ApiResult<Vec<Value>> {
    let m = entities::users_by_ids(app, ids).await?;
    Ok(ids
        .iter()
        .filter_map(|i| m.get(i))
        .map(|u| user_json(app, Some(u)))
        .collect())
}

#[derive(sqlx::FromRow)]
struct IssueRow {
    id: i64,
    iid: i64,
    title: String,
    description: String,
    state: String,
    author_id: i64,
    milestone_id: Option<i64>,
    due_date: Option<String>,
    discussion_locked: bool,
    created_at: String,
    updated_at: String,
    closed_at: Option<String>,
}

pub async fn issue_payload(
    app: &App,
    p: &Project,
    issue_id: i64,
    user: Option<&User>,
    action: &str,
) -> ApiResult<Option<Value>> {
    let Some(i): Option<IssueRow> = sqlx::query_as(
        "SELECT id, iid, title, description, state, author_id, milestone_id, due_date, discussion_locked, created_at, updated_at, closed_at FROM issues WHERE id = ?",
    )
    .bind(issue_id)
    .fetch_optional(&app.db)
    .await?
    else {
        return Ok(None);
    };
    let assignees = user_ids(app, "issue_assignees", "issue_id", i.id).await?;
    let assignees_json = users_json(app, &assignees).await?;
    let labels = labels_json(app, "issue_labels", "issue_id", i.id).await?;
    let url = format!("{}/-/issues/{}", entities::project_url(app, p), i.iid);
    Ok(Some(json!({
        "object_kind": "issue", "event_type": "issue", "user": user_json(app, user), "project": project_json(app, p),
        "object_attributes": {
            "id": i.id, "title": i.title, "assignee_ids": assignees, "assignee_id": assignees.first(),
            "author_id": i.author_id, "project_id": p.id, "created_at": i.created_at, "updated_at": i.updated_at,
            "updated_by_id": user.map(|u| u.id), "last_edited_at": null, "last_edited_by_id": null, "relative_position": null,
            "description": i.description, "milestone_id": i.milestone_id, "state_id": if i.state == "opened" { 1 } else { 2 },
            "confidential": false, "discussion_locked": i.discussion_locked, "due_date": i.due_date, "start_date": null,
            "moved_to_id": null, "duplicated_to_id": null, "time_estimate": 0, "total_time_spent": 0, "time_change": 0,
            "human_total_time_spent": null, "human_time_estimate": null, "human_time_change": null, "weight": null,
            "health_status": null, "type": "Issue", "iid": i.iid, "url": url, "state": i.state, "action": action,
            "severity": "unknown", "closed_at": i.closed_at, "labels": labels,
        },
        "repository": {"name": p.name, "url": format!("{}.git", entities::project_url(app, p)), "description": p.description, "homepage": entities::project_url(app, p)},
        "assignees": assignees_json, "assignee": assignees_json.first(), "labels": labels, "changes": {},
    })))
}

pub async fn issue_event(
    app: &App,
    p: &Project,
    issue_id: i64,
    user: Option<&User>,
    action: &str,
) -> ApiResult<()> {
    if let Some(body) = issue_payload(app, p, issue_id, user, action).await? {
        trigger(app, p.id, "issues_events", "Issue Hook", body, None).await?;
    }
    Ok(())
}

pub async fn mr_payload(
    app: &App,
    p: &Project,
    mr_id: i64,
    user: Option<&User>,
    action: &str,
) -> ApiResult<Option<Value>> {
    #[derive(sqlx::FromRow)]
    struct MrHookRow {
        id: i64,
        iid: i64,
        title: String,
        description: String,
        state: String,
        author_id: i64,
        source_branch: String,
        target_branch: String,
        head_sha: Option<String>,
        milestone_id: Option<i64>,
        draft: bool,
        merge_commit_sha: Option<String>,
        squash_commit_sha: Option<String>,
        merged_at: Option<String>,
        merge_error: Option<String>,
        merged_by_id: Option<i64>,
        created_at: String,
        updated_at: String,
    }
    let Some(m): Option<MrHookRow> = sqlx::query_as(
        "SELECT id, iid, title, description, state, author_id, source_branch, target_branch, head_sha, milestone_id, draft, merge_commit_sha, squash_commit_sha, merged_at, merge_error, merged_by_id, created_at, updated_at FROM merge_requests WHERE id = ?",
    )
    .bind(mr_id)
    .fetch_optional(&app.db)
    .await?
    else {
        return Ok(None);
    };
    let assignees = user_ids(app, "mr_assignees", "merge_request_id", m.id).await?;
    let reviewers = user_ids(app, "mr_reviewers", "merge_request_id", m.id).await?;
    let labels = labels_json(app, "mr_labels", "merge_request_id", m.id).await?;
    let web = entities::project_url(app, p);
    let head_pipeline: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM pipelines WHERE project_id = ? AND sha = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(p.id)
    .bind(&m.head_sha)
    .fetch_optional(&app.db)
    .await?;
    let last_commit = match &m.head_sha {
        Some(sha) => {
            let s = sha.clone();
            app.repos
                .with(app.cfg.repo_path(p.id), move |r| {
                    let id = gix::ObjectId::from_hex(s.as_bytes()).map_err(crate::error::ApiError::internal)?;
                    repo::commit_info(r, id)
                })
                .await
                .ok()
                .map(|c| json!({"id": c.id, "message": c.message, "title": c.title(), "timestamp": c.committer.time,
                    "url": format!("{web}/-/commit/{}", c.id), "author": {"name": c.author.name, "email": c.author.email}}))
        }
        None => None,
    };
    let state_id = match m.state.as_str() {
        "opened" => 1,
        "closed" => 2,
        "merged" => 3,
        _ => 4,
    };
    let mut reviewers_json = users_json(app, &reviewers).await?;
    for r in reviewers_json.iter_mut() {
        r["state"] = json!("unreviewed");
        r["re_requested"] = json!(false);
    }
    Ok(Some(json!({
        "object_kind": "merge_request", "event_type": "merge_request", "user": user_json(app, user), "project": project_json(app, p),
        "object_attributes": {
            "author_id": m.author_id, "created_at": m.created_at, "description": m.description, "draft": m.draft,
            "head_pipeline_id": head_pipeline, "id": m.id, "iid": m.iid, "last_edited_at": null, "last_edited_by_id": null,
            "merge_commit_sha": m.merge_commit_sha, "merged_at": m.merged_at, "merge_error": m.merge_error,
            "merge_params": {"force_remove_source_branch": "0"}, "merge_status": "can_be_merged",
            "merge_user_id": m.merged_by_id, "merge_when_pipeline_succeeds": false, "milestone_id": m.milestone_id,
            "source_branch": m.source_branch, "source_project_id": p.id, "squash_commit_sha": m.squash_commit_sha,
            "state_id": state_id, "target_branch": m.target_branch, "target_project_id": p.id, "time_estimate": 0,
            "title": m.title, "updated_at": m.updated_at, "updated_by_id": user.map(|u| u.id), "prepared_at": m.created_at,
            "assignee_ids": assignees, "reviewer_ids": reviewers, "blocking_discussions_resolved": true,
            "detailed_merge_status": "mergeable", "first_contribution": false, "labels": labels,
            "last_commit": last_commit, "source": project_json(app, p), "target": project_json(app, p), "state": m.state,
            "url": format!("{web}/-/merge_requests/{}", m.iid), "action": action, "system": false,
            "total_time_spent": 0, "time_change": 0, "human_total_time_spent": null, "human_time_change": null,
            "human_time_estimate": null,
        },
        "labels": labels, "changes": {}, "repository": {"name": p.name, "url": format!("{web}.git"), "description": p.description, "homepage": web},
        "assignees": users_json(app, &assignees).await?, "reviewers": reviewers_json,
    })))
}

pub async fn merge_request_event(
    app: &App,
    p: &Project,
    mr_id: i64,
    user: Option<&User>,
    action: &str,
) -> ApiResult<()> {
    let any: Option<(i64,)> = sqlx::query_as(
        "SELECT id FROM webhooks WHERE project_id = ? AND merge_requests_events = 1 LIMIT 1",
    )
    .bind(p.id)
    .fetch_optional(&app.db)
    .await?;
    if any.is_none() {
        return Ok(());
    }
    if let Some(body) = mr_payload(app, p, mr_id, user, action).await? {
        trigger(
            app,
            p.id,
            "merge_requests_events",
            "Merge Request Hook",
            body,
            None,
        )
        .await?;
    }
    Ok(())
}

pub async fn note_event(app: &App, p: &Project, note_id: i64, user: &User) -> ApiResult<()> {
    #[derive(sqlx::FromRow)]
    struct N {
        id: i64,
        body: String,
        noteable_type: String,
        noteable_id: Option<i64>,
        commit_sha: Option<String>,
        line_code: Option<String>,
        system: bool,
        position: Option<String>,
        created_at: String,
        updated_at: String,
        discussion_id: String,
    }
    let Some(n): Option<N> = sqlx::query_as(
        "SELECT id, body, noteable_type, noteable_id, commit_sha, line_code, system, position, created_at, updated_at, discussion_id FROM notes WHERE id = ?",
    )
    .bind(note_id)
    .fetch_optional(&app.db)
    .await?
    else {
        return Ok(());
    };
    let web = entities::project_url(app, p);
    let mut body = json!({
        "object_kind": "note", "event_type": "note", "user": user_json(app, Some(user)), "project_id": p.id,
        "project": project_json(app, p), "repository": {"name": p.name, "url": format!("{web}.git"), "description": p.description, "homepage": web},
        "object_attributes": {
            "id": n.id, "internal": false, "note": n.body, "noteable_type": n.noteable_type, "author_id": user.id,
            "created_at": n.created_at, "updated_at": n.updated_at, "project_id": p.id, "attachment": null,
            "line_code": n.line_code, "commit_id": n.commit_sha, "noteable_id": n.noteable_id, "system": n.system,
            "st_diff": null, "action": "create", "discussion_id": n.discussion_id,
            "position": n.position.as_deref().and_then(|s| serde_json::from_str::<Value>(s).ok()),
            "url": "",
        },
    });
    match n.noteable_type.as_str() {
        "Issue" => {
            let iid: Option<i64> = sqlx::query_scalar("SELECT iid FROM issues WHERE id = ?")
                .bind(n.noteable_id)
                .fetch_optional(&app.db)
                .await?;
            body["object_attributes"]["url"] =
                json!(format!("{web}/-/issues/{}#note_{}", iid.unwrap_or(0), n.id));
            if let Some(issue) =
                issue_payload(app, p, n.noteable_id.unwrap_or(0), Some(user), "update").await?
            {
                body["issue"] = issue["object_attributes"].clone();
            }
        }
        "MergeRequest" => {
            let iid: Option<i64> =
                sqlx::query_scalar("SELECT iid FROM merge_requests WHERE id = ?")
                    .bind(n.noteable_id)
                    .fetch_optional(&app.db)
                    .await?;
            body["object_attributes"]["url"] = json!(format!(
                "{web}/-/merge_requests/{}#note_{}",
                iid.unwrap_or(0),
                n.id
            ));
            if let Some(mr) =
                mr_payload(app, p, n.noteable_id.unwrap_or(0), Some(user), "update").await?
            {
                body["merge_request"] = mr["object_attributes"].clone();
            }
        }
        _ => {
            let sha = n.commit_sha.clone().unwrap_or_default();
            body["object_attributes"]["url"] = json!(format!("{web}/-/commit/{sha}#note_{}", n.id));
            let s = sha.clone();
            if let Ok(c) = app
                .repos
                .with(app.cfg.repo_path(p.id), move |r| {
                    repo::commit_info(
                        r,
                        gix::ObjectId::from_hex(s.as_bytes())
                            .map_err(crate::error::ApiError::internal)?,
                    )
                })
                .await
            {
                body["commit"] = json!({"id": c.id, "message": c.message, "timestamp": c.committer.time,
                    "url": format!("{web}/-/commit/{}", c.id), "author": {"name": c.author.name, "email": c.author.email}});
            }
        }
    }
    trigger(app, p.id, "note_events", "Note Hook", body, None).await
}

pub async fn release_event(app: &App, p: &Project, release: Value, action: &str) -> ApiResult<()> {
    let mut body = release;
    let o = body.as_object_mut().unwrap();
    o.insert("object_kind".into(), json!("release"));
    o.insert("project".into(), project_json(app, p));
    o.insert("action".into(), json!(action));
    let tag = o.get("tag_name").cloned().unwrap_or(Value::Null);
    o.insert("tag".into(), tag.clone());
    o.insert(
        "url".into(),
        json!(format!(
            "{}/-/releases/{}",
            entities::project_url(app, p),
            tag.as_str().unwrap_or("")
        )),
    );
    trigger(app, p.id, "releases_events", "Release Hook", body, None).await
}

/// Is the destination allowed? Returns the resolved address to pin the connection to.
pub async fn check_target(
    app: &App,
    url: &url::Url,
) -> Result<(String, std::net::SocketAddr), String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err("only http and https URLs are allowed".into());
    }
    // The host ends up in `host:port:address` entries of libcurl, where a leading sign has a meaning.
    if let Some(url::Host::Domain(d)) = url.host()
        && (d.starts_with('-')
            || !d
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')))
    {
        return Err("the host name is not valid".into());
    }
    let host = url
        .host_str()
        .ok_or("URL has no host")?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let port = url.port_or_known_default().ok_or("URL has no port")?;
    let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|e| format!("DNS lookup failed: {e}"))?
        .collect();
    let first = *addrs.first().ok_or("host has no addresses")?;
    for a in &addrs {
        blocked_ip(a.ip(), app.cfg.allow_local_network)?;
    }
    Ok((host, first))
}

/// The IPv4 address a gateway would reach for an IPv6 one: IPv4-mapped and IPv4-compatible
/// addresses, NAT64 (64:ff9b::/96) and 6to4 (2002::/16).
fn embedded_v4(v6: std::net::Ipv6Addr) -> Option<std::net::Ipv4Addr> {
    let s = v6.segments();
    let (hi, lo) = match s {
        [0, 0, 0, 0, 0, 0 | 0xffff, hi, lo] | [0x64, 0xff9b, 0, 0, 0, 0, hi, lo] => (hi, lo),
        [0x2002, hi, lo, ..] => (hi, lo),
        _ => return None,
    };
    Some(((u32::from(hi) << 16) | u32::from(lo)).into())
}

pub fn blocked_ip(ip: IpAddr, allow_local: bool) -> Result<(), String> {
    let ip = match ip {
        IpAddr::V6(v6) => embedded_v4(v6).map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    };
    let (always, private) = match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            (
                v4.is_loopback()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || v4.is_multicast()
                    || o[0] == 0,
                v4.is_private()
                    || (o[0] == 100 && (o[1] & 0xc0) == 64)
                    || (o[0] == 198 && (o[1] & 0xfe) == 18),
            )
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            (
                // Loopback and unspecified are IPv4-compatible: handled above. Teredo and local-use
                // NAT64 (RFC 8215) carry an IPv4 address whose place depends on the network.
                v6.is_multicast()
                    || (s[0] & 0xffc0) == 0xfe80
                    || (s[0] == 0x2001 && s[1] == 0)
                    || (s[0] == 0x64 && s[1] == 0xff9b),
                (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfec0,
            )
        }
    };
    if always {
        return Err(format!(
            "requests to loopback and link-local address {ip} are not allowed"
        ));
    }
    if private && !allow_local {
        return Err(format!(
            "requests to the local network ({ip}) are not allowed"
        ));
    }
    Ok(())
}

/// Performs one delivery (called by the queue). Errors make the queue retry.
pub async fn deliver(app: &App, job: &Value, attempt: i64) -> Result<(), String> {
    let hook_id = job["hook_id"].as_i64().ok_or("bad payload")?;
    let project_id = job["project_id"].as_i64();
    let event = job["event"].as_str().unwrap_or("").to_string();
    let body = job["body"].to_string();
    #[derive(sqlx::FromRow)]
    struct H {
        url: String,
        token_enc: Option<Vec<u8>>,
        enable_ssl_verification: bool,
    }
    let hook: Option<H> = sqlx::query_as(
        "SELECT url, token_enc, enable_ssl_verification FROM webhooks WHERE id = ? AND project_id = ?",
    )
    .bind(hook_id)
    .bind(project_id)
    .fetch_optional(&app.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some(hook) = hook else { return Ok(()) };
    let started = Instant::now();
    let result = send(
        app,
        &hook.url,
        hook.token_enc.as_deref(),
        hook.enable_ssl_verification,
        &event,
        &body,
    )
    .await;
    let (status, resp_body, error) = match &result {
        Ok((s, b)) => (Some(*s as i64), Some(b.clone()), None),
        Err(e) => (None, None, Some(e.clone())),
    };
    let _ = sqlx::query(
        "INSERT INTO webhook_deliveries (webhook_id, event, url, request_body, response_status, response_body, error, duration_ms, attempt, created_at) VALUES (?,?,?,?,?,?,?,?,?,?)",
    )
    .bind(hook_id)
    .bind(&event)
    .bind(&hook.url)
    .bind(&body)
    .bind(status)
    .bind(resp_body)
    .bind(&error)
    .bind(started.elapsed().as_millis() as i64)
    .bind(attempt)
    .bind(db::now())
    .execute(&app.db)
    .await;
    match result {
        Ok((s, _)) if s >= 500 || s == 429 => Err(format!("HTTP {s}")),
        Ok(_) => Ok(()),
        // Blocked destinations are a configuration problem: no retry.
        Err(e) if e.contains("not allowed") => Ok(()),
        Err(e) => Err(e),
    }
}

/// Characters of a receiver's response kept in the delivery history.
const MAX_RESPONSE: usize = 16 * 1024;

async fn send(
    app: &App,
    url: &str,
    token: Option<&[u8]>,
    verify_tls: bool,
    event: &str,
    body: &str,
) -> Result<(u16, String), String> {
    let parsed = url::Url::parse(url).map_err(|e| e.to_string())?;
    let (host, addr) = check_target(app, &parsed).await?;
    let client = reqwest::Client::builder()
        .resolve(&host, addr)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .tls_danger_accept_invalid_certs(!verify_tls)
        .user_agent(format!("GitLab/{}", crate::VERSION))
        .build()
        .map_err(|e| e.to_string())?;
    let uuid = crate::auth::routes::uuid_v4();
    let mut req = client
        .post(parsed)
        .header("Content-Type", "application/json")
        .header("X-Gitlab-Event", event)
        .header("X-Gitlab-Instance", &app.cfg.external_url)
        .header("X-Gitlab-Webhook-UUID", crate::auth::routes::uuid_v4())
        .header("X-Gitlab-Event-UUID", uuid)
        .body(body.to_string());
    if let Some(t) = token.and_then(|t| app.key.decrypt_str(t)) {
        req = req.header("X-Gitlab-Token", t);
    }
    let mut resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    // Only the start is kept, so only the start is read (a character is at most 4 bytes).
    let mut data = vec![];
    while data.len() < 4 * MAX_RESPONSE
        && let Ok(Some(chunk)) = resp.chunk().await
    {
        data.extend_from_slice(&chunk);
    }
    let text = String::from_utf8_lossy(&data);
    Ok((status, text.chars().take(MAX_RESPONSE).collect()))
}

#[cfg(test)]
mod tests {
    use super::blocked_ip;

    #[test]
    fn ssrf_rules() {
        assert!(blocked_ip("127.0.0.1".parse().unwrap(), true).is_err());
        assert!(blocked_ip("169.254.169.254".parse().unwrap(), true).is_err());
        assert!(blocked_ip("::1".parse().unwrap(), true).is_err());
        assert!(blocked_ip("::ffff:127.0.0.1".parse().unwrap(), true).is_err());
        assert!(blocked_ip("10.0.0.5".parse().unwrap(), false).is_err());
        assert!(blocked_ip("10.0.0.5".parse().unwrap(), true).is_ok());
        assert!(blocked_ip("fd00::1".parse().unwrap(), false).is_err());
        assert!(blocked_ip("93.184.216.34".parse().unwrap(), false).is_ok());
        // IPv4 addresses inside IPv6 ones follow the IPv4 rules.
        for a in [
            "::",
            "::127.0.0.1",
            "64:ff9b::a9fe:a9fe",
            "64:ff9b:1::a9fe:a9fe",
            "2002:7f00:1::",
            "2002:a9fe:a9fe::1",
            "2001:0:1::1",
        ] {
            assert!(blocked_ip(a.parse().unwrap(), true).is_err(), "{a}");
        }
        for a in ["fec0::1", "64:ff9b::10.0.0.5", "2002:c0a8:101::1"] {
            assert!(blocked_ip(a.parse().unwrap(), false).is_err(), "{a}");
            assert!(blocked_ip(a.parse().unwrap(), true).is_ok(), "{a}");
        }
        for a in [
            "2606:4700::1111",
            "64:ff9b::93.184.216.34",
            "2001:4860::8888",
        ] {
            assert!(blocked_ip(a.parse().unwrap(), false).is_ok(), "{a}");
        }
    }
}
