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
use crate::models::{MAINTAINER, Project, User};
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

/// Parses CODEOWNERS: `pattern owner…` lines, `[Section]`, optional `^[Section]`, `[Section][N]`
/// and default owners after a section header.
pub fn parse_codeowners(text: &str) -> Vec<Section> {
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
        let owners: Vec<String> = chars
            .collect::<String>()
            .split_whitespace()
            .map(str::to_string)
            .collect();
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
    out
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
    let mut re = String::from(if anchored { "^" } else { "^(?:.*/)?" });
    let cs: Vec<char> = core.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        match cs[i] {
            '*' if cs.get(i + 1) == Some(&'*') => {
                if cs.get(i + 2) == Some(&'/') {
                    re.push_str("(?:.*/)?");
                    i += 3;
                } else {
                    re.push_str(".*");
                    i += 2;
                }
                continue;
            }
            '*' => re.push_str("[^/]*"),
            '?' => re.push_str("[^/]"),
            c => re.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    re.push_str(if dir { "/.*$" } else { "(?:/.*)?$" });
    regex::Regex::new(&re).is_ok_and(|r| r.is_match(path))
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
                    return Ok(parse_codeowners(&String::from_utf8_lossy(
                        &repo::read_blob(r, m.id)?,
                    )));
                }
            }
            Ok(vec![])
        })
        .await
}

/// Users named by owners (`@username`, email); groups come with 2.0.
async fn owner_users(app: &App, owners: &BTreeSet<String>) -> ApiResult<Vec<User>> {
    let mut out: Vec<User> = vec![];
    let emails: BTreeSet<String> = owners
        .iter()
        .filter(|o| !o.starts_with('@') && o.contains('@'))
        .map(|o| o.to_lowercase())
        .collect();
    for u in entities::users_by_emails(app, &emails).await?.into_values() {
        if !out.iter().any(|x| x.id == u.id) {
            out.push(u);
        }
    }
    for o in owners.iter().filter_map(|o| o.strip_prefix('@')) {
        // `@group` (or `@group/sub`): its direct members with Developer or more (E6.1).
        let found = match crate::auth::user_by_username(app, o).await? {
            Some(u) => vec![u],
            None => match perm::find_namespace(app, o).await?.filter(|n| n.is_group()) {
                Some(g) => group_developers(app, g.id).await?,
                None => vec![],
            },
        };
        for u in found {
            if !out.iter().any(|x| x.id == u.id) {
                out.push(u);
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
    for s in read_codeowners(&app, ctx.id(), commit).await? {
        if let Some(o) = owners_in(&s, &path) {
            let set: BTreeSet<String> = o.iter().cloned().collect();
            let users = owner_users(&app, &set).await?;
            out.push(
                json!({"section": s.name, "optional": s.optional, "owners": o,
                "users": users.iter().map(|u| entities::user_basic(&app, u)).collect::<Vec<_>>()}),
            );
        }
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
async fn rule_users(app: &App, rule_id: i64) -> ApiResult<Vec<User>> {
    Ok(sqlx::query_as(
        "SELECT u.* FROM users u WHERE u.id IN (SELECT user_id FROM approval_rule_users WHERE rule_id = ?1 \
         UNION SELECT gm.user_id FROM approval_rule_groups g JOIN group_members gm ON gm.namespace_id = g.group_id \
         WHERE g.rule_id = ?1 AND gm.access_level >= 30 AND (gm.expires_at IS NULL OR gm.expires_at > date('now'))) ORDER BY u.id",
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

async fn rule_json(app: &App, r: &RuleRow) -> ApiResult<Value> {
    let users: Vec<Value> = rule_users(app, r.id)
        .await?
        .iter()
        .map(|u| entities::user_basic(app, u))
        .collect();
    let ids: Vec<i64> =
        sqlx::query_scalar("SELECT group_id FROM approval_rule_groups WHERE rule_id = ?")
            .bind(r.id)
            .fetch_all(&app.db)
            .await?;
    let mut groups = vec![];
    for g in ids {
        if let Some(n) = perm::find_namespace(app, &g.to_string()).await? {
            groups.push(json!({"id": n.id, "name": n.name, "path": n.path, "full_path": n.full_path, "avatar_url": crate::avatars::group_url(app, &n),
                "web_url": entities::namespace_url(app, "group", &n.full_path)}));
        }
    }
    let branches: Vec<Value> = rule_branches(app, r.id)
        .await?
        .iter()
        .map(|b| json!({"id": b.id, "name": b.name}))
        .collect();
    Ok(json!({
        "id": r.id, "name": r.name, "rule_type": r.rule_type, "approvals_required": r.approvals_required,
        "eligible_approvers": users, "users": users, "groups": groups,
        "contains_hidden_groups": false, "protected_branches": branches, "applies_to_all_protected_branches": false,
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
        out.push(rule_json(&app, r).await?);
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
        rule_json(&app, &find(&app, ctx.id(), rid).await?).await?,
    ))
}

/// Writes users, groups and protected branches of a rule (validated against the project).
async fn set_members(app: &App, project: &Project, rid: i64, p: &Params) -> ApiResult<()> {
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
        for g in p.ids("group_ids")?.unwrap_or_default() {
            perm::find_namespace(app, &g.to_string())
                .await?
                .filter(|n| n.is_group())
                .ok_or_else(|| ApiError::not_found("Group"))?;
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
    set_members(&app, &ctx.project, rid, &p).await?;
    Ok(super::created(
        rule_json(&app, &find(&app, ctx.id(), rid).await?).await?,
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
    set_members(&app, &ctx.project, rid, &p).await?;
    Ok(Json(
        rule_json(&app, &find(&app, ctx.id(), rid).await?).await?,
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
    pub eligible: Vec<User>,
    pub approved_by: Vec<User>,
    pub files: Vec<String>,
    pub section: Option<String>,
}

impl RuleState {
    pub fn approved(&self) -> bool {
        self.approved_by.len() as i64 >= self.required
    }
}

/// The approval rules that apply to an MR (project rules for its target branch, and a
/// `code_owner` rule per CODEOWNERS section touched), with who approved each.
pub async fn rules_for(app: &App, p: &Project, mr: &MrRow) -> ApiResult<Vec<RuleState>> {
    let approvers: Vec<User> = sqlx::query_as("SELECT u.* FROM users u JOIN approvals a ON a.user_id = u.id WHERE a.merge_request_id = ? ORDER BY a.created_at")
        .bind(mr.id)
        .fetch_all(&app.db)
        .await?;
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
            .filter(|a| any || eligible.iter().any(|e| e.id == a.id))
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
            for s in &sections {
                let mut owners = BTreeSet::new();
                let mut touched = vec![];
                for f in &files {
                    for path in [&f.new_path, &f.old_path] {
                        if let Some(o) = owners_in(s, path) {
                            owners.extend(o.iter().cloned());
                            if !touched.contains(path) {
                                touched.push(path.clone());
                            }
                        }
                    }
                }
                if touched.is_empty() {
                    continue;
                }
                let eligible = owner_users(app, &owners).await?;
                let approved_by = approvers
                    .iter()
                    .filter(|a| eligible.iter().any(|e| e.id == a.id))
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

pub fn rule_state_json(app: &App, r: &RuleState) -> Value {
    let users = |l: &[User]| {
        l.iter()
            .map(|u| entities::user_basic(app, u))
            .collect::<Vec<_>>()
    };
    json!({
        "id": r.id, "name": r.name, "rule_type": r.rule_type, "eligible_approvers": users(&r.eligible),
        "approvals_required": r.required, "users": users(&r.eligible), "groups": [], "contains_hidden_groups": false,
        "approved_by": users(&r.approved_by), "source_rule": null, "approved": r.approved(), "overridden": false,
        "code_owner": r.rule_type == "code_owner", "section": r.section, "file_paths": r.files,
    })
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
    let rules = rules_for(&app, &ctx.project, &mr).await?;
    Ok(Json(json!({
        "approval_rules_overwritten": false,
        "rules": rules.iter().map(|r| rule_state_json(&app, r)).collect::<Vec<_>>(),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codeowners_syntax_and_matching() {
        let t = "# comment\n*.md @docs\n/build/ @ops\nREADME.md @alice\n[Backend][2] @team\nsrc/**/*.rs @rust\n^[Optional]\ndocs/ jane@example.com\nmy\\ file.txt @bob\n";
        let s = parse_codeowners(t);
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
        let d = parse_codeowners("[Docs] @writers\ndocs/\n");
        assert_eq!(owners_in(&d[0], "docs/a.md").unwrap(), ["@writers"]);
    }
}
