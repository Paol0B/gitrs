//! Approval rules and CODEOWNERS (SPEC-EVOLUTIVA E3.4).

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

use super::mrs::{MrRow, load};
use crate::auth::Auth;
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::git::repo;
use crate::models::{MAINTAINER, Namespace, Project, User};
use crate::params::Params;
use crate::perm;
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v4/projects/{id}/approval_rules",
            get(list).post(create),
        )
        .route(
            "/api/v4/projects/{id}/approval_rules/{rid}",
            get(show).put(update).delete(remove),
        )
        .route(
            "/api/v4/projects/{id}/merge_requests/{iid}/approval_state",
            get(approval_state),
        )
        .route("/-/projects/{id}/code_owners", get(code_owners))
}

// ---- CODEOWNERS ----

/// Files gitrs reads CODEOWNERS from, first found wins.
const CODEOWNERS: &[&str] = &["CODEOWNERS", "docs/CODEOWNERS", ".gitlab/CODEOWNERS"];

#[derive(Debug, PartialEq)]
pub struct Section {
    pub name: String,
    pub optional: bool,
    pub approvals: i64,
    pub entries: Vec<(String, Vec<String>)>,
}

/// Patterns plus owners a CODEOWNERS file may hold (default owners count once per entry).
const MAX_OWNERSHIP: usize = 20_000;
/// Matching a pattern takes up to its length times the length of the path.
const MAX_PATTERN: usize = 1024;
const MAX_PATH: usize = 4096;
const MATCH_TIME: std::time::Duration = std::time::Duration::from_secs(10);
/// Matching keeps at most this many of the blocking threads that every repository read needs.
static MATCHING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// Parses CODEOWNERS: `pattern owner…` lines, `[Section]`, optional `^[Section]`, `[Section][N]`
/// and default owners after a section header.
pub fn parse_codeowners(text: &str) -> Result<Vec<Section>, String> {
    let mut left = MAX_OWNERSHIP;
    let mut out = vec![Section {
        name: "codeowners".into(),
        optional: false,
        approvals: 1,
        entries: vec![],
    }];
    let mut defaults: Vec<String> = vec![];
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (optional, rest) = match line.strip_prefix('^') {
            Some(r) if r.starts_with('[') => (true, r),
            _ => (false, line),
        };
        if let Some(r) = rest.strip_prefix('[')
            && let Some(end) = r.find(']')
        {
            let name = r[..end].trim().to_string();
            let mut after = &r[end + 1..];
            let mut approvals = 1;
            if let Some(a) = after.strip_prefix('[')
                && let Some(e) = a.find(']')
            {
                approvals = a[..e].trim().parse().unwrap_or(1).max(1);
                after = &a[e + 1..];
            }
            defaults = after.split_whitespace().map(str::to_string).collect();
            out.push(Section {
                name,
                optional,
                approvals,
                entries: vec![],
            });
            continue;
        }
        // Escaped spaces belong to the pattern.
        let mut pattern = String::new();
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' if chars.peek() == Some(&' ') => {
                    pattern.push(' ');
                    chars.next();
                }
                c if c.is_whitespace() => break,
                c => pattern.push(c),
            }
        }
        if pattern.len() > MAX_PATTERN {
            return Err(format!(
                "CODEOWNERS has a pattern longer than {MAX_PATTERN} bytes"
            ));
        }
        let owners: Vec<String> = chars
            .collect::<String>()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let cost = 1 + if owners.is_empty() {
            defaults.len()
        } else {
            owners.len()
        };
        // An error, not a shorter list: the last match wins, so a cut would drop protections.
        left = left
            .checked_sub(cost)
            .ok_or_else(|| format!("CODEOWNERS has more than {MAX_OWNERSHIP} entries"))?;
        let owners = if owners.is_empty() {
            defaults.clone()
        } else {
            owners
        };
        out.last_mut()
            .expect("section")
            .entries
            .push((pattern, owners));
    }
    out.retain(|s| !s.entries.is_empty());
    Ok(out)
}

/// gitignore-like matching of a CODEOWNERS pattern against a repository path: a leading `/`
/// anchors to the root, a trailing `/` covers the directory's content, a pattern without `/`
/// matches a name at any depth, `*` stays within a component, `**` crosses them.
pub fn pattern_matches(pattern: &str, path: &str) -> bool {
    let dir = pattern.ends_with('/');
    let core = pattern.trim_start_matches('/').trim_end_matches('/');
    if core.is_empty() {
        return pattern == "/" || pattern == "*";
    }
    let anchored = pattern.starts_with('/') || core.contains('/');
    let literal = core.split(['*', '?']).next().unwrap_or("");
    if anchored && !path.starts_with(literal) {
        return false;
    }
    let path: Vec<char> = path.chars().collect();
    // `at[i]`: the pattern read so far can match the first `i` characters of the path.
    let mut at: Vec<bool> = (0..=path.len())
        .map(|i| i == 0 || (!anchored && path[i - 1] == '/'))
        .collect();
    let mut cs = core.chars().peekable();
    while let Some(c) = cs.next() {
        let deep = c == '*' && cs.next_if_eq(&'*').is_some();
        let dirs = deep && cs.next_if_eq(&'/').is_some();
        let mut next = vec![false; at.len()];
        let mut seen = false;
        for i in 0..at.len() {
            let before = i.checked_sub(1).map(|j| path[j]);
            seen |= at[i];
            next[i] = match c {
                // `**/`: nothing, or any directories.
                '*' if dirs => at[i] || (seen && before == Some('/')),
                '*' if deep => seen,
                '*' => at[i] || (i > 0 && next[i - 1] && before != Some('/')),
                '?' => i > 0 && at[i - 1] && before != Some('/'),
                c => i > 0 && at[i - 1] && before == Some(c),
            };
        }
        if !next.contains(&true) {
            return false;
        }
        at = next;
    }
    (0..path.len()).any(|i| at[i] && path[i] == '/') || (!dir && at[path.len()])
}

/// The owners of `path` in a section: the last matching entry wins.
pub fn owners_in<'a>(section: &'a Section, path: &str) -> Option<&'a [String]> {
    section
        .entries
        .iter()
        .rev()
        .find(|(p, _)| pattern_matches(p, path))
        .map(|(_, o)| o.as_slice())
}

async fn read_codeowners(
    app: &App,
    project_id: i64,
    commit: gix::ObjectId,
) -> ApiResult<Vec<Section>> {
    app.repos
        .with(app.cfg.repo_path(project_id), move |r| {
            for f in CODEOWNERS {
                if let Some(m) = repo::blob_meta(r, commit, f)?
                    && m.size <= 1 << 20
                {
                    return parse_codeowners(&String::from_utf8_lossy(&repo::read_blob(r, m.id)?))
                        .map_err(ApiError::bad_request);
                }
            }
            Ok(vec![])
        })
        .await
}

/// Users who may approve, each with the group they were named through (None: named directly).
pub type Named = Vec<(User, Option<i64>)>;

fn users(n: &Named) -> Vec<User> {
    let mut out: Vec<User> = vec![];
    for (u, _) in n {
        if !out.iter().any(|x| x.id == u.id) {
            out.push(u.clone());
        }
    }
    out
}

/// Those of `n` the caller may know about, and whether some group stays hidden: who is in a private
/// group is shown only to those who see the group.
async fn shown(app: &App, auth: &Auth, n: &Named) -> ApiResult<(Vec<User>, bool)> {
    let groups: BTreeSet<i64> = n.iter().filter_map(|(_, g)| *g).collect();
    let mut visible = BTreeSet::new();
    for g in &groups {
        if group_visible(app, auth, *g).await?.is_some() {
            visible.insert(*g);
        }
    }
    let hidden = visible.len() < groups.len();
    let n = n
        .iter()
        .filter(|(_, g)| g.is_none_or(|g| visible.contains(&g)))
        .cloned()
        .collect();
    Ok((users(&n), hidden))
}

/// The group, if the caller sees it.
async fn group_visible(app: &App, auth: &Auth, id: i64) -> ApiResult<Option<Namespace>> {
    let g = perm::find_namespace(app, &id.to_string())
        .await?
        .filter(Namespace::is_group);
    Ok(match g {
        Some(g) => perm::group_ctx_for(app, auth, g)
            .await
            .ok()
            .map(|c| c.group),
        None => None,
    })
}

/// Users named by owners: `@username`, email, `@group` (its direct Developers and above, E6.1).
async fn owner_users(app: &App, owners: &BTreeSet<String>) -> ApiResult<Named> {
    let emails: BTreeSet<String> = owners
        .iter()
        .filter(|o| !o.starts_with('@') && o.contains('@'))
        .map(|o| o.to_lowercase())
        .collect();
    let mut out: Named = entities::users_by_emails(app, &emails)
        .await?
        .into_values()
        .map(|u| (u, None))
        .collect();
    for o in owners.iter().filter_map(|o| o.strip_prefix('@')) {
        match crate::auth::user_by_username(app, o).await? {
            Some(u) => out.push((u, None)),
            None => {
                if let Some(g) = perm::find_namespace(app, o).await?.filter(|n| n.is_group()) {
                    let members = group_developers(app, g.id).await?;
                    out.extend(members.into_iter().map(|u| (u, Some(g.id))));
                }
            }
        }
    }
    Ok(out)
}

/// Direct members of a group with Developer or more.
async fn group_developers(app: &App, group_id: i64) -> ApiResult<Vec<User>> {
    Ok(sqlx::query_as(
        "SELECT u.* FROM users u JOIN group_members gm ON gm.user_id = u.id WHERE gm.namespace_id = ? AND gm.access_level >= 30 \
         AND (gm.expires_at IS NULL OR gm.expires_at > date('now')) ORDER BY u.id",
    )
    .bind(group_id)
    .fetch_all(&app.db)
    .await?)
}

/// `GET /-/projects/:id/code_owners?ref=&path=`: the code owners of a file, per section.
async fn code_owners(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    let commit = super::repository::resolve(&app, &ctx, p.text("ref")).await?;
    let path = p.req("path")?;
    let mut out = vec![];
    let sections = read_codeowners(&app, ctx.id(), commit).await?;
    for (s, (owners, _)) in touched(sections, vec![path]).await? {
        let (users, _) = shown(&app, &auth, &owner_users(&app, &owners).await?).await?;
        out.push(
            json!({"section": s.name, "optional": s.optional, "owners": owners,
                "users": users.iter().map(|u| entities::user_basic(&app, u)).collect::<Vec<_>>()}),
        );
    }
    Ok(Json(json!({"sections": out})))
}

// ---- Rules ----

#[derive(sqlx::FromRow)]
struct RuleRow {
    id: i64,
    name: String,
    rule_type: String,
    approvals_required: i64,
}

/// The approvers of a rule: its users and the Developers+ of its groups.
async fn rule_users(app: &App, rule_id: i64) -> ApiResult<Named> {
    let direct: Vec<User> = sqlx::query_as(
        "SELECT u.* FROM users u JOIN approval_rule_users r ON r.user_id = u.id WHERE r.rule_id = ? ORDER BY u.id",
    )
    .bind(rule_id)
    .fetch_all(&app.db)
    .await?;
    let mut out: Named = direct.into_iter().map(|u| (u, None)).collect();
    for g in rule_groups(app, rule_id).await? {
        let members = group_developers(app, g).await?;
        out.extend(members.into_iter().map(|u| (u, Some(g))));
    }
    Ok(out)
}

async fn rule_groups(app: &App, rule_id: i64) -> ApiResult<Vec<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT group_id FROM approval_rule_groups WHERE rule_id = ? ORDER BY group_id",
    )
    .bind(rule_id)
    .fetch_all(&app.db)
    .await?)
}

async fn rule_branches(
    app: &App,
    rule_id: i64,
) -> ApiResult<Vec<crate::git::hooks::ProtectedBranch>> {
    Ok(sqlx::query_as(
        "SELECT b.id, b.name, b.push_access_level, b.merge_access_level, b.allow_force_push, b.code_owner_approval_required \
         FROM protected_branches b JOIN approval_rule_branches r ON r.protected_branch_id = b.id WHERE r.rule_id = ?",
    )
    .bind(rule_id)
    .fetch_all(&app.db)
    .await?)
}

async fn rule_json(app: &App, auth: &Auth, r: &RuleRow) -> ApiResult<Value> {
    let (users, _) = shown(app, auth, &rule_users(app, r.id).await?).await?;
    let users: Vec<Value> = users.iter().map(|u| entities::user_basic(app, u)).collect();
    let mut groups = vec![];
    let mut hidden = false;
    for g in rule_groups(app, r.id).await? {
        let Some(n) = group_visible(app, auth, g).await? else {
            hidden = true;
            continue;
        };
        groups.push(json!({"id": n.id, "name": n.name, "path": n.path, "full_path": n.full_path, "avatar_url": crate::avatars::group_url(app, &n),
                "web_url": entities::namespace_url(app, "group", &n.full_path)}));
    }
    let branches: Vec<Value> = rule_branches(app, r.id)
        .await?
        .iter()
        .map(|b| json!({"id": b.id, "name": b.name}))
        .collect();
    Ok(json!({
        "id": r.id, "name": r.name, "rule_type": r.rule_type, "approvals_required": r.approvals_required,
        "eligible_approvers": users, "users": users, "groups": groups,
        "contains_hidden_groups": hidden, "protected_branches": branches, "applies_to_all_protected_branches": false,
    }))
}

async fn find(app: &App, project_id: i64, rid: i64) -> ApiResult<RuleRow> {
    sqlx::query_as("SELECT id, name, rule_type, approvals_required FROM approval_rules WHERE id = ? AND project_id = ?")
        .bind(rid)
        .bind(project_id)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Approval Rule"))
}

async fn list(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    let rows: Vec<RuleRow> = sqlx::query_as("SELECT id, name, rule_type, approvals_required FROM approval_rules WHERE project_id = ? ORDER BY id")
        .bind(ctx.id())
        .fetch_all(&app.db)
        .await?;
    let mut out = vec![];
    for r in &rows {
        out.push(rule_json(&app, &auth, r).await?);
    }
    Ok(Json(Value::Array(out)))
}

async fn show(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, rid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    Ok(Json(
        rule_json(&app, &auth, &find(&app, ctx.id(), rid).await?).await?,
    ))
}

/// Writes users, groups and protected branches of a rule (validated against the project). A group
/// must be one the caller sees, or one the rule already has (a full update keeps hidden ones).
async fn set_members(
    app: &App,
    auth: &Auth,
    project: &Project,
    rid: i64,
    p: &Params,
) -> ApiResult<()> {
    let had = rule_groups(app, rid).await?;
    let groups = p.ids("group_ids")?.unwrap_or_default();
    for g in &groups {
        if !had.contains(g) && group_visible(app, auth, *g).await?.is_none() {
            return Err(ApiError::not_found("Group"));
        }
    }
    let mut tx = app.db.begin().await?;
    if p.has("user_ids") || p.has("usernames") {
        sqlx::query("DELETE FROM approval_rule_users WHERE rule_id = ?")
            .bind(rid)
            .execute(&mut *tx)
            .await?;
        let mut ids = p.ids("user_ids")?.unwrap_or_default();
        for n in p.list("usernames").unwrap_or_default() {
            ids.push(
                crate::auth::user_by_username(app, &n)
                    .await?
                    .ok_or_else(|| ApiError::not_found("User"))?
                    .id,
            );
        }
        for uid in ids {
            sqlx::query(
                "INSERT OR IGNORE INTO approval_rule_users (rule_id, user_id) VALUES (?,?)",
            )
            .bind(rid)
            .bind(uid)
            .execute(&mut *tx)
            .await?;
        }
    }
    if p.has("group_ids") {
        sqlx::query("DELETE FROM approval_rule_groups WHERE rule_id = ?")
            .bind(rid)
            .execute(&mut *tx)
            .await?;
        for g in groups {
            sqlx::query(
                "INSERT OR IGNORE INTO approval_rule_groups (rule_id, group_id) VALUES (?,?)",
            )
            .bind(rid)
            .bind(g)
            .execute(&mut *tx)
            .await?;
        }
    }
    if p.has("protected_branch_ids") {
        sqlx::query("DELETE FROM approval_rule_branches WHERE rule_id = ?")
            .bind(rid)
            .execute(&mut *tx)
            .await?;
        for b in p.ids("protected_branch_ids")?.unwrap_or_default() {
            let ok: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM protected_branches WHERE id = ? AND project_id = ?",
            )
            .bind(b)
            .bind(project.id)
            .fetch_optional(&mut *tx)
            .await?;
            ok.ok_or_else(|| ApiError::not_found("Protected Branch"))?;
            sqlx::query(
                "INSERT INTO approval_rule_branches (rule_id, protected_branch_id) VALUES (?,?)",
            )
            .bind(rid)
            .bind(b)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

async fn create(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let rule_type = p.str("rule_type").unwrap_or_else(|| "regular".into());
    if !matches!(rule_type.as_str(), "regular" | "any_approver") {
        return Err(ApiError::param("rule_type does not have a valid value"));
    }
    let required = p
        .i64("approvals_required")?
        .ok_or_else(|| ApiError::param("approvals_required is missing"))?;
    if required < 0 {
        return Err(ApiError::validation(
            "approvals_required",
            "must be greater than or equal to 0",
        ));
    }
    let now = db::now();
    let rid: Option<i64> = sqlx::query_scalar(
        "INSERT INTO approval_rules (project_id, name, rule_type, approvals_required, created_at, updated_at) VALUES (?,?,?,?,?,?) \
         ON CONFLICT DO NOTHING RETURNING id",
    )
    .bind(ctx.id())
    .bind(p.req("name")?.trim())
    .bind(&rule_type)
    .bind(required)
    .bind(&now)
    .bind(&now)
    .fetch_optional(&app.db)
    .await?;
    let rid = rid.ok_or_else(|| ApiError::validation("name", "has already been taken"))?;
    if let Err(e) = set_members(&app, &auth, &ctx.project, rid, &p).await {
        // A refused request leaves no rule behind.
        sqlx::query("DELETE FROM approval_rules WHERE id = ?")
            .bind(rid)
            .execute(&app.db)
            .await?;
        return Err(e);
    }
    Ok(super::created(
        rule_json(&app, &auth, &find(&app, ctx.id(), rid).await?).await?,
    ))
}

async fn update(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, rid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let r = find(&app, ctx.id(), rid).await?;
    let required = p.i64("approvals_required")?.unwrap_or(r.approvals_required);
    if required < 0 {
        return Err(ApiError::validation(
            "approvals_required",
            "must be greater than or equal to 0",
        ));
    }
    sqlx::query(
        "UPDATE approval_rules SET name = ?, approvals_required = ?, updated_at = ? WHERE id = ?",
    )
    .bind(p.text("name").unwrap_or(r.name))
    .bind(required)
    .bind(db::now())
    .bind(rid)
    .execute(&app.db)
    .await
    .map_err(|e| match ApiError::from(e) {
        e if e.status == axum::http::StatusCode::CONFLICT => {
            ApiError::validation("name", "has already been taken")
        }
        e => e,
    })?;
    set_members(&app, &auth, &ctx.project, rid, &p).await?;
    Ok(Json(
        rule_json(&app, &auth, &find(&app, ctx.id(), rid).await?).await?,
    ))
}

async fn remove(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, rid)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    find(&app, ctx.id(), rid).await?;
    sqlx::query("DELETE FROM approval_rules WHERE id = ?")
        .bind(rid)
        .execute(&app.db)
        .await?;
    Ok(super::no_content())
}

/// `approvals_before_merge` (project setting) is the `any_approver` rule "All Members".
pub async fn sync_any_approver(app: &App, project_id: i64, required: i64) -> ApiResult<()> {
    if required > 0 {
        let now = db::now();
        sqlx::query(
            "INSERT INTO approval_rules (project_id, name, rule_type, approvals_required, created_at, updated_at) VALUES (?, 'All Members', 'any_approver', ?, ?, ?) \
             ON CONFLICT (project_id, name) DO UPDATE SET approvals_required = excluded.approvals_required, updated_at = excluded.updated_at",
        )
        .bind(project_id)
        .bind(required)
        .bind(&now)
        .bind(&now)
        .execute(&app.db)
        .await?;
    } else {
        sqlx::query(
            "DELETE FROM approval_rules WHERE project_id = ? AND rule_type = 'any_approver'",
        )
        .bind(project_id)
        .execute(&app.db)
        .await?;
    }
    Ok(())
}

// ---- State of an MR ----

pub struct RuleState {
    pub id: Option<i64>,
    pub name: String,
    pub rule_type: &'static str,
    pub required: i64,
    pub eligible: Named,
    pub approved_by: Vec<User>,
    pub files: Vec<String>,
    pub section: Option<String>,
}

impl RuleState {
    pub fn approved(&self) -> bool {
        self.approved_by.len() as i64 >= self.required
    }
}

/// The owners and the paths a section covers, for each section that covers some of `paths`. Every
/// entry is tried on every path, so it runs on a blocking thread, for a limited time.
async fn touched(
    sections: Vec<Section>,
    paths: Vec<String>,
) -> ApiResult<Vec<(Section, (BTreeSet<String>, Vec<String>))>> {
    if paths.iter().any(|p| p.len() > MAX_PATH) {
        return Err(ApiError::bad_request(
            "a path is too long to look up its code owners",
        ));
    }
    let _permit = MATCHING.acquire().await.map_err(ApiError::internal)?;
    let end = std::time::Instant::now() + MATCH_TIME;
    tokio::task::spawn_blocking(move || {
        let paths: BTreeSet<String> = paths.into_iter().collect();
        let mut out = vec![];
        for s in sections {
            let mut owners = BTreeSet::new();
            let mut hit = vec![];
            for path in &paths {
                if std::time::Instant::now() > end {
                    return Err(ApiError::bad_request(
                        "CODEOWNERS takes too long to match against the changed files",
                    ));
                }
                if let Some(o) = owners_in(&s, path) {
                    owners.extend(o.iter().cloned());
                    hit.push(path.clone());
                }
            }
            if !hit.is_empty() {
                out.push((s, (owners, hit)));
            }
        }
        Ok(out)
    })
    .await
    .map_err(ApiError::internal)?
}

/// The approval rules that apply to an MR (project rules for its target branch, and a
/// `code_owner` rule per CODEOWNERS section touched), with who approved each.
///
/// An approval counts while its giver could still give it: an active Developer or above, and the
/// author only if the project allows it.
pub async fn rules_for(app: &App, p: &Project, mr: &MrRow) -> ApiResult<Vec<RuleState>> {
    let given: Vec<User> = sqlx::query_as("SELECT u.* FROM users u JOIN approvals a ON a.user_id = u.id WHERE a.merge_request_id = ? ORDER BY a.created_at")
        .bind(mr.id)
        .fetch_all(&app.db)
        .await?;
    let mut approvers: Vec<User> = vec![];
    for u in given {
        if (u.id != mr.author_id || p.merge_requests_author_approval)
            && crate::auth::active_developer(app, p.id, &u).await?
        {
            approvers.push(u);
        }
    }
    let rows: Vec<RuleRow> = sqlx::query_as("SELECT id, name, rule_type, approvals_required FROM approval_rules WHERE project_id = ? ORDER BY id")
        .bind(p.id)
        .fetch_all(&app.db)
        .await?;
    let mut out = vec![];
    for r in rows {
        let branches = rule_branches(app, r.id).await?;
        if !branches.is_empty()
            && crate::git::hooks::matching_rule(&branches, &mr.target_branch).is_none()
        {
            continue;
        }
        let any = r.rule_type == "any_approver";
        let eligible = rule_users(app, r.id).await?;
        let approved_by = approvers
            .iter()
            .filter(|a| any || eligible.iter().any(|(e, _)| e.id == a.id))
            .cloned()
            .collect();
        out.push(RuleState {
            id: Some(r.id),
            name: r.name,
            rule_type: if any { "any_approver" } else { "regular" },
            required: r.approvals_required,
            eligible,
            approved_by,
            files: vec![],
            section: None,
        });
    }
    // Code owners of the files the MR changes, read from the target branch.
    let target = super::mrs::target_head(app, p.id, mr).await?;
    if let (Some(t), Some((base, _, head))) = (target, super::mrs::refs_of(app, p.id, mr).await?) {
        let sections = read_codeowners(app, p.id, t).await?;
        if !sections.is_empty() {
            let (files, _) = super::repository::diff(
                app,
                p.id,
                Some(super::repository::oid(&base)?),
                super::repository::oid(&head)?,
            )
            .await?;
            let rules = crate::git::hooks::protected_branches(app, p.id).await?;
            let enforced = crate::git::hooks::matching_rule(&rules, &mr.target_branch)
                .is_some_and(|r| r.code_owner_approval_required);
            let paths = files
                .iter()
                .flat_map(|f| [f.new_path.clone(), f.old_path.clone()])
                .collect();
            for (s, (owners, touched)) in touched(sections, paths).await? {
                let eligible = owner_users(app, &owners).await?;
                let approved_by = approvers
                    .iter()
                    .filter(|a| eligible.iter().any(|(e, _)| e.id == a.id))
                    .cloned()
                    .collect();
                out.push(RuleState {
                    id: None,
                    name: s.name.clone(),
                    rule_type: "code_owner",
                    required: if enforced && !s.optional {
                        s.approvals
                    } else {
                        0
                    },
                    eligible,
                    approved_by,
                    files: touched,
                    section: Some(s.name.clone()),
                });
            }
        }
    }
    Ok(out)
}

async fn rule_state_json(app: &App, auth: &Auth, r: &RuleState) -> ApiResult<Value> {
    let users = |l: &[User]| {
        l.iter()
            .map(|u| entities::user_basic(app, u))
            .collect::<Vec<_>>()
    };
    let (eligible, hidden) = shown(app, auth, &r.eligible).await?;
    Ok(json!({
        "id": r.id, "name": r.name, "rule_type": r.rule_type, "eligible_approvers": users(&eligible),
        "approvals_required": r.required, "users": users(&eligible), "groups": [], "contains_hidden_groups": hidden,
        "approved_by": users(&r.approved_by), "source_rule": null, "approved": r.approved(), "overridden": false,
        "code_owner": r.rule_type == "code_owner", "section": r.section, "file_paths": r.files,
    }))
}

/// `GET MR/approval_state`: the state rule by rule.
async fn approval_state(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    let mr = load(&app, &ctx, iid).await?;
    let mut rules = vec![];
    for r in rules_for(&app, &ctx.project, &mr).await? {
        rules.push(rule_state_json(&app, &auth, &r).await?);
    }
    Ok(Json(
        json!({"approval_rules_overwritten": false, "rules": rules}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codeowners_syntax_and_matching() {
        let t = "# comment\n*.md @docs\n/build/ @ops\nREADME.md @alice\n[Backend][2] @team\nsrc/**/*.rs @rust\n^[Optional]\ndocs/ jane@example.com\nmy\\ file.txt @bob\n";
        let s = parse_codeowners(t).unwrap();
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].entries.len(), 3);
        assert_eq!(
            (s[1].name.as_str(), s[1].approvals, s[1].optional),
            ("Backend", 2, false)
        );
        assert!(s[2].optional);
        assert_eq!(s[2].entries[1].0, "my file.txt");
        assert_eq!(owners_in(&s[0], "README.md").unwrap(), ["@alice"]);
        assert_eq!(owners_in(&s[0], "docs/guide.md").unwrap(), ["@docs"]);
        assert_eq!(owners_in(&s[0], "build/out/x.o").unwrap(), ["@ops"]);
        assert!(
            owners_in(&s[0], "src/build/x.o").is_none(),
            "anchored pattern"
        );
        assert_eq!(owners_in(&s[1], "src/a/b/c.rs").unwrap(), ["@rust"]);
        assert_eq!(owners_in(&s[1], "src/c.rs").unwrap(), ["@rust"]);
        assert!(
            pattern_matches("lib", "a/lib/x.rs"),
            "a name at any depth covers a directory"
        );
        assert!(!pattern_matches("*.rs", "a/b.rsx"));
        // Default owners after a section header.
        let d = parse_codeowners("[Docs] @writers\ndocs/\n").unwrap();
        assert_eq!(owners_in(&d[0], "docs/a.md").unwrap(), ["@writers"]);
        // Default owners are charged for every entry that takes them.
        let many = format!("[S] {}\n{}", "@a ".repeat(200), "x\n".repeat(200));
        assert!(parse_codeowners(&many).is_err());
        assert!(parse_codeowners(&format!("{} @a\n", "*".repeat(2000))).is_err());
    }

    #[tokio::test]
    async fn matching_is_limited() {
        let line = format!("{} @a\n", "*?".repeat(500));
        let s = || parse_codeowners(&line.repeat(1000)).unwrap();
        assert!(touched(s(), vec!["a".repeat(5000)]).await.is_err());
        let paths = (0..1000).map(|i| format!("{i}/{}", "a".repeat(4000)));
        let start = std::time::Instant::now();
        assert!(touched(s(), paths.collect()).await.is_err());
        assert!(start.elapsed() < 2 * MATCH_TIME);
    }

    #[test]
    fn patterns_follow_gitignore() {
        for (p, path, want) in [
            ("*", "a/b.rs", true),
            ("/", "a/b.rs", true),
            ("/*.md", "README.md", true),
            ("/*.md", "docs/README.md", false),
            ("docs/*", "docs/a.md", true),
            ("docs/*", "docs/a/b.md", true),
            ("docs/*.md", "docs/a/b.md", false),
            ("a/**/z", "a/z", true),
            ("a/**/z", "a/b/c/z", true),
            ("a/**/z", "a/bz", false),
            ("a/**", "a/b/c", true),
            ("**/x.rs", "x.rs", true),
            ("**/x.rs", "a/b/x.rs", true),
            ("te?t", "src/test", true),
            ("te?t", "te/t", false),
            ("lib/", "lib", false),
            ("lib/", "a/lib/x", true),
            ("/lib/", "a/lib/x", false),
            (
                "a*a*a*b",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaac",
                false,
            ),
            ("a.b", "axb", false),
            ("*.rs", "src/é.rs", true),
        ] {
            assert_eq!(pattern_matches(p, path), want, "{p} on {path}");
        }
    }
}
