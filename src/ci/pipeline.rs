//! Pipelines and jobs: creation from `.gitlab-ci.yml`, the stage/needs state machine,
//! cancel/retry, variables, artifacts expiry and stuck-job detection.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::config::{self, JobDef, ParseOutcome};
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::git::repo;
use crate::models::{DEVELOPER, MAINTAINER, Project, REPORTER, User};
use crate::perm::{self, ProjectCtx};
use crate::state::App;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PipelineRow {
    pub id: i64,
    pub project_id: i64,
    pub iid: i64,
    pub r#ref: String,
    pub tag: bool,
    pub sha: String,
    pub before_sha: String,
    pub source: String,
    pub status: String,
    pub user_id: Option<i64>,
    pub yaml_errors: Option<String>,
    pub protected: bool,
    pub created_at: String,
    pub updated_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub committed_at: Option<String>,
    pub parent_pipeline_id: Option<i64>,
    pub mcp_projects: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct JobRow {
    pub id: i64,
    pub project_id: i64,
    pub pipeline_id: i64,
    pub name: String,
    pub stage: String,
    pub stage_idx: i64,
    pub status: String,
    pub when_: String,
    pub allow_failure: bool,
    pub definition: String,
    pub tags: String,
    pub runner_id: Option<i64>,
    pub failure_reason: Option<String>,
    pub exit_code: Option<i64>,
    pub retried: bool,
    pub retry_count: i64,
    pub user_id: Option<i64>,
    pub timeout: i64,
    pub trace_size: i64,
    pub trace_full: bool,
    pub created_at: String,
    pub queued_at: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub updated_at: String,
    pub coverage: Option<f64>,
    pub downstream_pipeline_id: Option<i64>,
}

impl JobRow {
    pub fn def(&self) -> Value {
        serde_json::from_str(&self.definition).unwrap_or(Value::Null)
    }
    pub fn tag_list(&self) -> Vec<String> {
        serde_json::from_str(&self.tags).unwrap_or_default()
    }
}

pub const ACTIVE: &[&str] = &["created", "pending", "running", "canceling"];

pub async fn pipeline(app: &App, id: i64) -> ApiResult<Option<PipelineRow>> {
    Ok(sqlx::query_as("SELECT * FROM pipelines WHERE id = ?")
        .bind(id)
        .fetch_optional(&app.db)
        .await?)
}

pub async fn job(app: &App, id: i64) -> ApiResult<Option<JobRow>> {
    Ok(sqlx::query_as("SELECT * FROM jobs WHERE id = ?")
        .bind(id)
        .fetch_optional(&app.db)
        .await?)
}

pub async fn latest_jobs(app: &App, pipeline_id: i64) -> ApiResult<Vec<JobRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM jobs WHERE pipeline_id = ? AND retried = 0 ORDER BY stage_idx, id",
    )
    .bind(pipeline_id)
    .fetch_all(&app.db)
    .await?)
}

fn vars_json(vars: &[config::Var]) -> Value {
    json!(
        vars.iter()
            .map(|v| json!({"key": v.key, "value": v.value, "raw": v.raw}))
            .collect::<Vec<_>>()
    )
}

fn image_json(i: &config::ImageDef) -> Value {
    json!({"name": i.name, "alias": i.alias, "entrypoint": i.entrypoint, "command": i.command, "variables": vars_json(&i.variables)})
}

/// Serialized job definition stored in `jobs.definition` (used to build the runner payload).
pub fn def_json(j: &JobDef) -> Value {
    json!({
        "image": j.image.as_ref().map(image_json),
        "services": j.services.iter().map(image_json).collect::<Vec<_>>(),
        "before_script": j.before_script, "script": j.script, "after_script": j.after_script,
        "variables": vars_json(&j.variables),
        "needs": j.needs.as_ref().map(|n| n.iter().map(|n| json!({"job": n.job, "artifacts": n.artifacts, "optional": n.optional})).collect::<Vec<_>>()),
        "dependencies": j.dependencies, "retry": j.retry, "timeout": j.timeout_secs,
        "artifacts": j.artifacts.as_ref().map(|a| json!({"name": a.name, "paths": a.paths, "exclude": a.exclude, "when": a.when, "expire_in": a.expire_in, "junit": a.junit})),
        "coverage": j.coverage,
        "environment": j.environment.as_ref().map(|e| json!({"name": e.name, "url": e.url, "action": e.action, "on_stop": e.on_stop,
            "auto_stop_in": e.auto_stop_in, "deployment_tier": e.tier})),
        "trigger": j.trigger,
        "cache": j.cache.iter().map(|c| json!({"key": c.key, "paths": c.paths, "policy": c.policy, "when": c.when, "untracked": c.untracked, "fallback_keys": c.fallback_keys})).collect::<Vec<_>>(),
    })
}

/// Merge request refs are not branches: no branch rule covers them.
fn is_mr_ref(refname: &str) -> bool {
    refname.starts_with("refs/merge-requests/")
}

/// Is `refname` (branch or tag) protected? Tags are never protected (no protected tags in v1).
pub async fn ref_protected(
    app: &App,
    project_id: i64,
    refname: &str,
    tag: bool,
) -> ApiResult<bool> {
    if tag || is_mr_ref(refname) {
        return Ok(false);
    }
    let rules = crate::git::hooks::protected_branches(app, project_id).await?;
    Ok(crate::git::hooks::matching_rule(&rules, refname).is_some())
}

/// May someone with `access` start pipelines and jobs on the ref? Developers may; on a protected
/// branch, whoever may push or merge there (level 0 is "No one"), and Maintainers.
pub async fn can_run(
    app: &App,
    project_id: i64,
    refname: &str,
    tag: bool,
    access: i64,
) -> ApiResult<bool> {
    if tag || is_mr_ref(refname) || !(DEVELOPER..MAINTAINER).contains(&access) {
        return Ok(access >= DEVELOPER);
    }
    let rules = crate::git::hooks::protected_branches(app, project_id).await?;
    Ok(
        crate::git::hooks::matching_rule(&rules, refname).is_none_or(|r| {
            [r.push_access_level, r.merge_access_level]
                .iter()
                .any(|l| *l > 0 && access >= *l)
        }),
    )
}

/// `can_run` for the jobs of an existing pipeline: one that got protected variables keeps needing
/// the rights of a protected branch, also when the branch is no longer protected.
pub async fn can_run_jobs(app: &App, pl: &PipelineRow, access: i64) -> ApiResult<bool> {
    if pl.protected && !ref_protected(app, pl.project_id, &pl.r#ref, pl.tag).await? {
        return Ok(access >= MAINTAINER);
    }
    can_run(app, pl.project_id, &pl.r#ref, pl.tag, access).await
}

/// CI/CD variables visible to a pipeline (protected ones only on protected refs): those of the
/// groups above, outermost first, then the project's; a nearer definition replaces a farther one.
pub async fn project_variables(
    app: &App,
    project_id: i64,
    protected: bool,
) -> ApiResult<Vec<(String, String, bool, bool, bool)>> {
    type Row = (String, Vec<u8>, String, bool, bool, bool);
    let (kind, traversal): (String, String) = sqlx::query_as("SELECT n.kind, n.traversal FROM projects p JOIN namespaces n ON n.id = p.namespace_id WHERE p.id = ?")
        .bind(project_id)
        .fetch_one(&app.db)
        .await?;
    let mut rows: Vec<Row> = vec![];
    if kind == "group" {
        for g in crate::models::traversal_ids(&traversal) {
            rows.extend(
                sqlx::query_as::<_, Row>("SELECT key, value_enc, variable_type, protected, masked, raw FROM group_variables WHERE namespace_id = ? ORDER BY key")
                    .bind(g)
                    .fetch_all(&app.db)
                    .await?,
            );
        }
    }
    rows.extend(
        sqlx::query_as::<_, Row>("SELECT key, value_enc, variable_type, protected, masked, raw FROM ci_variables WHERE project_id = ? ORDER BY key")
            .bind(project_id)
            .fetch_all(&app.db)
            .await?,
    );
    let mut out: Vec<(String, String, bool, bool, bool)> = vec![];
    for (k, enc, t, prot, masked, raw) in rows {
        if prot && !protected {
            continue;
        }
        if let Some(v) = app.key.decrypt_str(&enc) {
            out.retain(|x| x.0 != k);
            out.push((k, v, t == "file", masked, raw));
        }
    }
    Ok(out)
}

/// Predefined variables available at pipeline level (rules evaluation and jobs).
pub fn predefined(
    app: &App,
    p: &Project,
    pl_ref: &str,
    tag: bool,
    sha: &str,
    source: &str,
    pipeline_id: Option<i64>,
) -> Vec<(String, String)> {
    let web = entities::project_url(app, p);
    let mut v = vec![
        ("CI".to_string(), "true".to_string()),
        ("CI_COMMIT_SHA".into(), sha.to_string()),
        ("CI_COMMIT_REF_NAME".into(), pl_ref.to_string()),
        (
            "CI_DEFAULT_BRANCH".into(),
            p.default_branch.clone().unwrap_or_default(),
        ),
        ("CI_PROJECT_ID".into(), p.id.to_string()),
        ("CI_PROJECT_PATH".into(), p.full_path()),
        ("CI_PROJECT_URL".into(), web),
        ("CI_PIPELINE_SOURCE".into(), source.to_string()),
        ("CI_SERVER_URL".into(), app.cfg.external_url.clone()),
        ("CI_SERVER_HOST".into(), app.cfg.host.clone()),
        (
            "CI_API_V4_URL".into(),
            format!("{}/api/v4", app.cfg.external_url),
        ),
        ("CI_PROJECT_NAME".into(), p.path.clone()),
        (
            "CI_PROJECT_NAMESPACE".into(),
            p.full_path()
                .rsplit_once('/')
                .map(|(n, _)| n.to_string())
                .unwrap_or_default(),
        ),
        ("CI_COMMIT_SHORT_SHA".into(), sha.chars().take(8).collect()),
        ("CI_COMMIT_REF_SLUG".into(), slug(pl_ref, 63)),
    ];
    if tag {
        v.push(("CI_COMMIT_TAG".into(), pl_ref.to_string()));
    } else if source != "merge_request_event" {
        // MR pipelines have no branch; their CI_MERGE_REQUEST_* variables are pipeline variables.
        v.push(("CI_COMMIT_BRANCH".into(), pl_ref.to_string()));
    }
    if let Some(id) = pipeline_id {
        v.push(("CI_PIPELINE_ID".into(), id.to_string()));
    }
    v
}

/// GitLab's slug: lowercase, every run of other characters as one `-`, trimmed, at most `max`.
pub fn slug(s: &str, max: usize) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.trim_matches('-').chars().take(max).collect();
    out.trim_end_matches('-').to_string()
}

pub enum CreateError {
    NoConfig,
    Filtered,
    Invalid(i64, String),
}

/// Creates a pipeline for `sha`. Returns Ok(Some(id)), or the reason none was created.
#[allow(clippy::too_many_arguments)]
pub async fn create_checked(
    app: &App,
    p: &Project,
    pl_ref: &str,
    tag: bool,
    sha: &str,
    before: &str,
    source: &str,
    user: Option<&User>,
    pipeline_vars: Vec<(String, String, String)>,
) -> ApiResult<Result<i64, CreateError>> {
    create_inner(
        app,
        p,
        pl_ref,
        tag,
        sha,
        before,
        source,
        user,
        pipeline_vars,
        None,
        None,
    )
    .await
}

/// `CI_COMMIT_TITLE`, `CI_COMMIT_MESSAGE`, `CI_COMMIT_BEFORE_SHA`.
pub async fn commit_vars(
    app: &App,
    project_id: i64,
    sha: &str,
    before: &str,
) -> Vec<(String, String)> {
    let mut v = vec![(
        "CI_COMMIT_BEFORE_SHA".to_string(),
        if before.is_empty() {
            crate::git::cmd::ZERO_SHA.to_string()
        } else {
            before.to_string()
        },
    )];
    let id = gix::ObjectId::from_hex(sha.as_bytes()).ok();
    if let Some(id) = id
        && let Ok(c) = app
            .repos
            .with(app.cfg.repo_path(project_id), move |r| {
                repo::commit_info(r, id)
            })
            .await
    {
        v.push(("CI_COMMIT_TITLE".into(), c.title()));
        v.push(("CI_COMMIT_MESSAGE".into(), c.message));
    }
    v
}

/// The longest job timeout (GitLab's: one month), in seconds.
const MAX_JOB_TIMEOUT: u64 = 30 * 86400;

/// Parse passes needed at most: each pass may ask for more project/remote includes.
const INCLUDE_PASSES: usize = 12;
const PENDING: &str = "\u{0}pending include";

/// What one parse pass needs from the repository; project and remote includes come from
/// `fetched` (filled between passes, asynchronously) or are recorded as `missing`.
struct PassEnv<'a> {
    r: &'a gix::Repository,
    sha: gix::ObjectId,
    base: Option<gix::ObjectId>,
    fetched: &'a HashMap<String, Result<String, String>>,
    missing: Vec<config::Include>,
    files: Option<Vec<String>>,
}

fn include_key(inc: &config::Include) -> String {
    format!("{inc:?}")
}

impl config::Env for PassEnv<'_> {
    fn load(&mut self, inc: &config::Include) -> Result<String, String> {
        if let config::Include::Local(path) = inc {
            let m = repo::blob_meta(self.r, self.sha, path.trim_start_matches('/'))
                .ok()
                .flatten()
                .ok_or("does not exist!")?;
            if m.size > 1 << 20 {
                return Err("is larger than 1 MiB".into());
            }
            return repo::read_blob(self.r, m.id)
                .map(|b| String::from_utf8_lossy(&b).to_string())
                .map_err(|_| "could not be read".into());
        }
        match self.fetched.get(&include_key(inc)) {
            Some(r) => r.clone(),
            None => {
                self.missing.push(inc.clone());
                Err(PENDING.into())
            }
        }
    }
    fn changed(&mut self, compare_to: Option<&str>) -> Option<Vec<String>> {
        let base = match compare_to {
            Some(r) => repo::resolve_commit(self.r, r)?,
            None => self.base?,
        };
        repo::changed_paths(self.r, base, self.sha).ok()
    }
    fn exists(&mut self, pattern: &str) -> bool {
        if self.files.is_none() {
            let list = repo::tree(self.r, self.sha, "", true)
                .ok()
                .flatten()
                .unwrap_or_default();
            self.files = Some(
                list.into_iter()
                    .filter(|e| e.kind == "blob")
                    .take(10_000)
                    .map(|e| e.path)
                    .collect(),
            );
        }
        self.files
            .as_ref()
            .is_some_and(|f| f.iter().any(|p| config::path_matches(pattern, p)))
    }
}

/// Fetches a project or remote include for the pipeline's user (Reporter, or code access, on the
/// project; remote: HTTPS, 1 MiB, 10 s, the webhook network rules).
async fn fetch_include(
    app: &App,
    user: Option<&User>,
    perimeter: &crate::mcp::Perimeter,
    inc: &config::Include,
) -> Result<String, String> {
    match inc {
        config::Include::Project {
            project,
            file,
            r#ref,
        } => {
            let auth = crate::auth::Auth {
                user: user.cloned(),
                via: crate::mcp::via(perimeter.clone()),
            };
            let ctx = crate::perm::project_ctx(app, &auth, project)
                .await
                .map_err(|_| "not found or access denied".to_string())?;
            if !ctx.can_read_code() {
                return Err("access denied".into());
            }
            let rev = r#ref
                .clone()
                .or(ctx.project.default_branch.clone())
                .ok_or("has no default branch")?;
            let f = file.trim_start_matches('/').to_string();
            app.repos
                .with(app.cfg.repo_path(ctx.id()), move |r| {
                    let c =
                        repo::resolve_commit(r, &rev).ok_or_else(|| ApiError::not_found("ref"))?;
                    let m =
                        repo::blob_meta(r, c, &f)?.ok_or_else(|| ApiError::not_found("file"))?;
                    if m.size > 1 << 20 {
                        return Err(ApiError::bad_request("larger than 1 MiB"));
                    }
                    Ok(String::from_utf8_lossy(&repo::read_blob(r, m.id)?).to_string())
                })
                .await
                .map_err(|e| {
                    e.body["message"]
                        .as_str()
                        .unwrap_or("could not be read")
                        .to_string()
                })
        }
        config::Include::Remote(url) => {
            let u = url::Url::parse(url).map_err(|e| e.to_string())?;
            if u.scheme() != "https" {
                return Err("must be HTTPS".into());
            }
            let (host, addr) = crate::webhooks::check_target(app, &u).await?;
            let client = reqwest::Client::builder()
                .resolve(&host, addr)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(10))
                .build()
                .map_err(|e| e.to_string())?;
            let mut resp = client.get(u).send().await.map_err(|e| e.to_string())?;
            if !resp.status().is_success() {
                return Err(format!("HTTP {}", resp.status()));
            }
            let mut body = vec![];
            while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
                body.extend_from_slice(&chunk);
                if body.len() > 1 << 20 {
                    return Err("is larger than 1 MiB".into());
                }
            }
            Ok(String::from_utf8_lossy(&body).to_string())
        }
        config::Include::Local(_) => Err("local includes are read from the repository".into()),
    }
}

/// `create_checked`, optionally with the YAML given (child pipelines) and a parent pipeline.
#[allow(clippy::too_many_arguments)]
pub async fn create_inner(
    app: &App,
    p: &Project,
    pl_ref: &str,
    tag: bool,
    sha: &str,
    before: &str,
    source: &str,
    user: Option<&User>,
    pipeline_vars: Vec<(String, String, String)>,
    yaml_override: Option<String>,
    parent: Option<i64>,
) -> ApiResult<Result<i64, CreateError>> {
    let protected = ref_protected(app, p.id, pl_ref, tag).await?;
    let up = match parent {
        Some(id) => pipeline(app, id).await?,
        None => None,
    };
    let perimeter = crate::mcp::narrow(
        crate::mcp::perimeter(),
        crate::mcp::stored_perimeter(up.as_ref().and_then(|p| p.mcp_projects.as_deref())),
    );
    let mut vars = predefined(app, p, pl_ref, tag, sha, source, None);
    for (k, v, _, _, _) in project_variables(app, p.id, protected).await? {
        vars.push((k, v));
    }
    for (k, v, _) in &pipeline_vars {
        vars.push((k.clone(), v.clone()));
    }
    vars.extend(commit_vars(app, p.id, sha, before).await);
    // `rules:changes` compares with the push's previous commit, or the MR's diff base.
    let base_s = pipeline_vars
        .iter()
        .find(|(k, _, _)| k == "CI_MERGE_REQUEST_DIFF_BASE_SHA")
        .map(|(_, v, _)| v.clone())
        .unwrap_or_else(|| before.to_string());
    let mut fetched: HashMap<String, Result<String, String>> = HashMap::new();
    let mut parsed = None;
    for _ in 0..INCLUDE_PASSES {
        let path = app.cfg.repo_path(p.id);
        let cfg_path = p.ci_config_path.clone();
        let (sha_s, base_s, vars2, fetched2, yaml2) = (
            sha.to_string(),
            base_s.clone(),
            vars.clone(),
            fetched.clone(),
            yaml_override.clone(),
        );
        let pass = app
            .repos
            .with(path, move |r| {
                let id = gix::ObjectId::from_hex(sha_s.as_bytes()).map_err(ApiError::internal)?;
                let base = gix::ObjectId::from_hex(base_s.as_bytes())
                    .ok()
                    .filter(|b| !b.is_null());
                let mut env = PassEnv {
                    r,
                    sha: id,
                    base,
                    fetched: &fetched2,
                    missing: vec![],
                    files: None,
                };
                let yaml = match yaml2 {
                    Some(y) => y,
                    None => match config::Env::load(&mut env, &config::Include::Local(cfg_path)) {
                        Ok(y) => y,
                        Err(_) => return Ok(None),
                    },
                };
                let committed = repo::commit_info(r, id).ok().map(|c| c.committer.time);
                let out = config::parse_with(&yaml, &vars2, &mut env);
                Ok(Some((out, committed, env.missing)))
            })
            .await?;
        let Some((out, committed, missing)) = pass else {
            return Ok(Err(CreateError::NoConfig));
        };
        if missing.is_empty() || !matches!(&out, Err(e) if e.contains(PENDING)) {
            parsed = Some((out, committed));
            break;
        }
        for inc in missing {
            let r = fetch_include(app, user, &perimeter, &inc).await;
            fetched.insert(include_key(&inc), r);
        }
    }
    let parsed =
        parsed.map(|(o, c)| (o.map_err(|e| e.replace(PENDING, "could not be fetched")), c));
    let Some((parsed, committed_at)) = parsed else {
        return Ok(Err(CreateError::NoConfig));
    };
    let (def, error) = match parsed {
        Ok(ParseOutcome::Pipeline(d)) => (Some(d), None),
        Ok(ParseOutcome::Filtered) => return Ok(Err(CreateError::Filtered)),
        Err(e) => (None, Some(e)),
    };
    let now = db::now();
    let mut tx = app.db.begin().await?;
    let iid: i64 = sqlx::query_scalar("UPDATE projects SET pipeline_iid_seq = pipeline_iid_seq + 1 WHERE id = ? RETURNING pipeline_iid_seq")
        .bind(p.id)
        .fetch_one(&mut *tx)
        .await?;
    let status = if error.is_some() { "failed" } else { "created" };
    let before = if before.is_empty() {
        crate::git::cmd::ZERO_SHA
    } else {
        before
    };
    let pid: i64 = sqlx::query_scalar(
        "INSERT INTO pipelines (project_id, iid, ref, tag, sha, before_sha, source, status, user_id, yaml_errors, protected, created_at, updated_at, finished_at, committed_at, parent_pipeline_id, mcp_projects) \
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(p.id)
    .bind(iid)
    .bind(pl_ref)
    .bind(tag)
    .bind(sha)
    .bind(before)
    .bind(source)
    .bind(status)
    .bind(user.map(|u| u.id))
    .bind(&error)
    .bind(protected)
    .bind(&now)
    .bind(&now)
    .bind(error.as_ref().map(|_| now.clone()))
    .bind(&committed_at)
    .bind(parent)
    .bind(perimeter.as_ref().map(|p| json!(p).to_string()))
    .fetch_one(&mut *tx)
    .await?;
    for (k, v, t) in &pipeline_vars {
        sqlx::query("INSERT OR REPLACE INTO pipeline_variables (pipeline_id, key, value_enc, variable_type) VALUES (?,?,?,?)")
            .bind(pid)
            .bind(k)
            .bind(app.key.encrypt_str(v))
            .bind(t)
            .execute(&mut *tx)
            .await?;
    }
    if let Some(d) = &def {
        let globals = vars_json(&d.variables);
        for j in &d.jobs {
            let mut defn = def_json(j);
            defn["global_variables"] = globals.clone();
            let timeout = j
                .timeout_secs
                .unwrap_or(app.cfg.default_job_timeout)
                .min(MAX_JOB_TIMEOUT) as i64;
            let jid: i64 = sqlx::query_scalar(
                "INSERT INTO jobs (project_id, pipeline_id, name, stage, stage_idx, status, when_, allow_failure, definition, tags, user_id, timeout, created_at, updated_at) \
                 VALUES (?,?,?,?,?,'created',?,?,?,?,?,?,?,?) RETURNING id",
            )
            .bind(p.id)
            .bind(pid)
            .bind(&j.name)
            .bind(&j.stage)
            .bind(j.stage_idx as i64)
            .bind(j.when.as_str())
            .bind(j.allow_failure)
            .bind(defn.to_string())
            .bind(serde_json::to_string(&j.tags).unwrap_or_else(|_| "[]".into()))
            .bind(user.map(|u| u.id))
            .bind(timeout)
            .bind(&now)
            .bind(&now)
            .fetch_one(&mut *tx)
            .await?;
            super::deploy::on_job_created(
                &mut tx,
                p.id,
                jid,
                &defn,
                pl_ref,
                sha,
                user.map(|u| u.id),
            )
            .await?;
        }
    }
    tx.commit().await?;
    if let Some(e) = error {
        pipeline_hook(app, pid).await?;
        return Ok(Err(CreateError::Invalid(pid, e)));
    }
    process(app, pid).await?;
    Ok(Ok(pid))
}

/// The variables given to a pipeline when it was created: (key, value, type).
pub async fn variables(app: &App, pipeline_id: i64) -> ApiResult<Vec<(String, String, String)>> {
    let rows: Vec<(String, Vec<u8>, String)> = sqlx::query_as(
        "SELECT key, value_enc, variable_type FROM pipeline_variables WHERE pipeline_id = ? AND value_enc IS NOT NULL",
    )
    .bind(pipeline_id)
    .fetch_all(&app.db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(k, v, t)| {
            let v = app.key.decrypt_str(&v).unwrap_or_else(|| {
                tracing::error!(pipeline_id, key = %k, "a pipeline variable cannot be decrypted");
                String::new()
            });
            (k, v, t)
        })
        .collect())
}

/// Encrypts the values that versions before migration 0014 stored in clear.
pub async fn encrypt_variables(db: &db::Db, key: &crate::crypto::MasterKey) -> Result<(), String> {
    let e = |e: sqlx::Error| format!("encrypting pipeline variables: {e}");
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT pipeline_id, key, value FROM pipeline_variables WHERE value IS NOT NULL",
    )
    .fetch_all(db)
    .await
    .map_err(e)?;
    if rows.is_empty() {
        return Ok(());
    }
    // Overwrites what it frees, so the clear text does not stay in unused pages.
    let mut conn = db.acquire().await.map_err(e)?;
    sqlx::query("PRAGMA secure_delete = ON")
        .execute(&mut *conn)
        .await
        .map_err(e)?;
    let mut tx = sqlx::Connection::begin(&mut *conn).await.map_err(e)?;
    for (id, k, v) in rows {
        sqlx::query(
            "UPDATE pipeline_variables SET value = NULL, value_enc = ? WHERE pipeline_id = ? AND key = ?",
        )
        .bind(key.encrypt_str(&v))
        .bind(id)
        .bind(k)
        .execute(&mut *tx)
        .await
        .map_err(e)?;
    }
    tx.commit().await.map_err(e)?;
    // The write-ahead log still has the pages as they were.
    for q in [
        "PRAGMA secure_delete = OFF",
        "PRAGMA wal_checkpoint(TRUNCATE)",
    ] {
        sqlx::query(q).execute(&mut *conn).await.map_err(e)?;
    }
    Ok(())
}

/// Push-triggered creation: missing config or filtered pipelines are not errors.
#[allow(clippy::too_many_arguments)]
pub async fn create(
    app: &App,
    p: &Project,
    pl_ref: &str,
    tag: bool,
    sha: &str,
    before: &str,
    source: &str,
    user: Option<&User>,
    vars: Vec<(String, String, String)>,
) -> ApiResult<Option<i64>> {
    Ok(
        match create_checked(app, p, pl_ref, tag, sha, before, source, user, vars).await? {
            Ok(id) => Some(id),
            Err(CreateError::Invalid(id, _)) => Some(id),
            Err(_) => None,
        },
    )
}

fn is_done(status: &str) -> bool {
    matches!(status, "success" | "failed" | "canceled" | "skipped")
}

/// Advances a pipeline: starts jobs whose predecessors finished, skips the ones that can't run,
/// and recomputes the pipeline status.
pub async fn process(app: &App, pipeline_id: i64) -> ApiResult<()> {
    loop {
        let jobs = latest_jobs(app, pipeline_id).await?;
        let by_name: HashMap<&str, &JobRow> = jobs.iter().map(|j| (j.name.as_str(), j)).collect();
        let mut changed = false;
        for j in jobs.iter().filter(|j| j.status == "created") {
            let def = j.def();
            let preds: Vec<&JobRow> = match def["needs"].as_array() {
                Some(needs) => needs
                    .iter()
                    .filter_map(|n| {
                        n["job"]
                            .as_str()
                            .and_then(|name| by_name.get(name).copied())
                    })
                    .collect(),
                None => jobs.iter().filter(|o| o.stage_idx < j.stage_idx).collect(),
            };
            // Manual jobs that may fail don't block later stages (GitLab semantics).
            let complete =
                |o: &JobRow| is_done(&o.status) || (o.status == "manual" && o.allow_failure);
            if !preds.iter().all(|o| complete(o)) {
                continue;
            }
            let failed = preds
                .iter()
                .any(|o| (o.status == "failed" || o.status == "canceled") && !o.allow_failure);
            let next = match (j.when_.as_str(), failed) {
                ("on_success", false) => "pending",
                ("on_failure", true) => "pending",
                ("always", _) => "pending",
                ("manual", false) => "manual",
                _ => "skipped",
            };
            // A trigger job never reaches a runner: it runs here.
            let bridge = next == "pending" && super::bridge::is_bridge(&def);
            let next = if bridge { "running" } else { next };
            let now = db::now();
            sqlx::query("UPDATE jobs SET status = ?, queued_at = CASE WHEN ? IN ('pending','running') THEN ? ELSE queued_at END, \
                         started_at = CASE WHEN ? = 'running' THEN ? ELSE started_at END, updated_at = ? WHERE id = ? AND status = 'created'")
                .bind(next)
                .bind(next)
                .bind(&now)
                .bind(next)
                .bind(&now)
                .bind(&now)
                .bind(j.id)
                .execute(&app.db)
                .await?;
            if bridge {
                super::bridge::queue(app, j.id).await?;
            } else if next == "skipped" {
                super::deploy::job_status(app, j, next).await?;
            }
            changed = true;
        }
        if !changed {
            break;
        }
    }
    update_status(app, pipeline_id).await
}

/// GitLab's composite status (allow_failure failures count as success, non-blocking manual as skipped).
pub fn composite(jobs: &[(String, bool)]) -> &'static str {
    let st: Vec<&str> = jobs
        .iter()
        .map(|(s, af)| match (s.as_str(), af) {
            ("failed" | "canceled", true) => "success",
            ("manual", true) => "skipped",
            (s, _) => s,
        })
        .collect();
    let all = |set: &[&str]| st.iter().all(|s| set.contains(s));
    let any = |s: &str| st.contains(&s);
    if st.is_empty() || all(&["skipped"]) {
        "skipped"
    } else if all(&["success", "skipped"]) {
        "success"
    } else if all(&["created"]) {
        "created"
    } else if any("running") || any("canceling") {
        "running"
    } else if any("pending") {
        if st
            .iter()
            .any(|s| matches!(*s, "success" | "failed" | "skipped"))
        {
            "running"
        } else {
            "pending"
        }
    } else if any("created") {
        "running"
    } else if any("manual") {
        "manual"
    } else if any("failed") {
        "failed"
    } else if any("canceled") {
        "canceled"
    } else {
        "failed"
    }
}

pub async fn update_status(app: &App, pipeline_id: i64) -> ApiResult<()> {
    let Some(pl) = pipeline(app, pipeline_id).await? else {
        return Ok(());
    };
    if pl.yaml_errors.is_some() {
        return Ok(());
    }
    let jobs = latest_jobs(app, pipeline_id).await?;
    let status = composite(
        &jobs
            .iter()
            .map(|j| (j.status.clone(), j.allow_failure))
            .collect::<Vec<_>>(),
    );
    if status == pl.status {
        return Ok(());
    }
    let now = db::now();
    let started = jobs.iter().filter_map(|j| j.started_at.clone()).min();
    let finished =
        matches!(status, "success" | "failed" | "canceled" | "skipped").then(|| now.clone());
    sqlx::query("UPDATE pipelines SET status = ?, updated_at = ?, started_at = COALESCE(started_at, ?), finished_at = ? WHERE id = ?")
        .bind(status)
        .bind(&now)
        .bind(started)
        .bind(finished)
        .bind(pipeline_id)
        .execute(&app.db)
        .await?;
    if status == "failed" {
        crate::api::mrs::pipeline_failed(app, &pl).await?;
    }
    if status == "success" {
        crate::api::mrs::pipeline_succeeded(app, &pl).await?;
    }
    if is_done(status) && pl.parent_pipeline_id.is_some() {
        crate::queue::enqueue(app, "bridge_done", json!({"pipeline_id": pipeline_id}), 0).await?;
    }
    pipeline_hook(app, pipeline_id).await
}

/// Marks a job finished, handles automatic retries, then advances the pipeline.
pub async fn finish_job(
    app: &App,
    j: &JobRow,
    status: &str,
    failure_reason: Option<&str>,
    exit_code: Option<i64>,
) -> ApiResult<()> {
    let now = db::now();
    let res = sqlx::query(
        "UPDATE jobs SET status = ?, failure_reason = ?, exit_code = ?, finished_at = ?, updated_at = ?, token_hash = NULL WHERE id = ? AND status IN ('pending','running','canceling','created','manual')",
    )
    .bind(status)
    .bind(failure_reason)
    .bind(exit_code)
    .bind(&now)
    .bind(&now)
    .bind(j.id)
    .execute(&app.db)
    .await?;
    if res.rows_affected() == 0 {
        return Ok(());
    }
    super::deploy::job_status(app, j, status).await?;
    if let Some(c) = super::reports::coverage(app, j).await {
        sqlx::query("UPDATE jobs SET coverage = ? WHERE id = ?")
            .bind(c)
            .bind(j.id)
            .execute(&app.db)
            .await?;
    }
    if status == "failed" && failure_reason != Some("job_canceled") {
        let max = j.def()["retry"].as_i64().unwrap_or(0);
        if j.retry_count < max {
            retry_job(app, j.id, None, true).await?;
        }
    }
    job_hook(app, j.id).await?;
    process(app, j.pipeline_id).await
}

/// Clones a job for a new attempt; the old one is marked as retried.
pub async fn retry_job(
    app: &App,
    job_id: i64,
    user: Option<&User>,
    automatic: bool,
) -> ApiResult<i64> {
    let j = job(app, job_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Job"))?;
    let pl = pipeline(app, j.pipeline_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Pipeline"))?;
    let now = db::now();
    let mut tx = app.db.begin().await?;
    sqlx::query("UPDATE jobs SET retried = 1 WHERE id = ?")
        .bind(j.id)
        .execute(&mut *tx)
        .await?;
    let new_id: i64 = sqlx::query_scalar(
        "INSERT INTO jobs (project_id, pipeline_id, name, stage, stage_idx, status, when_, allow_failure, definition, tags, user_id, timeout, retry_count, created_at, updated_at) \
         VALUES (?,?,?,?,?,'created',?,?,?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(j.project_id)
    .bind(j.pipeline_id)
    .bind(&j.name)
    .bind(&j.stage)
    .bind(j.stage_idx)
    // A manual job being re-run by a user goes straight to the queue.
    .bind(if j.when_ == "manual" && !automatic { "on_success" } else { j.when_.as_str() })
    .bind(j.allow_failure)
    .bind(&j.definition)
    .bind(&j.tags)
    .bind(user.map(|u| u.id).or(j.user_id))
    .bind(j.timeout)
    .bind(if automatic { j.retry_count + 1 } else { 0 })
    .bind(&now)
    .bind(&now)
    .fetch_one(&mut *tx)
    .await?;
    super::deploy::on_job_created(
        &mut tx,
        j.project_id,
        new_id,
        &j.def(),
        &pl.r#ref,
        &pl.sha,
        user.map(|u| u.id).or(j.user_id),
    )
    .await?;
    // Later jobs that were skipped get another chance.
    sqlx::query("UPDATE jobs SET status = 'created', updated_at = ? WHERE pipeline_id = ? AND retried = 0 AND status = 'skipped' AND stage_idx > ?")
        .bind(&now)
        .bind(j.pipeline_id)
        .bind(j.stage_idx)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE pipelines SET finished_at = NULL WHERE id = ?")
        .bind(j.pipeline_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    process(app, j.pipeline_id).await?;
    Ok(new_id)
}

pub async fn cancel_job(app: &App, j: &JobRow) -> ApiResult<()> {
    if j.status == "running" && super::bridge::is_bridge(&j.def()) {
        finish_job(app, j, "canceled", None, None).await?;
        if let Some(d) = j.downstream_pipeline_id
            && pipeline(app, d)
                .await?
                .is_some_and(|p| p.parent_pipeline_id == Some(j.pipeline_id))
        {
            Box::pin(cancel_pipeline(app, d)).await?;
        }
        return Ok(());
    }
    match j.status.as_str() {
        "running" => {
            // The runner learns about it from the Job-Status header and stops the job.
            sqlx::query("UPDATE jobs SET status = 'canceling', updated_at = ? WHERE id = ? AND status = 'running'")
                .bind(db::now())
                .bind(j.id)
                .execute(&app.db)
                .await?;
            update_status(app, j.pipeline_id).await?;
        }
        "created" | "pending" | "manual" => finish_job(app, j, "canceled", None, None).await?,
        _ => {}
    }
    Ok(())
}

pub async fn cancel_pipeline(app: &App, pipeline_id: i64) -> ApiResult<()> {
    for j in latest_jobs(app, pipeline_id).await? {
        if matches!(j.status.as_str(), "created" | "pending" | "running") {
            cancel_job(app, &j).await?;
        }
    }
    update_status(app, pipeline_id).await
}

/// Cancels the queued and running jobs of a user who is going away.
pub async fn cancel_user_jobs(app: &App, user_id: i64) -> ApiResult<()> {
    let jobs: Vec<JobRow> = sqlx::query_as(
        "SELECT * FROM jobs WHERE user_id = ? AND status IN ('created','pending','running')",
    )
    .bind(user_id)
    .fetch_all(&app.db)
    .await?;
    for j in jobs {
        cancel_job(app, &j).await?;
    }
    Ok(())
}

/// May jobs of this user run in the project? Those of a deleted user have none.
pub async fn may_run(app: &App, project_id: i64, user_id: Option<i64>) -> ApiResult<bool> {
    let Some(id) = user_id else {
        return Ok(false);
    };
    match crate::auth::user_by_id(app, id).await? {
        Some(u) => crate::auth::active_developer(app, project_id, &u).await,
        None => Ok(false),
    }
}

/// Cancels the queued and running jobs of users who may no longer run them: deleted, blocked,
/// removed from the project or left below Developer. Their tokens are refused at once
/// (`auth::job_token`).
pub async fn cancel_revoked_jobs(app: &App) -> ApiResult<()> {
    let pairs: Vec<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT DISTINCT project_id, user_id FROM jobs WHERE status IN ('created','pending','running')",
    )
    .fetch_all(&app.db)
    .await?;
    for (project_id, user_id) in pairs {
        if may_run(app, project_id, user_id).await? {
            continue;
        }
        let jobs: Vec<JobRow> = sqlx::query_as(
            "SELECT * FROM jobs WHERE project_id = ? AND user_id IS ? AND status IN ('created','pending','running')",
        )
        .bind(project_id)
        .bind(user_id)
        .fetch_all(&app.db)
        .await?;
        for j in jobs {
            cancel_job(app, &j).await?;
        }
    }
    Ok(())
}

pub async fn retry_pipeline(app: &App, pipeline_id: i64, user: Option<&User>) -> ApiResult<()> {
    for j in latest_jobs(app, pipeline_id).await? {
        if matches!(j.status.as_str(), "failed" | "canceled") {
            retry_job(app, j.id, user, false).await?;
        }
    }
    process(app, pipeline_id).await
}

pub async fn play_job(app: &App, j: &JobRow, user: &User) -> ApiResult<JobRow> {
    if j.status != "manual" {
        return Err(ApiError::bad_request("Unplayable Job"));
    }
    start_manual(app, j, Some(user.id)).await?;
    job(app, j.id)
        .await?
        .ok_or_else(|| ApiError::not_found("Job"))
}

/// Queues a manual job (a trigger job starts at once), as `user_id` when given.
pub async fn start_manual(app: &App, j: &JobRow, user_id: Option<i64>) -> ApiResult<()> {
    let bridge = super::bridge::is_bridge(&j.def());
    let now = db::now();
    let n = sqlx::query("UPDATE jobs SET status = ?, queued_at = ?, started_at = CASE WHEN ? THEN ? ELSE started_at END, updated_at = ?, user_id = COALESCE(?, user_id) WHERE id = ? AND status = 'manual'")
        .bind(if bridge { "running" } else { "pending" })
        .bind(&now)
        .bind(bridge)
        .bind(&now)
        .bind(&now)
        .bind(user_id)
        .bind(j.id)
        .execute(&app.db)
        .await?;
    if bridge && n.rows_affected() == 1 {
        super::bridge::queue(app, j.id).await?;
    }
    process(app, j.pipeline_id).await
}

pub fn log_path(app: &App, j: &JobRow) -> std::path::PathBuf {
    app.cfg
        .data_dir
        .join("job-logs")
        .join(j.project_id.to_string())
        .join(format!("{}.log", j.id))
}

pub fn artifact_path(app: &App, project_id: i64, job_id: i64) -> std::path::PathBuf {
    app.cfg
        .data_dir
        .join("artifacts")
        .join(project_id.to_string())
        .join(format!("{job_id}.zip"))
}

/// The JUnit report of a job (E5.2).
pub fn junit_path(app: &App, project_id: i64, job_id: i64) -> std::path::PathBuf {
    app.cfg
        .data_dir
        .join("artifacts")
        .join(project_id.to_string())
        .join(format!("{job_id}.junit.xml.gz"))
}

pub async fn expire_artifacts(app: &App) -> ApiResult<()> {
    let rows: Vec<(i64, i64, i64, String)> = sqlx::query_as("SELECT id, job_id, project_id, file_type FROM job_artifacts WHERE expire_at IS NOT NULL AND expire_at < ?")
        .bind(db::now())
        .fetch_all(&app.db)
        .await?;
    for (id, job_id, project_id, kind) in rows {
        let path = if kind == "junit" {
            junit_path(app, project_id, job_id)
        } else {
            artifact_path(app, project_id, job_id)
        };
        let _ = tokio::fs::remove_file(path).await;
        sqlx::query("DELETE FROM job_artifacts WHERE id = ?")
            .bind(id)
            .execute(&app.db)
            .await?;
    }
    Ok(())
}

/// After its timeout the runner ends a job by itself; one still running this long after (seconds)
/// is not being ended. Only the start time counts: a job can keep `updated_at` fresh.
const OVERTIME: i64 = 3600;

/// Running jobs the runner stopped reporting on for longer than their timeout, or that run well
/// past it, are failed.
pub async fn fail_stuck_jobs(app: &App) -> ApiResult<()> {
    let jobs: Vec<JobRow> =
        sqlx::query_as("SELECT * FROM jobs WHERE status IN ('running','canceling') AND downstream_pipeline_id IS NULL")
            .fetch_all(&app.db)
            .await?;
    let now = chrono::Utc::now();
    for j in jobs {
        let last = db::parse_time(&j.updated_at).unwrap_or(now);
        let start = j
            .started_at
            .as_deref()
            .and_then(db::parse_time)
            .unwrap_or(now);
        if (now - last).num_seconds() > j.timeout.max(600)
            || (now - start).num_seconds() > j.timeout.saturating_add(OVERTIME)
        {
            let status = if j.status == "canceling" {
                "canceled"
            } else {
                "failed"
            };
            finish_job(app, &j, status, Some("stuck_or_timeout_failure"), None).await?;
        }
    }
    // Pending jobs nobody picked up for a day.
    let stale: Vec<JobRow> =
        sqlx::query_as("SELECT * FROM jobs WHERE status = 'pending' AND queued_at < ?")
            .bind(db::in_secs(-86400))
            .fetch_all(&app.db)
            .await?;
    for j in stale {
        finish_job(app, &j, "failed", Some("stuck_or_timeout_failure"), None).await?;
    }
    Ok(())
}

pub fn duration(start: Option<&str>, end: Option<&str>) -> Option<f64> {
    let end_owned;
    let end = match end {
        Some(e) => Some(e),
        None if start.is_some() => {
            end_owned = db::now();
            Some(end_owned.as_str())
        }
        None => None,
    };
    db::secs_between(start, end)
}

pub fn pipeline_basic(app: &App, p: &Project, pl: &PipelineRow) -> Value {
    json!({
        "id": pl.id, "iid": pl.iid, "project_id": pl.project_id, "sha": pl.sha, "ref": pl.r#ref, "status": pl.status,
        "source": pl.source, "created_at": pl.created_at, "updated_at": pl.updated_at,
        "web_url": format!("{}/-/pipelines/{}", entities::project_url(app, p), pl.id),
    })
}

pub fn detailed_status(app: &App, p: &Project, status: &str, path: String) -> Value {
    let (text, label, icon) = match status {
        "success" => ("Passed", "passed", "status_success"),
        "failed" => ("Failed", "failed", "status_failed"),
        "running" => ("Running", "running", "status_running"),
        "pending" => ("Pending", "pending", "status_pending"),
        "canceled" => ("Canceled", "canceled", "status_canceled"),
        "canceling" => ("Canceling", "canceling", "status_canceled"),
        "skipped" => ("Skipped", "skipped", "status_skipped"),
        "manual" => ("Manual", "manual action", "status_manual"),
        _ => ("Created", "created", "status_created"),
    };
    let _ = (app, p);
    json!({"icon": icon, "text": text, "label": label, "group": status, "tooltip": label, "has_details": true,
           "details_path": path, "illustration": null, "favicon": format!("/assets/ci_favicons/favicon_{icon}.png"), "action": null})
}

pub async fn pipeline_full(app: &App, p: &Project, pl: &PipelineRow) -> ApiResult<Value> {
    let user = match pl.user_id {
        Some(id) => crate::auth::user_by_id(app, id).await?,
        None => None,
    };
    let mut v = pipeline_basic(app, p, pl);
    let o = v.as_object_mut().unwrap();
    let queued: Option<f64> =
        sqlx::query_scalar("SELECT MIN(queued_at) FROM jobs WHERE pipeline_id = ?")
            .bind(pl.id)
            .fetch_one(&app.db)
            .await
            .ok()
            .flatten()
            .and_then(|q: String| db::secs_between(Some(&q), pl.started_at.as_deref()));
    o.insert("before_sha".into(), json!(pl.before_sha));
    o.insert("tag".into(), json!(pl.tag));
    o.insert("yaml_errors".into(), json!(pl.yaml_errors));
    o.insert("user".into(), entities::user_opt(app, user.as_ref()));
    o.insert("started_at".into(), json!(pl.started_at));
    o.insert("finished_at".into(), json!(pl.finished_at));
    o.insert("committed_at".into(), json!(pl.committed_at));
    o.insert(
        "duration".into(),
        json!(
            db::secs_between(pl.started_at.as_deref(), pl.finished_at.as_deref()).map(|d| d as i64)
        ),
    );
    o.insert("queued_duration".into(), json!(queued.map(|q| q as i64)));
    // Pipeline coverage: the average of its jobs' (E5.2), as GitLab's string.
    let cov: Option<f64> = sqlx::query_scalar("SELECT AVG(coverage) FROM jobs WHERE pipeline_id = ? AND retried = 0 AND coverage IS NOT NULL")
        .bind(pl.id)
        .fetch_one(&app.db)
        .await?;
    o.insert("coverage".into(), json!(cov.map(|c| format!("{c:.2}"))));
    o.insert(
        "detailed_status".into(),
        detailed_status(
            app,
            p,
            &pl.status,
            format!("/{}/-/pipelines/{}", p.full_path(), pl.id),
        ),
    );
    o.insert("archived".into(), json!(false));
    o.insert("name".into(), Value::Null);
    Ok(v)
}

pub async fn job_json(
    app: &App,
    ctx: &ProjectCtx,
    j: &JobRow,
    pl: Option<&PipelineRow>,
    full: bool,
) -> ApiResult<Value> {
    let p = &ctx.project;
    let pl_owned;
    let pl = match pl {
        Some(pl) => pl,
        None => {
            pl_owned = pipeline(app, j.pipeline_id)
                .await?
                .ok_or_else(|| ApiError::not_found("Pipeline"))?;
            &pl_owned
        }
    };
    let user = match j.user_id {
        Some(id) => crate::auth::user_by_id(app, id).await?,
        None => None,
    };
    let sha = pl.sha.clone();
    let commit = app
        .repos
        .with(app.cfg.repo_path(p.id), move |r| {
            repo::commit_info(
                r,
                gix::ObjectId::from_hex(sha.as_bytes()).map_err(ApiError::internal)?,
            )
        })
        .await
        .ok()
        .map(|c| entities::commit(app, p, &c));
    let mut v = json!({
        "id": j.id, "status": j.status, "stage": j.stage, "name": j.name, "ref": pl.r#ref, "tag": pl.tag, "coverage": j.coverage,
        "allow_failure": j.allow_failure, "created_at": j.created_at, "started_at": j.started_at, "finished_at": j.finished_at,
        "erased_at": null, "duration": duration(j.started_at.as_deref(), j.finished_at.as_deref()),
        "queued_duration": duration(j.queued_at.as_deref(), j.started_at.as_deref()),
        "user": user.as_ref().map(|u| entities::user_basic(app, u)), "commit": commit, "pipeline": pipeline_basic(app, p, pl),
        "failure_reason": j.failure_reason, "web_url": format!("{}/-/jobs/{}", entities::project_url(app, p), j.id),
        "project": {"ci_job_token_scope_enabled": false},
    });
    if super::bridge::is_bridge(&j.def()) {
        // Another project's pipeline is shown only to those who read that project's code.
        let down = match j.downstream_pipeline_id {
            Some(d) => pipeline(app, d).await?,
            None => None,
        };
        v["downstream_pipeline"] = match down {
            Some(dp) if dp.project_id == p.id => pipeline_basic(app, p, &dp),
            Some(dp) => match crate::events::load_project(app, dp.project_id).await? {
                Some(dproj) if reads_code(app, ctx, &dproj).await? => {
                    pipeline_basic(app, &dproj, &dp)
                }
                _ => Value::Null,
            },
            None => Value::Null,
        };
    }
    if full {
        let art: Option<(String, i64, Option<String>)> =
            sqlx::query_as("SELECT filename, size, expire_at FROM job_artifacts WHERE job_id = ? AND file_type = 'archive'")
                .bind(j.id)
                .fetch_optional(&app.db)
                .await?;
        let runner: Option<(i64, String, bool, Option<String>)> = match j.runner_id {
            Some(id) => {
                sqlx::query_as(
                    "SELECT id, description, paused, contacted_at FROM runners WHERE id = ?",
                )
                .bind(id)
                .fetch_optional(&app.db)
                .await?
            }
            None => None,
        };
        let o = v.as_object_mut().unwrap();
        o.insert(
            "artifacts_file".into(),
            art.as_ref()
                .map(|a| json!({"filename": a.0, "size": a.1}))
                .unwrap_or(Value::Null),
        );
        let mut artifacts = vec![];
        if let Some(a) = &art {
            artifacts.push(
                json!({"file_type": "archive", "size": a.1, "filename": a.0, "file_format": "zip"}),
            );
        }
        if j.trace_size > 0 {
            artifacts.push(json!({"file_type": "trace", "size": j.trace_size, "filename": "job.log", "file_format": null}));
        }
        o.insert("artifacts".into(), json!(artifacts));
        o.insert(
            "runner".into(),
            runner
                .map(|r| json!({"id": r.0, "description": r.1, "ip_address": null, "active": !r.2, "paused": r.2, "is_shared": true,
                    "runner_type": "instance_type", "name": "gitlab-runner", "online": super::runner::online(r.3.as_deref()),
                    "status": super::runner::status(r.2, r.3.as_deref())}))
                .unwrap_or(Value::Null),
        );
        o.insert("runner_manager".into(), Value::Null);
        o.insert("artifacts_expire_at".into(), json!(art.and_then(|a| a.2)));
        o.insert("archived".into(), json!(false));
        o.insert("tag_list".into(), json!(j.tag_list()));
    }
    Ok(v)
}

/// Does the caller of `ctx` read the code of another project? (A job token reads only its own.)
pub(crate) async fn reads_code(app: &App, ctx: &ProjectCtx, p: &Project) -> ApiResult<bool> {
    let user = ctx.user.as_ref().filter(|_| ctx.job_id.is_none());
    let level = match user {
        Some(u) => perm::member_level(app, p, u.id).await?,
        None => None,
    };
    Ok(perm::visible(p, user, level)
        && (p.visibility != "private"
            || user.is_some_and(|u| u.is_admin)
            || level.unwrap_or(0) >= REPORTER))
}

async fn pipeline_hook(app: &App, pipeline_id: i64) -> ApiResult<()> {
    let any: Option<(i64,)> = sqlx::query_as(
        "SELECT w.id FROM webhooks w JOIN pipelines p ON p.project_id = w.project_id WHERE p.id = ? AND w.pipeline_events = 1 LIMIT 1",
    )
    .bind(pipeline_id)
    .fetch_optional(&app.db)
    .await?;
    if any.is_none() {
        return Ok(());
    }
    let Some(pl) = pipeline(app, pipeline_id).await? else {
        return Ok(());
    };
    let Some(p) = crate::events::load_project(app, pl.project_id).await? else {
        return Ok(());
    };
    let user = match pl.user_id {
        Some(id) => crate::auth::user_by_id(app, id).await?,
        None => None,
    };
    let jobs = latest_jobs(app, pl.id).await?;
    let mut stages: Vec<String> = vec![];
    for j in &jobs {
        if !stages.contains(&j.stage) {
            stages.push(j.stage.clone());
        }
    }
    // The keys only: events are stored in clear, in the queue and in the delivery history.
    let vars: Vec<String> =
        sqlx::query_scalar("SELECT key FROM pipeline_variables WHERE pipeline_id = ?")
            .bind(pl.id)
            .fetch_all(&app.db)
            .await?;
    let sha = pl.sha.clone();
    let web = entities::project_url(app, &p);
    let commit = app
        .repos
        .with(app.cfg.repo_path(p.id), move |r| repo::commit_info(r, gix::ObjectId::from_hex(sha.as_bytes()).map_err(ApiError::internal)?))
        .await
        .ok()
        .map(|c| json!({"id": c.id, "message": c.message, "title": c.title(), "timestamp": c.committer.time,
            "url": format!("{web}/-/commit/{}", c.id), "author": {"name": c.author.name, "email": c.author.email}}));
    let builds: Vec<Value> = jobs
        .iter()
        .map(|j| {
            json!({"id": j.id, "stage": j.stage, "name": j.name, "status": j.status, "created_at": j.created_at,
                "started_at": j.started_at, "finished_at": j.finished_at,
                "duration": duration(j.started_at.as_deref(), j.finished_at.as_deref()),
                "queued_duration": duration(j.queued_at.as_deref(), j.started_at.as_deref()),
                "failure_reason": j.failure_reason, "exit_code": j.exit_code, "when": j.when_, "manual": j.when_ == "manual",
                "allow_failure": j.allow_failure, "user": crate::webhooks::user_json(app, user.as_ref()), "runner": null,
                "artifacts_file": {"filename": null, "size": null}, "environment": null})
        })
        .collect();
    let body = json!({
        "object_kind": "pipeline",
        "object_attributes": {
            "id": pl.id, "iid": pl.iid, "name": null, "ref": pl.r#ref, "tag": pl.tag, "sha": pl.sha, "before_sha": pl.before_sha,
            "source": pl.source, "status": pl.status, "detailed_status": detailed_status(app, &p, &pl.status, String::new())["label"],
            "stages": stages, "created_at": pl.created_at, "finished_at": pl.finished_at,
            "duration": db::secs_between(pl.started_at.as_deref(), pl.finished_at.as_deref()).map(|d| d as i64),
            "queued_duration": null, "protected_ref": pl.protected, "default_branch": p.default_branch.as_deref() == Some(pl.r#ref.as_str()),
            "variables": vars.iter().map(|k| json!({"key": k})).collect::<Vec<_>>(),
            "url": format!("{web}/-/pipelines/{}", pl.id), "root_pipeline_id": null,
        },
        "merge_request": null, "user": crate::webhooks::user_json(app, user.as_ref()), "project": crate::webhooks::project_json(app, &p),
        "commit": commit, "builds": builds, "bridges": [], "source_pipeline": null,
    });
    crate::webhooks::trigger(app, p.id, "pipeline_events", "Pipeline Hook", body, None).await
}

pub async fn job_hook(app: &App, job_id: i64) -> ApiResult<()> {
    let Some(j) = job(app, job_id).await? else {
        return Ok(());
    };
    let any: Option<(i64,)> =
        sqlx::query_as("SELECT id FROM webhooks WHERE project_id = ? AND job_events = 1 LIMIT 1")
            .bind(j.project_id)
            .fetch_optional(&app.db)
            .await?;
    if any.is_none() {
        return Ok(());
    }
    let Some(pl) = pipeline(app, j.pipeline_id).await? else {
        return Ok(());
    };
    let Some(p) = crate::events::load_project(app, j.project_id).await? else {
        return Ok(());
    };
    let user = match j.user_id {
        Some(id) => crate::auth::user_by_id(app, id).await?,
        None => None,
    };
    let web = entities::project_url(app, &p);
    let sha = pl.sha.clone();
    let c = app
        .repos
        .with(app.cfg.repo_path(p.id), move |r| {
            repo::commit_info(
                r,
                gix::ObjectId::from_hex(sha.as_bytes()).map_err(ApiError::internal)?,
            )
        })
        .await
        .ok();
    let fmt_utc = |s: &Option<String>| {
        s.as_deref()
            .and_then(db::parse_time)
            .map(|t| t.format("%Y-%m-%d %H:%M:%S UTC").to_string())
    };
    let body = json!({
        "object_kind": "build", "ref": pl.r#ref, "tag": pl.tag, "before_sha": pl.before_sha, "sha": pl.sha,
        "retries_count": j.retry_count, "build_id": j.id, "build_name": j.name, "build_stage": j.stage, "build_status": j.status,
        "build_created_at": fmt_utc(&Some(j.created_at.clone())), "build_started_at": fmt_utc(&j.started_at),
        "build_finished_at": fmt_utc(&j.finished_at), "build_created_at_iso": j.created_at, "build_started_at_iso": j.started_at,
        "build_finished_at_iso": j.finished_at, "build_duration": duration(j.started_at.as_deref(), j.finished_at.as_deref()),
        "build_queued_duration": duration(j.queued_at.as_deref(), j.started_at.as_deref()),
        "build_allow_failure": j.allow_failure, "build_failure_reason": j.failure_reason.clone().unwrap_or_else(|| "unknown_failure".into()),
        "pipeline_id": pl.id, "runner": null, "project_id": p.id, "project_name": p.full_name(),
        "user": crate::webhooks::user_json(app, user.as_ref()),
        "commit": {"id": pl.id, "name": null, "sha": pl.sha, "message": c.as_ref().map(|c| c.message.clone()),
            "author_name": c.as_ref().map(|c| c.author.name.clone()), "author_email": c.as_ref().map(|c| c.author.email.clone()),
            "author_url": null, "status": pl.status,
            "duration": db::secs_between(pl.started_at.as_deref(), pl.finished_at.as_deref()).map(|d| d as i64),
            "started_at": fmt_utc(&pl.started_at), "finished_at": fmt_utc(&pl.finished_at),
            "started_at_iso": pl.started_at, "finished_at_iso": pl.finished_at},
        "repository": {"name": p.name, "url": format!("{web}.git"), "description": p.description, "homepage": web,
            "git_ssh_url": null, "git_http_url": format!("{web}.git"), "visibility_level": crate::webhooks::visibility_level(&p.visibility)},
        "project": crate::webhooks::project_json(app, &p),
        "environment": j.def()["environment"].as_object().map(|e| json!({"name": e.get("name"), "action": e.get("action"), "deployment_tier": e.get("deployment_tier")})),
        "source_pipeline": null,
    });
    crate::webhooks::trigger(app, p.id, "job_events", "Job Hook", body, None).await
}

#[cfg(test)]
mod tests {
    use super::composite;

    fn c(v: &[(&str, bool)]) -> &'static str {
        composite(
            &v.iter()
                .map(|(s, a)| (s.to_string(), *a))
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn composite_status() {
        assert_eq!(c(&[("success", false), ("skipped", false)]), "success");
        assert_eq!(c(&[("success", false), ("failed", true)]), "success");
        assert_eq!(c(&[("success", false), ("failed", false)]), "failed");
        assert_eq!(c(&[("success", false), ("pending", false)]), "running");
        assert_eq!(c(&[("pending", false), ("created", false)]), "pending");
        assert_eq!(c(&[("success", false), ("manual", true)]), "success");
        assert_eq!(c(&[("success", false), ("manual", false)]), "manual");
        assert_eq!(c(&[("canceled", false), ("success", false)]), "canceled");
        assert_eq!(c(&[("created", false)]), "created");
    }
}
