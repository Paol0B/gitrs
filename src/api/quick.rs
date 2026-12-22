//! Quick actions (SPEC-EVOLUTIVA E1.9): `/command args` lines in descriptions and comments.
//! Lines are recognised outside fenced code blocks, only for commands the author may run; the
//! server removes them from the text and runs them through the API as the author, so every
//! permission check, system note and todo of the normal endpoints applies. Anything else stays text.

use axum::body::Body;
use axum::http::{Method, Request};
use serde_json::{Map, Value, json};
use tower::ServiceExt;

use crate::auth::Auth;
use crate::error::ApiResult;
use crate::models::{DEVELOPER, REPORTER};
use crate::perm::ProjectCtx;
use crate::state::AppState;

const COMMON: &[&str] = &[
    "assign",
    "unassign",
    "reassign",
    "label",
    "labels",
    "unlabel",
    "remove_label",
    "relabel",
    "milestone",
    "remove_milestone",
    "close",
    "reopen",
    "title",
    "due",
    "remove_due_date",
    "todo",
    "done",
    "lock",
    "unlock",
    "react",
    "award",
];
const ISSUE: &[&str] = &["relate", "unrelate", "blocks", "blocked_by", "duplicate"];
const MR: &[&str] = &[
    "draft",
    "wip",
    "ready",
    "assign_reviewer",
    "reviewer",
    "request_review",
    "unassign_reviewer",
    "remove_reviewer",
    "approve",
    "unapprove",
    "target_branch",
    "merge",
    "rebase",
];

/// Commands `ctx`'s user may run on an issue / MR authored by `author_id`.
fn allowed(cmd: &str, kind: &str, ctx: &ProjectCtx, author_id: i64) -> bool {
    let manage = ctx.access >= if kind == "Issue" { REPORTER } else { DEVELOPER };
    let author = ctx.user.as_ref().is_some_and(|u| u.id == author_id);
    let known = COMMON.contains(&cmd)
        || (kind == "Issue" && ISSUE.contains(&cmd))
        || (kind == "MergeRequest" && MR.contains(&cmd));
    known
        && match cmd {
            "todo" | "done" | "react" | "award" => true,
            "close" | "reopen" | "title" | "draft" | "wip" | "ready" => manage || author,
            "approve" | "unapprove" | "merge" | "rebase" => ctx.access >= DEVELOPER,
            _ => manage,
        }
}

/// What an MCP token does only through its own tools, which check the token's level and branch
/// patterns.
pub const NOT_FOR_MCP: &[&str] = &["merge", "rebase", "target_branch"];

/// Splits `text` into (text without the recognised command lines, commands as (name, args)).
pub fn extract(
    text: &str,
    kind: &str,
    ctx: &ProjectCtx,
    author_id: i64,
) -> (String, Vec<(String, String)>) {
    split(text, |name| allowed(name, kind, ctx, author_id))
}

/// `extract`, for the commands `accept` takes.
pub fn split(text: &str, accept: impl Fn(&str) -> bool) -> (String, Vec<(String, String)>) {
    let mut out = vec![];
    let mut cmds = vec![];
    let mut fence: Option<&str> = None;
    for line in text.split_inclusive('\n') {
        let t = line.trim_end_matches(['\n', '\r']);
        let trimmed = t.trim_start();
        if let Some(f) = fence {
            if trimmed.starts_with(f) {
                fence = None;
            }
            out.push(line);
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = Some(&trimmed[..3]);
            out.push(line);
            continue;
        }
        if let Some(rest) = t.strip_prefix('/') {
            let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            if !name.is_empty()
                && name.chars().all(|c| c.is_ascii_lowercase() || c == '_')
                && accept(name)
            {
                cmds.push((name.to_string(), args.trim().to_string()));
                continue;
            }
        }
        out.push(line);
    }
    (out.concat().trim_end().to_string(), cmds)
}

/// `@name` / `me` tokens.
fn usernames(args: &str, me: &str) -> Vec<String> {
    args.split([' ', ','])
        .filter_map(|t| match t.trim() {
            "me" => Some(me.to_string()),
            t if t.len() > 1 && t.starts_with('@') => Some(t[1..].to_string()),
            _ => None,
        })
        .collect()
}

/// `~name` / `~"name with spaces"` (also `%` for milestones).
fn refs(args: &str, sigil: char) -> Vec<String> {
    let mut out = vec![];
    let mut rest = args;
    while let Some(i) = rest.find(sigil) {
        rest = &rest[i + 1..];
        if let Some(q) = rest.strip_prefix('"') {
            if let Some(end) = q.find('"') {
                out.push(q[..end].to_string());
                rest = &q[end + 1..];
            }
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            if end > 0 {
                out.push(rest[..end].to_string());
            }
            rest = &rest[end..];
        }
    }
    out
}

/// `#12`, `group/project#12` or an issue URL → (project path or id, iid).
fn issue_refs(args: &str, project_id: i64) -> Vec<(String, i64)> {
    args.split_whitespace()
        .filter_map(|t| {
            if let Some((_, n)) = t.rsplit_once("/-/issues/") {
                let (path, _) = t.split_once("/-/issues/")?;
                let path = path.splitn(4, '/').nth(3).unwrap_or(path);
                return Some((path.to_string(), n.trim_end_matches('/').parse().ok()?));
            }
            let (path, n) = t.rsplit_once('#')?;
            let iid = n.parse().ok()?;
            Some((
                if path.is_empty() {
                    project_id.to_string()
                } else {
                    path.to_string()
                },
                iid,
            ))
        })
        .collect()
}

/// `/due` values: `YYYY-MM-DD`, `today`, `tomorrow`, `in N days`, `in N weeks`.
pub fn due_date(arg: &str, today: chrono::NaiveDate) -> Option<String> {
    let a = arg.trim().to_ascii_lowercase();
    let d = match a.as_str() {
        "today" => today,
        "tomorrow" => today.succ_opt()?,
        _ => {
            if let Ok(d) = chrono::NaiveDate::parse_from_str(&a, "%Y-%m-%d") {
                d
            } else {
                let w: Vec<&str> = a.split_whitespace().collect();
                let ["in", n, unit] = w[..] else { return None };
                let n: i64 = n.parse().ok()?;
                let days = match unit.trim_end_matches('s') {
                    "day" => n,
                    "week" => n * 7,
                    _ => return None,
                };
                today + chrono::Duration::days(days)
            }
        }
    };
    Some(d.format("%Y-%m-%d").to_string())
}

struct Api<'a> {
    app: &'a AppState,
    auth: &'a Auth,
}

impl Api<'_> {
    async fn call(&self, method: Method, uri: &str, body: Value) -> (bool, Value) {
        let (status, v) = call_as(self.app, self.auth, method, uri, body).await;
        (
            status.is_success() || status == axum::http::StatusCode::NOT_MODIFIED,
            v,
        )
    }
}

/// One API request in-process as `auth` (the same handlers, checks and side effects as a
/// client request).
pub async fn call_as(
    app: &AppState,
    auth: &Auth,
    method: Method,
    uri: &str,
    body: Value,
) -> (axum::http::StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(if body.is_null() {
            String::new()
        } else {
            body.to_string()
        }))
        .expect("request");
    req.extensions_mut().insert(auth.clone());
    let r = crate::api::router()
        .with_state(app.clone())
        .oneshot(req)
        .await
        .unwrap_or_else(|e| match e {});
    let status = r.status();
    let bytes = axum::body::to_bytes(r.into_body(), 16 << 20)
        .await
        .unwrap_or_default();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// Runs the commands on issue / MR `iid` as `auth`. Returns (`commands_changes`, `summary`).
pub async fn apply(
    app: &AppState,
    auth: &Auth,
    ctx: &ProjectCtx,
    kind: &str,
    iid: i64,
    cmds: &[(String, String)],
    head: Option<&str>,
) -> ApiResult<(Value, Vec<String>)> {
    let api = Api { app, auth };
    let Some(me) = ctx.user.clone() else {
        return Ok((json!({}), vec![]));
    };
    let path = if kind == "Issue" {
        "issues"
    } else {
        "merge_requests"
    };
    let base = format!("/api/v4/projects/{}/{path}/{iid}", ctx.id());
    let (_, current) = api.call(Method::GET, &base, Value::Null).await;
    let ids_of = |k: &str| -> Vec<i64> {
        current[k]
            .as_array()
            .map(|a| a.iter().filter_map(|u| u["id"].as_i64()).collect())
            .unwrap_or_default()
    };
    let (mut assignees, mut reviewers) = (ids_of("assignees"), ids_of("reviewers"));
    let mut update = Map::new();
    let mut summary = vec![];
    let mut later: Vec<(&str, String)> = vec![];
    let what = if kind == "Issue" {
        "issue"
    } else {
        "merge request"
    };
    let user_ids = |names: Vec<String>| async move {
        let mut out = vec![];
        for n in names {
            if let Ok(Some(u)) = crate::auth::user_by_username(app, &n).await {
                out.push((u.id, u.username));
            }
        }
        out
    };
    let label_names = |names: Vec<String>| async move {
        let mut out = vec![];
        for n in names {
            let ok: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT name FROM labels WHERE {} AND name = ? LIMIT 1",
                ctx.project.scope_sql("")
            )))
            .bind(&n)
            .fetch_optional(&app.db)
            .await
            .ok()
            .flatten();
            out.extend(ok);
        }
        out
    };
    for (cmd, args) in cmds {
        match cmd.as_str() {
            "assign" | "reassign" | "assign_reviewer" | "reviewer" | "request_review" => {
                let users = user_ids(usernames(args, &me.username)).await;
                if users.is_empty() {
                    continue;
                }
                let list = if cmd.contains("review") {
                    &mut reviewers
                } else {
                    &mut assignees
                };
                if cmd == "reassign" {
                    list.clear();
                }
                for (id, _) in &users {
                    if !list.contains(id) {
                        list.push(*id);
                    }
                }
                let key = if cmd.contains("review") {
                    "reviewer_ids"
                } else {
                    "assignee_ids"
                };
                update.insert(key.into(), json!(list));
                let names: Vec<String> = users.iter().map(|(_, n)| format!("@{n}")).collect();
                summary.push(if cmd.contains("review") {
                    format!("Requested a review from {}.", names.join(", "))
                } else {
                    format!("Assigned {}.", names.join(", "))
                });
            }
            "unassign" | "unassign_reviewer" | "remove_reviewer" => {
                let review = cmd != "unassign";
                let list = if review {
                    &mut reviewers
                } else {
                    &mut assignees
                };
                let users = user_ids(usernames(args, &me.username)).await;
                if args.trim().is_empty() {
                    list.clear();
                } else {
                    list.retain(|id| !users.iter().any(|(u, _)| u == id));
                }
                update.insert(
                    (if review {
                        "reviewer_ids"
                    } else {
                        "assignee_ids"
                    })
                    .into(),
                    json!(list),
                );
                summary.push(if review {
                    "Removed reviewers.".into()
                } else {
                    "Removed assignees.".into()
                });
            }
            "label" | "labels" => {
                let l = label_names(refs(args, '~')).await;
                if !l.is_empty() {
                    summary.push(format!("Added {} label{}.", tildes(&l), plural(&l)));
                    update.insert("add_labels".into(), json!(l.join(",")));
                }
            }
            "unlabel" | "remove_label" => {
                if args.trim().is_empty() {
                    update.insert("labels".into(), json!(""));
                    summary.push("Removed all labels.".into());
                } else {
                    let l = label_names(refs(args, '~')).await;
                    if !l.is_empty() {
                        summary.push(format!("Removed {} label{}.", tildes(&l), plural(&l)));
                        update.insert("remove_labels".into(), json!(l.join(",")));
                    }
                }
            }
            "relabel" => {
                let l = label_names(refs(args, '~')).await;
                if !l.is_empty() {
                    summary.push(format!(
                        "Replaced all labels with {} label{}.",
                        tildes(&l),
                        plural(&l)
                    ));
                    update.insert("labels".into(), json!(l.join(",")));
                }
            }
            "milestone" => {
                let title = refs(args, '%')
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| args.trim().to_string());
                let id: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT id FROM milestones WHERE {} AND title = ? ORDER BY project_id IS NULL LIMIT 1", ctx.project.scope_sql(""))))
                    .bind(&title)
                    .fetch_optional(&app.db)
                    .await?;
                if let Some(id) = id {
                    update.insert("milestone_id".into(), json!(id));
                    summary.push(format!("Set the milestone to %\"{title}\"."));
                }
            }
            "remove_milestone" => {
                update.insert("milestone_id".into(), json!(0));
                summary.push("Removed the milestone.".into());
            }
            "close" => {
                update.insert("state_event".into(), json!("close"));
                summary.push(format!("Closed this {what}."));
            }
            "reopen" => {
                update.insert("state_event".into(), json!("reopen"));
                summary.push(format!("Reopened this {what}."));
            }
            "title" if !args.is_empty() => {
                update.insert("title".into(), json!(args));
                summary.push(format!("Changed the title to \"{args}\"."));
            }
            "due" if kind == "Issue" => {
                if let Some(d) = due_date(args, chrono::Utc::now().date_naive()) {
                    summary.push(format!("Set the due date to {d}."));
                    update.insert("due_date".into(), json!(d));
                }
            }
            "remove_due_date" if kind == "Issue" => {
                update.insert("due_date".into(), Value::Null);
                summary.push("Removed the due date.".into());
            }
            "lock" | "unlock" => {
                update.insert("discussion_locked".into(), json!(cmd == "lock"));
                summary.push(if cmd == "lock" {
                    "Locked the discussion.".into()
                } else {
                    "Unlocked the discussion.".into()
                });
            }
            "draft" | "wip" | "ready" => {
                update.insert("draft".into(), json!(cmd != "ready"));
                summary.push(if cmd == "ready" {
                    "Marked this merge request as ready.".into()
                } else {
                    "Marked this merge request as a draft.".into()
                });
            }
            "target_branch" if !args.is_empty() => {
                update.insert("target_branch".into(), json!(args));
                summary.push(format!("Set target branch to {args}."));
            }
            "todo" | "done" | "approve" | "unapprove" | "react" | "award" | "relate"
            | "unrelate" | "blocks" | "blocked_by" | "duplicate" | "merge" | "rebase" => {
                later.push((cmd.as_str(), args.clone()));
            }
            _ => {}
        }
    }
    let mut changes = Value::Object(update.clone());
    if !update.is_empty() {
        let (ok, v) = api.call(Method::PUT, &base, Value::Object(update)).await;
        if !ok {
            summary.clear();
            changes = json!({});
            tracing::debug!(error = %v, "quick action update refused");
        }
    }
    for (cmd, args) in later {
        let (ok, line) = match cmd {
            "todo" => (
                api.call(Method::POST, &format!("{base}/todo"), json!({}))
                    .await
                    .0,
                "Added a to-do.".to_string(),
            ),
            "done" => {
                let nid = current["id"].as_i64().unwrap_or(0);
                crate::api::resolve_todos(app, me.id, kind, nid).await?;
                (true, "Marked to-do as done.".into())
            }
            "approve" => (
                api.call(Method::POST, &format!("{base}/approve"), json!({}))
                    .await
                    .0,
                "Approved the current merge request.".into(),
            ),
            "unapprove" => (
                api.call(Method::POST, &format!("{base}/unapprove"), json!({}))
                    .await
                    .0,
                "Unapproved the current merge request.".into(),
            ),
            "merge" => {
                let body = json!({"auto_merge": true, "sha": head});
                let (ok, v) = api.call(Method::PUT, &format!("{base}/merge"), body).await;
                if !ok {
                    // Whoever asked must not take it for merged.
                    let why = v["message"].as_str().unwrap_or("the request was refused");
                    summary.push(format!("Did not merge: {why}."));
                }
                (
                    ok,
                    "Merged this merge request, or scheduled it to merge when the pipeline succeeds."
                        .into(),
                )
            }
            "rebase" => (
                api.call(Method::PUT, &format!("{base}/rebase"), json!({}))
                    .await
                    .0,
                "Scheduled a rebase of the source branch.".into(),
            ),
            "react" | "award" => {
                let name = args.trim().trim_matches(':').to_string();
                (
                    api.call(
                        Method::POST,
                        &format!("{base}/award_emoji"),
                        json!({"name": name}),
                    )
                    .await
                    .0,
                    format!("Toggled :{name}: emoji award."),
                )
            }
            "unrelate" => {
                let (_, links) = api
                    .call(Method::GET, &format!("{base}/links"), Value::Null)
                    .await;
                let mut done = true;
                for (proj, n) in issue_refs(&args, ctx.id()) {
                    let pid = crate::perm::find_project(app, &proj).await?.map(|p| p.id);
                    let hit =
                        links.as_array().into_iter().flatten().find(|l| {
                            l["iid"].as_i64() == Some(n) && l["project_id"].as_i64() == pid
                        });
                    match hit {
                        Some(l) => {
                            done &= api
                                .call(
                                    Method::DELETE,
                                    &format!("{base}/links/{}", l["issue_link_id"]),
                                    Value::Null,
                                )
                                .await
                                .0
                        }
                        None => done = false,
                    }
                }
                (done, format!("Removed the relation with {args}."))
            }
            _ => {
                // relate, blocks, blocked_by, duplicate
                let link_type = match cmd {
                    "blocks" => "blocks",
                    "blocked_by" => "is_blocked_by",
                    _ => "relates_to",
                };
                let mut done = true;
                for (proj, n) in issue_refs(&args, ctx.id()) {
                    let body = json!({"target_project_id": proj, "target_issue_iid": n, "link_type": link_type});
                    let (ok, v) = api.call(Method::POST, &format!("{base}/links"), body).await;
                    // An existing link is fine for /duplicate.
                    done &= ok || (cmd == "duplicate" && v["message"] == crate::api::links::EXISTS);
                }
                if done && cmd == "duplicate" {
                    let nid = current["id"].as_i64().unwrap_or(0);
                    crate::api::notes::system_note(
                        app,
                        ctx.id(),
                        "Issue",
                        nid,
                        me.id,
                        &format!("marked this issue as a duplicate of {args}"),
                    )
                    .await?;
                    api.call(Method::PUT, &base, json!({"state_event": "close"}))
                        .await;
                }
                let line = match cmd {
                    "blocks" => format!("Marked this issue as blocking {args}."),
                    "blocked_by" => format!("Marked this issue as blocked by {args}."),
                    "duplicate" => format!("Closed this issue. Marked as duplicate of {args}."),
                    _ => format!("Marked this issue as related to {args}."),
                };
                (done, line)
            }
        };
        if ok {
            summary.push(line);
            changes[format!("{cmd}_event")] = json!(true);
        }
    }
    Ok((changes, summary))
}

fn tildes(l: &[String]) -> String {
    l.iter()
        .map(|n| format!("~\"{n}\""))
        .collect::<Vec<_>>()
        .join(" ")
}

fn plural(l: &[String]) -> &'static str {
    if l.len() == 1 { "" } else { "s" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsing() {
        assert_eq!(usernames("@a me, @b x", "z"), ["a", "z", "b"]);
        assert_eq!(
            refs(r#"~bug ~"needs review" ~prio::high"#, '~'),
            ["bug", "needs review", "prio::high"]
        );
        assert_eq!(
            issue_refs("#3 grp/proj#4 https://h/a/b/-/issues/7", 9),
            [
                ("9".to_string(), 3),
                ("grp/proj".to_string(), 4),
                ("a/b".to_string(), 7)
            ]
        );
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        assert_eq!(due_date("in 2 weeks", today).as_deref(), Some("2026-12-24"));
        assert_eq!(due_date("tomorrow", today).as_deref(), Some("2026-12-11"));
        assert_eq!(due_date("2027-01-02", today).as_deref(), Some("2027-01-02"));
        assert_eq!(due_date("someday", today), None);
    }
}
