//! Linked issues (`relates_to`, `blocks`, `is_blocked_by`) and the merge requests related to an
//! issue (SPEC-EVOLUTIVA E1.7).

use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

use super::issues::{IssueRow, issue_entity};
use super::notes::system_note;
use crate::auth::Auth;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::models::{Project, User};
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    let i = "/api/v4/projects/{id}/issues/{iid}";
    Router::new()
        .route(&format!("{i}/links"), get(list).post(create))
        .route(&format!("{i}/links/{{link_id}}"), get(show).delete(remove))
        .route(&format!("{i}/related_merge_requests"), get(related_mrs))
        .route(&format!("{i}/closed_by"), get(closed_by))
        .route("/-/projects/{id}/blocked_issues", get(blocked_issues))
}

/// The error for issues that are linked already.
pub const EXISTS: &str = "Issue(s) already assigned";

#[derive(sqlx::FromRow)]
struct LinkRow {
    id: i64,
    source_id: i64,
    target_id: i64,
    link_type: String,
    created_at: String,
    updated_at: String,
}

async fn issue(app: &App, ctx: &ProjectCtx, iid: i64) -> ApiResult<IssueRow> {
    sqlx::query_as("SELECT * FROM issues WHERE project_id = ? AND iid = ?")
        .bind(ctx.id())
        .bind(iid)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Issue"))
}

async fn issue_by_id(app: &App, id: i64) -> ApiResult<(Project, IssueRow)> {
    let i: IssueRow = sqlx::query_as("SELECT * FROM issues WHERE id = ?")
        .bind(id)
        .fetch_one(&app.db)
        .await?;
    let p = crate::events::load_project(app, i.project_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Project"))?;
    Ok((p, i))
}

/// `#iid` within the same project, `path#iid` across projects.
fn reference(from: &Project, to: &Project, iid: i64) -> String {
    if from.id == to.id {
        format!("#{iid}")
    } else {
        format!("{}#{iid}", to.full_path())
    }
}

/// `reference` for a note on an issue of `from`, whose readers may not see `to`.
fn note_reference(from: &Project, to: &Project, iid: i64) -> String {
    let seen =
        to.visibility == "public" || (to.visibility == "internal" && from.visibility != "public");
    if from.id == to.id || seen {
        reference(from, to, iid)
    } else {
        "an issue in another project".into()
    }
}

/// Link type as seen from `issue_id`.
fn seen_from(l: &LinkRow, issue_id: i64) -> &'static str {
    match (l.link_type.as_str(), l.source_id == issue_id) {
        ("blocks", true) => "blocks",
        ("blocks", false) => "is_blocked_by",
        _ => "relates_to",
    }
}

/// Links `source` to `target` as Reporter of the source project and member of the target's (the link
/// and its note show there), with system notes on both (also used by quick actions). `kind` is `relates_to`, `blocks` or `is_blocked_by`.
pub async fn link(
    app: &App,
    ctx: &ProjectCtx,
    user: &User,
    source: &IssueRow,
    target_ctx: &ProjectCtx,
    target: &IssueRow,
    kind: &str,
) -> ApiResult<i64> {
    ctx.require(crate::models::REPORTER)?;
    target_ctx.require(crate::models::GUEST)?;
    if source.id == target.id {
        return Err(ApiError::bad_request("Cannot link an issue to itself"));
    }
    let (from, to, stored) = match kind {
        "relates_to" => (source.id, target.id, "relates_to"),
        "blocks" => (source.id, target.id, "blocks"),
        "is_blocked_by" => (target.id, source.id, "blocks"),
        _ => return Err(ApiError::param("link_type does not have a valid value")),
    };
    let exists: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM issue_links WHERE (source_id = ?1 AND target_id = ?2) OR (source_id = ?2 AND target_id = ?1)",
    )
    .bind(from)
    .bind(to)
    .fetch_optional(&app.db)
    .await?;
    if exists.is_some() {
        return Err(ApiError::conflict(EXISTS));
    }
    let now = db::now();
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO issue_links (source_id, target_id, link_type, created_at, updated_at) VALUES (?,?,?,?,?) RETURNING id",
    )
    .bind(from)
    .bind(to)
    .bind(stored)
    .bind(&now)
    .bind(&now)
    .fetch_one(&app.db)
    .await?;
    let (sp, tp) = (&ctx.project, &target_ctx.project);
    let (fwd, back) = match kind {
        "blocks" => ("blocking", "blocked by"),
        "is_blocked_by" => ("blocked by", "blocking"),
        _ => ("related to", "related to"),
    };
    system_note(
        app,
        sp.id,
        "Issue",
        source.id,
        user.id,
        &format!(
            "marked this issue as {fwd} {}",
            note_reference(sp, tp, target.iid)
        ),
    )
    .await?;
    system_note(
        app,
        tp.id,
        "Issue",
        target.id,
        user.id,
        &format!(
            "marked this issue as {back} {}",
            note_reference(tp, sp, source.iid)
        ),
    )
    .await?;
    Ok(id)
}

/// Removes the link between two issues (quick action `/unrelate`), with system notes.
pub async fn unlink(app: &App, ctx: &ProjectCtx, user: &User, link_id: i64) -> ApiResult<()> {
    ctx.require(crate::models::REPORTER)?;
    let l: LinkRow = sqlx::query_as("SELECT * FROM issue_links WHERE id = ?")
        .bind(link_id)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Issue Link"))?;
    sqlx::query("DELETE FROM issue_links WHERE id = ?")
        .bind(l.id)
        .execute(&app.db)
        .await?;
    let (sp, si) = issue_by_id(app, l.source_id).await?;
    let (tp, ti) = issue_by_id(app, l.target_id).await?;
    system_note(
        app,
        sp.id,
        "Issue",
        si.id,
        user.id,
        &format!(
            "removed the relation with {}",
            note_reference(&sp, &tp, ti.iid)
        ),
    )
    .await?;
    system_note(
        app,
        tp.id,
        "Issue",
        ti.id,
        user.id,
        &format!(
            "removed the relation with {}",
            note_reference(&tp, &sp, si.iid)
        ),
    )
    .await?;
    Ok(())
}

/// Links of an issue, as (link, other issue's project, other issue), skipping issues the caller cannot see.
async fn links_of(
    app: &App,
    auth: &Auth,
    issue_id: i64,
) -> ApiResult<Vec<(LinkRow, Project, IssueRow)>> {
    let rows: Vec<LinkRow> = sqlx::query_as(
        "SELECT * FROM issue_links WHERE source_id = ?1 OR target_id = ?1 ORDER BY id",
    )
    .bind(issue_id)
    .fetch_all(&app.db)
    .await?;
    let mut out = vec![];
    for l in rows {
        let other = if l.source_id == issue_id {
            l.target_id
        } else {
            l.source_id
        };
        let (p, i) = issue_by_id(app, other).await?;
        if perm::ctx_for(app, auth, p.clone()).await.is_ok() {
            out.push((l, p, i));
        }
    }
    Ok(out)
}

async fn list(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let me = issue(&app, &ctx, iid).await?;
    let mut out = vec![];
    for (l, p, i) in links_of(&app, &auth, me.id).await? {
        let mut v = issue_entity(&app, &p, &i).await?;
        v["issue_link_id"] = json!(l.id);
        v["link_type"] = json!(seen_from(&l, me.id));
        v["link_created_at"] = json!(l.created_at);
        v["link_updated_at"] = json!(l.updated_at);
        out.push(v);
    }
    Ok(Json(Value::Array(out)))
}

/// 404 when the caller cannot see the issue on the other side, which `list` leaves out.
async fn link_json(app: &App, auth: &Auth, l: &LinkRow, from: i64) -> ApiResult<Value> {
    let (sp, si) = issue_by_id(app, l.source_id).await?;
    let (tp, ti) = issue_by_id(app, l.target_id).await?;
    let other = if l.source_id == from { &tp } else { &sp };
    perm::ctx_for(app, auth, other.clone())
        .await
        .map_err(|_| ApiError::not_found("Issue Link"))?;
    let (a, b) = if l.source_id == from {
        (
            issue_entity(app, &sp, &si).await?,
            issue_entity(app, &tp, &ti).await?,
        )
    } else {
        (
            issue_entity(app, &tp, &ti).await?,
            issue_entity(app, &sp, &si).await?,
        )
    };
    Ok(json!({"source_issue": a, "target_issue": b, "link_type": seen_from(l, from)}))
}

async fn create(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
    p: crate::params::Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let user = ctx.user()?.clone();
    let source = issue(&app, &ctx, iid).await?;
    let target_project = p.req("target_project_id")?;
    let target_ctx = perm::project_ctx(&app, &auth, &target_project).await?;
    let target_iid = p
        .i64("target_issue_iid")?
        .ok_or_else(|| ApiError::param("target_issue_iid is missing"))?;
    let target = issue(&app, &target_ctx, target_iid).await?;
    let kind = p.str("link_type").unwrap_or_else(|| "relates_to".into());
    let lid = link(&app, &ctx, &user, &source, &target_ctx, &target, &kind).await?;
    let l: LinkRow = sqlx::query_as("SELECT * FROM issue_links WHERE id = ?")
        .bind(lid)
        .fetch_one(&app.db)
        .await?;
    Ok(super::created(link_json(&app, &auth, &l, source.id).await?))
}

async fn find(
    app: &App,
    ctx: &ProjectCtx,
    iid: i64,
    link_id: i64,
) -> ApiResult<(IssueRow, LinkRow)> {
    let me = issue(app, ctx, iid).await?;
    let l: LinkRow = sqlx::query_as(
        "SELECT * FROM issue_links WHERE id = ?1 AND (source_id = ?2 OR target_id = ?2)",
    )
    .bind(link_id)
    .bind(me.id)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found("Issue Link"))?;
    Ok((me, l))
}

async fn show(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid, link_id)): Path<(String, i64, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let (me, l) = find(&app, &ctx, iid, link_id).await?;
    Ok(Json(link_json(&app, &auth, &l, me.id).await?))
}

async fn remove(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid, link_id)): Path<(String, i64, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let user = ctx.user()?.clone();
    let (me, l) = find(&app, &ctx, iid, link_id).await?;
    let v = link_json(&app, &auth, &l, me.id).await?;
    let other = if l.source_id == me.id {
        l.target_id
    } else {
        l.source_id
    };
    let (p, _) = issue_by_id(&app, other).await?;
    perm::ctx_for(&app, &auth, p)
        .await?
        .require(crate::models::GUEST)?;
    unlink(&app, &ctx, &user, l.id).await?;
    Ok(Json(v))
}

/// MRs of the project whose description or comments mention `#iid` (`closing`: whose
/// description closes it when merged), newest first, at most 100.
async fn mrs_for(app: &App, ctx: &ProjectCtx, iid: i64, closing: bool) -> ApiResult<Vec<Value>> {
    ctx.require_code()?;
    let like = format!("%#{iid}%");
    let mut texts: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT id, iid, description FROM merge_requests WHERE project_id = ? AND description LIKE ?",
    )
    .bind(ctx.id())
    .bind(&like)
    .fetch_all(&app.db)
    .await?;
    if !closing {
        texts.extend(
            sqlx::query_as::<_, (i64, i64, String)>(
                "SELECT m.id, m.iid, n.body FROM notes n JOIN merge_requests m ON m.id = n.noteable_id \
                 WHERE n.noteable_type = 'MergeRequest' AND n.system = 0 AND m.project_id = ? AND n.body LIKE ?",
            )
            .bind(ctx.id())
            .bind(&like)
            .fetch_all(&app.db)
            .await?,
        );
    }
    let mention = regex::Regex::new(&format!(r"(^|[^\w/&!])#{iid}\b")).expect("regex");
    let mut hits: Vec<(i64, i64)> = texts
        .iter()
        .filter(|(_, _, t)| {
            if closing {
                crate::markdown::closing_issue_refs(t).contains(&iid)
            } else {
                mention.is_match(t)
            }
        })
        .map(|(id, miid, _)| (*id, *miid))
        .collect();
    hits.sort_unstable_by(|a, b| b.cmp(a));
    hits.dedup();
    let mut out = vec![];
    for (_, miid) in hits.into_iter().take(100) {
        out.push(super::mrs::mr_json(app, ctx, miid, false).await?);
    }
    Ok(out)
}

async fn related_mrs(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    issue(&app, &ctx, iid).await?;
    Ok(Json(Value::Array(mrs_for(&app, &ctx, iid, false).await?)))
}

async fn closed_by(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    issue(&app, &ctx, iid).await?;
    let all = mrs_for(&app, &ctx, iid, true).await?;
    Ok(Json(Value::Array(
        all.into_iter().filter(|m| m["state"] != "closed").collect(),
    )))
}

/// `GET /-/projects/:id/blocked_issues`: iids of the project's open issues blocked by an open issue.
async fn blocked_issues(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let iids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT i.iid FROM issues i JOIN issue_links l ON l.target_id = i.id AND l.link_type = 'blocks' \
         JOIN issues b ON b.id = l.source_id WHERE i.project_id = ? AND i.state = 'opened' AND b.state = 'opened' ORDER BY i.iid",
    )
    .bind(ctx.id())
    .fetch_all(&app.db)
    .await?;
    Ok(Json(json!({"iids": iids})))
}

/// Number of open issues an issue blocks (`blocking_issues_count`).
pub async fn blocking_count(app: &App, issue_id: i64) -> ApiResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT COUNT(*) FROM issue_links l JOIN issues t ON t.id = l.target_id WHERE l.source_id = ? AND l.link_type = 'blocks' AND t.state = 'opened'",
    )
    .bind(issue_id)
    .fetch_one(&app.db)
    .await?)
}
