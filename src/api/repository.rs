//! Repository API: tree, files, blame, compare, archive, branches, tags, commits, statuses.

use std::process::Stdio;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};

use super::{created, no_content};
use crate::auth::Auth;
use crate::auth::routes::ClientIp;
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::git::cmd::{self, ZERO_SHA};
use crate::git::hooks::RefUpdate;
use crate::git::repo::{self, CommitInfo, DiffFile, DiffLimits};
use crate::models::{DEVELOPER, MAINTAINER};
use crate::params::{Params, paginated, pagination_headers};
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    let p = "/api/v4/projects/{id}/repository";
    Router::new()
        .route(&format!("{p}/tree"), get(tree))
        .route(
            &format!("{p}/files/{{file_path}}"),
            get(file)
                .post(super::files::create_file)
                .put(super::files::update_file)
                .delete(super::files::delete_file),
        )
        .route(&format!("{p}/files/{{file_path}}/raw"), get(file_raw))
        .route(&format!("{p}/files/{{file_path}}/blame"), get(blame))
        .route(&format!("{p}/blobs/{{sha}}/raw"), get(blob_raw))
        .route(&format!("{p}/compare"), get(compare))
        .route(&format!("{p}/{{archive}}"), get(archive))
        .route(&format!("{p}/branches"), get(branches).post(create_branch))
        .route(
            &format!("{p}/branches/{{branch}}"),
            get(get_branch).delete(delete_branch),
        )
        .route(&format!("{p}/tags"), get(tags).post(create_tag))
        .route(
            &format!("{p}/tags/{{tag}}"),
            get(get_tag).delete(delete_tag),
        )
        .route(
            &format!("{p}/commits"),
            get(commits).post(super::files::create_commit),
        )
        .route(&format!("{p}/commits/{{sha}}"), get(commit))
        .route(&format!("{p}/commits/{{sha}}/diff"), get(commit_diff))
        .route(
            &format!("{p}/commits/{{sha}}/comments"),
            get(commit_comments).post(add_commit_comment),
        )
        .route(&format!("{p}/commits/{{sha}}/statuses"), get(statuses))
        .route("/api/v4/projects/{id}/statuses/{sha}", post(set_status))
}

/// `git check-ref-format`-like validation for branch and tag names.
pub fn valid_ref_name(n: &str) -> bool {
    !n.is_empty()
        && !n.starts_with("refs/")
        && n.len() <= 255
        && n != "HEAD"
        && !n.starts_with(['-', '/', '.'])
        && !n.ends_with(['/', '.'])
        && !n.ends_with(".lock")
        && !n.contains("..")
        && !n.contains("//")
        && !n.contains("@{")
        && !n.contains("/.")
        && !n.chars().any(|c| c.is_control() || " ~^:?*[\\".contains(c))
}

pub fn oid(s: &str) -> ApiResult<gix::ObjectId> {
    gix::ObjectId::from_hex(s.as_bytes()).map_err(|_| ApiError::not_found("Commit"))
}

pub async fn code_ctx(app: &App, auth: &Auth, id: &str) -> ApiResult<ProjectCtx> {
    let ctx = perm::project_ctx(app, auth, id).await?;
    ctx.require_code()?;
    Ok(ctx)
}

/// Resolves `rev` (default: default branch) to a commit id, 404 otherwise.
pub async fn resolve(app: &App, ctx: &ProjectCtx, rev: Option<String>) -> ApiResult<gix::ObjectId> {
    let rev = rev
        .or_else(|| ctx.project.default_branch.clone())
        .ok_or_else(|| ApiError::not_found("Commit"))?;
    app.repos
        .with(app.cfg.repo_path(ctx.id()), move |r| {
            repo::resolve_commit(r, &rev).ok_or_else(|| ApiError::not_found("Commit"))
        })
        .await
}

pub async fn commit_info(app: &App, project_id: i64, id: gix::ObjectId) -> ApiResult<CommitInfo> {
    app.repos
        .with(app.cfg.repo_path(project_id), move |r| {
            repo::commit_info(r, id)
        })
        .await
}

fn diff_json(f: &DiffFile) -> Value {
    json!({
        "diff": f.diff, "collapsed": f.collapsed, "too_large": f.too_large, "new_path": f.new_path, "old_path": f.old_path,
        "a_mode": f.a_mode, "b_mode": f.b_mode, "new_file": f.new_file, "renamed_file": f.renamed_file, "deleted_file": f.deleted_file,
        "generated_file": false,
    })
}

/// gitrs extension: a diff cut at `limits.max_diff_files` says so (the MCP tools report it).
pub fn mark_overflow(r: &mut Response, overflow: bool) {
    if overflow {
        r.headers_mut()
            .insert("x-gitrs-diff-overflow", HeaderValue::from_static("true"));
    }
}

pub fn limits(app: &App) -> DiffLimits {
    DiffLimits {
        max_files: app.cfg.max_diff_files,
        max_lines: app.cfg.max_diff_lines,
        max_bytes: app.cfg.max_diff_file_size,
    }
}

pub async fn diff(
    app: &App,
    project_id: i64,
    old: Option<gix::ObjectId>,
    new: gix::ObjectId,
) -> ApiResult<(Vec<DiffFile>, bool)> {
    let l = limits(app);
    app.repos
        .with(app.cfg.repo_path(project_id), move |r| {
            repo::diff(r, old, new, &l)
        })
        .await
}

async fn tree(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let page = p.page()?;
    let path = p.str("path").unwrap_or_default();
    let recursive = p.flag("recursive")?;
    let rev = p.text("ref").or_else(|| ctx.project.default_branch.clone());
    let entries = match rev {
        None => Some(vec![]),
        Some(rev) => {
            app.repos
                .with(app.cfg.repo_path(ctx.id()), move |r| {
                    if repo::is_empty(r) {
                        return Ok(Some(vec![]));
                    }
                    let c =
                        repo::resolve_commit(r, &rev).ok_or_else(|| ApiError::not_found("Tree"))?;
                    repo::tree(r, c, &path, recursive)
                })
                .await?
        }
    };
    let entries = entries.ok_or_else(|| ApiError::not_found("Tree"))?;
    let total = entries.len() as i64;
    let items = entries
        .iter()
        .skip(page.offset() as usize)
        .take(page.limit() as usize)
        .map(
            |e| json!({"id": e.id, "name": e.name, "type": e.kind, "path": e.path, "mode": e.mode}),
        )
        .collect();
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

const MAX_API_BLOB: u64 = 10 << 20;

pub(super) async fn last_commit_for(
    app: &App,
    project_id: i64,
    commit: gix::ObjectId,
    path: &str,
) -> ApiResult<Option<String>> {
    let out = cmd::run(
        app,
        &app.cfg.repo_path(project_id),
        &["log", "-1", "--format=%H", &commit.to_string(), "--", path],
        None,
        &[],
    )
    .await?;
    Ok(out.ok().then(|| out.text()).filter(|s| !s.is_empty()))
}

async fn file(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, file_path)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let rev = p.req("ref")?;
    let commit = resolve(&app, &ctx, Some(rev.clone()))
        .await
        .map_err(|_| ApiError::not_found("File"))?;
    let fp = file_path.clone();
    let meta = app
        .repos
        .with(app.cfg.repo_path(ctx.id()), move |r| {
            repo::blob_meta(r, commit, &fp)
        })
        .await?
        .ok_or_else(|| ApiError::not_found("File"))?;
    if meta.size > MAX_API_BLOB {
        return Err(ApiError::bad_request(
            "File is too large to be returned as JSON; use the /raw endpoint",
        ));
    }
    let bid = meta.id;
    let data = app
        .repos
        .with(app.cfg.repo_path(ctx.id()), move |r| {
            repo::read_blob(r, bid)
        })
        .await?;
    let last = last_commit_for(&app, ctx.id(), commit, &file_path).await?;
    Ok(Json(json!({
        "file_name": file_path.rsplit('/').next().unwrap_or(&file_path), "file_path": file_path, "size": meta.size,
        "encoding": "base64", "content_sha256": crate::crypto::sha256_hex(&data), "ref": rev, "blob_id": meta.id.to_string(),
        "commit_id": commit.to_string(), "last_commit_id": last, "execute_filemode": meta.mode == "100755",
        "content": base64::engine::general_purpose::STANDARD.encode(&data),
    })))
}

/// Streams a blob with safe headers (never rendered as HTML by the browser).
pub async fn stream_blob(
    app: &App,
    client: &str,
    project_id: i64,
    blob: gix::ObjectId,
    size: u64,
    name: &str,
    download: bool,
) -> ApiResult<Response> {
    let mime = mime_guess::from_path(name).first();
    let image = mime
        .as_ref()
        .is_some_and(|m| m.type_() == "image" && m.subtype() != "svg");
    let head = if size <= (1 << 20) {
        let data = app
            .repos
            .with(app.cfg.repo_path(project_id), move |r| {
                repo::read_blob(r, blob)
            })
            .await?;
        let binary = repo::is_binary(&data);
        (Body::from(data), binary)
    } else {
        // Large blobs are streamed by `git cat-file`, outside the server's memory.
        let permit = cmd::client_permit(app, client).await?;
        let mut c = cmd::command(app, Some(&app.cfg.repo_path(project_id)));
        c.args(["cat-file", "blob", &blob.to_string()])
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let child = c.spawn().map_err(ApiError::internal)?;
        (
            Body::from_stream(cmd::stream_output(child, false, permit)),
            true,
        )
    };
    let (body, binary) = head;
    let ctype = if image {
        mime.map(|m| m.to_string()).unwrap()
    } else if binary {
        "application/octet-stream".into()
    } else {
        "text/plain; charset=utf-8".into()
    };
    let mut r = Response::new(body);
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_str(&ctype).unwrap());
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox; default-src 'none'; img-src 'self' data:"),
    );
    let safe: String = name
        .rsplit('/')
        .next()
        .unwrap_or(name)
        .chars()
        .filter(|c| c.is_ascii_graphic() && *c != '"' && *c != '\\')
        .collect();
    let disp = if download || (binary && !image) {
        "attachment"
    } else {
        "inline"
    };
    if let Ok(v) = HeaderValue::from_str(&format!("{disp}; filename=\"{safe}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(r)
}

async fn file_raw(
    State(app): State<AppState>,
    auth: Auth,
    ClientIp(ip): ClientIp,
    Path((id, file_path)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let commit = resolve(&app, &ctx, p.text("ref"))
        .await
        .map_err(|_| ApiError::not_found("File"))?;
    let fp = file_path.clone();
    let meta = app
        .repos
        .with(app.cfg.repo_path(ctx.id()), move |r| {
            repo::blob_meta(r, commit, &fp)
        })
        .await?
        .ok_or_else(|| ApiError::not_found("File"))?;
    // `lfs=true`: the content an LFS pointer stands for, if stored for this project (E4.4).
    if p.flag("lfs")? && meta.size <= 512 {
        let id = meta.id;
        let data = app
            .repos
            .with(app.cfg.repo_path(ctx.id()), move |r| repo::read_blob(r, id))
            .await?;
        if let Some((oid, size)) = crate::git::lfs::parse_pointer(&data) {
            let linked: Option<i64> = sqlx::query_scalar(
                "SELECT 1 FROM lfs_objects_projects WHERE project_id = ? AND oid = ?",
            )
            .bind(ctx.id())
            .bind(&oid)
            .fetch_optional(&app.db)
            .await?;
            if linked.is_some() {
                let mut r = crate::git::lfs::serve(&app, &oid, size).await;
                let name = file_path
                    .rsplit('/')
                    .next()
                    .unwrap_or(&file_path)
                    .replace('"', "");
                if let Ok(v) =
                    axum::http::HeaderValue::from_str(&format!("attachment; filename=\"{name}\""))
                {
                    r.headers_mut()
                        .insert(axum::http::header::CONTENT_DISPOSITION, v);
                }
                r.headers_mut().insert(
                    axum::http::header::X_CONTENT_TYPE_OPTIONS,
                    axum::http::HeaderValue::from_static("nosniff"),
                );
                return Ok(r);
            }
        }
    }
    stream_blob(
        &app,
        &cmd::client_key(auth.user_id(), ip),
        ctx.id(),
        meta.id,
        meta.size,
        &file_path,
        p.flag("download")?,
    )
    .await
}

async fn blob_raw(
    State(app): State<AppState>,
    auth: Auth,
    ClientIp(ip): ClientIp,
    Path((id, sha)): Path<(String, String)>,
) -> ApiResult<Response> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let blob = gix::ObjectId::from_hex(sha.as_bytes()).map_err(|_| ApiError::not_found("Blob"))?;
    let size = app
        .repos
        .with(app.cfg.repo_path(ctx.id()), move |r| {
            repo::blob_size(r, blob)
        })
        .await?
        .ok_or_else(|| ApiError::not_found("Blob"))?;
    let client = cmd::client_key(auth.user_id(), ip);
    stream_blob(&app, &client, ctx.id(), blob, size, &sha, false).await
}

async fn blame(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, file_path)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let commit = resolve(&app, &ctx, Some(p.req("ref")?))
        .await
        .map_err(|_| ApiError::not_found("File"))?;
    let range = p.value("range").cloned();
    let (start, end) = match &range {
        Some(r) => {
            let s = Params::from_map(r.as_object().cloned().unwrap_or_default());
            (s.i64("start")?, s.i64("end")?)
        }
        None => (None, None),
    };
    let mut ranges = blame_ranges(&app, ctx.id(), commit, &file_path, start.zip(end)).await?;
    entities::attach_commit_users(&app, &mut ranges).await?;
    Ok(Json(json!(ranges)))
}

/// `git blame --porcelain`, parsed as it streams.
pub async fn blame_ranges(
    app: &App,
    project_id: i64,
    commit: gix::ObjectId,
    path: &str,
    range: Option<(i64, i64)>,
) -> ApiResult<Vec<Value>> {
    let _permit = cmd::permit(app).await?;
    let mut c = cmd::command(app, Some(&app.cfg.repo_path(project_id)));
    c.args(["blame", "--porcelain"]);
    let lr;
    if let Some((s, e)) = range {
        if s < 1 || e < s {
            return Err(ApiError::bad_request(
                "range[start] and range[end] must be positive and ordered",
            ));
        }
        lr = format!("-L{s},{e}");
        c.arg(&lr);
    }
    c.arg(commit.to_string())
        .arg("--")
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = c.spawn().map_err(ApiError::internal)?;
    let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();
    let mut commits: std::collections::HashMap<String, serde_json::Map<String, Value>> =
        Default::default();
    let mut out: Vec<Value> = vec![];
    let mut cur_sha = String::new();
    let mut last_sha = String::new();
    while let Some(line) = lines.next_line().await.map_err(ApiError::internal)? {
        if let Some(text) = line.strip_prefix('\t') {
            if cur_sha == last_sha
                && let Some(Value::Object(last)) = out.last_mut()
                && let Some(Value::Array(ls)) = last.get_mut("lines")
            {
                ls.push(json!(text));
                continue;
            }
            let info = commits.get(&cur_sha).cloned().unwrap_or_default();
            let tz = |t: Option<&Value>, z: Option<&Value>| -> Value {
                let secs = t
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0);
                let off = z.and_then(|v| v.as_str()).unwrap_or("+0000");
                let sign = if off.starts_with('-') { -1 } else { 1 };
                let h: i32 = off.get(1..3).and_then(|x| x.parse().ok()).unwrap_or(0);
                let m: i32 = off.get(3..5).and_then(|x| x.parse().ok()).unwrap_or(0);
                let fo = chrono::FixedOffset::east_opt(sign * (h * 3600 + m * 60))
                    .unwrap_or(chrono::FixedOffset::east_opt(0).unwrap());
                use chrono::TimeZone;
                json!(
                    fo.timestamp_opt(secs, 0)
                        .single()
                        .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, false))
                )
            };
            out.push(json!({
                "commit": {
                    "id": cur_sha, "parent_ids": info.get("previous").map(|p| json!([p])).unwrap_or(json!([])),
                    "message": info.get("summary").cloned().unwrap_or(json!("")),
                    "authored_date": tz(info.get("author-time"), info.get("author-tz")),
                    "author_name": info.get("author").cloned().unwrap_or(Value::Null),
                    "author_email": info.get("author-mail").and_then(|v| v.as_str()).map(|s| s.trim_matches(['<', '>']).to_string()),
                    "committed_date": tz(info.get("committer-time"), info.get("committer-tz")),
                    "committer_name": info.get("committer").cloned().unwrap_or(Value::Null),
                    "committer_email": info.get("committer-mail").and_then(|v| v.as_str()).map(|s| s.trim_matches(['<', '>']).to_string()),
                },
                "lines": [text],
            }));
            last_sha = cur_sha.clone();
            continue;
        }
        let first = line.split(' ').next().unwrap_or("");
        if first.len() == 40 && first.chars().all(|c| c.is_ascii_hexdigit()) {
            cur_sha = first.to_string();
            commits.entry(cur_sha.clone()).or_default();
        } else if let Some((k, v)) = line.split_once(' ') {
            let v = if k == "previous" {
                v.split(' ').next().unwrap_or("").to_string()
            } else {
                v.to_string()
            };
            commits
                .entry(cur_sha.clone())
                .or_default()
                .insert(k.to_string(), json!(v));
        }
    }
    let status = child.wait().await.map_err(ApiError::internal)?;
    if !status.success() && out.is_empty() {
        return Err(ApiError::not_found("File"));
    }
    Ok(out)
}

async fn compare(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    if p.has("from_project_id") && p.i64("from_project_id")? != Some(ctx.id()) {
        return Err(ApiError::bad_request(
            "comparing across projects is not supported",
        ));
    }
    let from_ref = p.req("from")?;
    let to_ref = p.req("to")?;
    let from = resolve(&app, &ctx, Some(from_ref.clone())).await?;
    let to = resolve(&app, &ctx, Some(to_ref.clone())).await?;
    let straight = p.flag("straight")?;
    let base = if straight {
        Some(from)
    } else {
        app.repos
            .with(app.cfg.repo_path(ctx.id()), move |r| {
                repo::merge_base(r, from, to)
            })
            .await?
    };
    let commits = app
        .repos
        .with(app.cfg.repo_path(ctx.id()), move |r| {
            repo::commits_between(r, base, to, 1000)
        })
        .await?;
    let (files, overflow) = diff(&app, ctx.id(), base, to).await?;
    let head = commit_info(&app, ctx.id(), to).await?;
    let mut v = json!({
        "commit": if commits.is_empty() { Value::Null } else { entities::commit(&app, &ctx.project, &head) },
        "commits": commits.iter().rev().map(|c| entities::commit(&app, &ctx.project, c)).collect::<Vec<_>>(),
        "diffs": files.iter().map(diff_json).collect::<Vec<_>>(),
        "compare_timeout": false, "compare_same_ref": from == to,
        "web_url": format!("{}/-/compare/{}...{}", entities::project_url(&app, &ctx.project), from_ref, to_ref),
    });
    entities::attach_commit_users(&app, std::slice::from_mut(&mut v)).await?;
    let mut r = Json(v).into_response();
    mark_overflow(&mut r, overflow);
    Ok(r)
}

async fn archive(
    State(app): State<AppState>,
    auth: Auth,
    ClientIp(ip): ClientIp,
    Path((id, seg)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    let format = match seg.as_str() {
        "archive" | "archive.tar.gz" | "archive.tgz" => "tar.gz",
        "archive.tar" => "tar",
        "archive.zip" => "zip",
        s if s.starts_with("archive.") => {
            return Err(ApiError::bad_request(format!(
                "archive format {} is not supported (use tar.gz, tar or zip)",
                &s[8..]
            )));
        }
        _ => return Err(ApiError::not_found("")),
    };
    let ctx = code_ctx(&app, &auth, &id).await?;
    let sha = resolve(&app, &ctx, p.text("sha")).await?;
    let rev_name: String = p
        .text("sha")
        .or_else(|| ctx.project.default_branch.clone())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let prefix = format!("{}-{}", ctx.project.path, rev_name);
    let permit = cmd::client_permit(&app, &cmd::client_key(auth.user_id(), ip)).await?;
    let mut c = cmd::command(&app, Some(&app.cfg.repo_path(ctx.id())));
    c.arg("archive")
        .arg(format!("--format={format}"))
        .arg(format!("--prefix={prefix}/"))
        .arg(sha.to_string());
    if let Some(path) = p.text("path") {
        c.arg("--").arg(path);
    }
    c.stdout(Stdio::piped()).stderr(Stdio::null());
    let child = c.spawn().map_err(ApiError::internal)?;
    let mut r = Response::new(Body::from_stream(cmd::stream_output(child, false, permit)));
    let h = r.headers_mut();
    let ct = match format {
        "zip" => "application/zip",
        "tar" => "application/x-tar",
        _ => "application/gzip",
    };
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{prefix}.{format}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(r)
}

// ---- Branches ----

async fn branch_json(
    app: &App,
    ctx: &ProjectCtx,
    name: &str,
    target: &str,
    default_head: Option<gix::ObjectId>,
) -> ApiResult<Value> {
    let id = oid(target)?;
    let c = commit_info(app, ctx.id(), id).await?;
    let merged = match default_head {
        Some(d) if Some(name) != ctx.project.default_branch.as_deref() => app
            .repos
            .with(app.cfg.repo_path(ctx.id()), move |r| {
                repo::is_ancestor(r, id, d)
            })
            .await
            .unwrap_or(false),
        _ => false,
    };
    let rules = crate::git::hooks::protected_branches(app, ctx.id()).await?;
    let rule = crate::git::hooks::matching_rule(&rules, name);
    let can_push = match rule {
        Some(r) => r.push_access_level > 0 && ctx.access >= r.push_access_level,
        None => ctx.access >= DEVELOPER,
    };
    Ok(json!({
        "name": name, "commit": entities::commit(app, &ctx.project, &c), "merged": merged, "protected": rule.is_some(),
        "developers_can_push": rule.is_some_and(|r| r.push_access_level == DEVELOPER),
        "developers_can_merge": rule.is_some_and(|r| r.merge_access_level == DEVELOPER),
        "can_push": can_push, "default": ctx.project.default_branch.as_deref() == Some(name),
        "web_url": format!("{}/-/tree/{name}", entities::project_url(app, &ctx.project)),
    }))
}

pub(super) async fn default_head(app: &App, ctx: &ProjectCtx) -> Option<gix::ObjectId> {
    let b = ctx.project.default_branch.clone()?;
    app.repos
        .with(app.cfg.repo_path(ctx.id()), move |r| {
            Ok(repo::resolve_commit(r, &format!("refs/heads/{b}")))
        })
        .await
        .ok()
        .flatten()
}

async fn branches(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let page = p.page()?;
    let mut list = app
        .repos
        .with(app.cfg.repo_path(ctx.id()), repo::branches)
        .await?;
    if let Some(s) = p.text("search") {
        let (pre, suf) = (s.starts_with('^'), s.ends_with('$'));
        let core = s
            .trim_start_matches('^')
            .trim_end_matches('$')
            .to_lowercase();
        list.retain(|b| {
            let n = b.name.to_lowercase();
            match (pre, suf) {
                (true, true) => n == core,
                (true, false) => n.starts_with(&core),
                (false, true) => n.ends_with(&core),
                _ => n.contains(&core),
            }
        });
    }
    if let Some(r) = p.text("regex") {
        let re = regex::Regex::new(&r).map_err(|_| ApiError::param("regex is invalid"))?;
        list.retain(|b| re.is_match(&b.name));
    }
    let total = list.len() as i64;
    let dh = default_head(&app, &ctx).await;
    let mut items = vec![];
    for b in list
        .iter()
        .skip(page.offset() as usize)
        .take(page.limit() as usize)
    {
        items.push(branch_json(&app, &ctx, &b.name, &b.target, dh).await?);
    }
    entities::attach_commit_users(&app, &mut items).await?;
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

async fn find_branch(app: &App, ctx: &ProjectCtx, name: &str) -> ApiResult<String> {
    let n = name.to_string();
    app.repos
        .with(app.cfg.repo_path(ctx.id()), move |r| {
            Ok(repo::branches(r)?
                .into_iter()
                .find(|b| b.name == n)
                .map(|b| b.target))
        })
        .await?
        .ok_or_else(|| ApiError::not_found("Branch"))
}

async fn get_branch(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, branch)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let target = find_branch(&app, &ctx, &branch).await?;
    let dh = default_head(&app, &ctx).await;
    let mut v = branch_json(&app, &ctx, &branch, &target, dh).await?;
    entities::attach_commit_users(&app, std::slice::from_mut(&mut v)).await?;
    Ok(Json(v))
}

async fn create_branch(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let name = p.req("branch")?;
    if !valid_ref_name(&name) {
        return Err(ApiError::bad_request("Branch name is invalid"));
    }
    let rules = crate::git::hooks::protected_branches(&app, ctx.id()).await?;
    if let Some(r) = crate::git::hooks::matching_rule(&rules, &name)
        && (r.push_access_level == 0 || ctx.access < r.push_access_level)
        && ctx.access < MAINTAINER
    {
        return Err(ApiError::forbidden_msg(
            "You are not allowed to create protected branches on this project.",
        ));
    }
    let target = resolve(&app, &ctx, Some(p.req("ref")?))
        .await
        .map_err(|_| ApiError::bad_request("Invalid reference name"))?;
    let refname = format!("refs/heads/{name}");
    if !cmd::update_ref(
        &app,
        &app.cfg.repo_path(ctx.id()),
        &refname,
        &target.to_string(),
        Some(ZERO_SHA),
    )
    .await?
    {
        return Err(ApiError::bad_request(format!(
            "Branch already exists: {name}"
        )));
    }
    crate::events::on_push(
        &app,
        ctx.id(),
        auth.user_id(),
        vec![RefUpdate {
            old: ZERO_SHA.into(),
            new: target.to_string(),
            refname,
            force: false,
        }],
    )
    .await?;
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let dh = default_head(&app, &ctx).await;
    Ok(created(
        branch_json(&app, &ctx, &name, &target.to_string(), dh).await?,
    ))
}

async fn delete_branch(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, branch)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    if ctx.project.default_branch.as_deref() == Some(branch.as_str()) {
        return Err(ApiError::bad_request(
            "The default branch of a project cannot be deleted.",
        ));
    }
    let rules = crate::git::hooks::protected_branches(&app, ctx.id()).await?;
    if crate::git::hooks::matching_rule(&rules, &branch).is_some() {
        ctx.require(MAINTAINER)?;
    }
    let mut target = find_branch(&app, &ctx, &branch).await?;
    // gitrs extension: `expected_sha` deletes only if the branch still points there.
    if let Some(e) = p.text("expected_sha") {
        if e != target {
            return Err(ApiError::conflict(format!(
                "Branch {branch} points to {target}, not {e}"
            )));
        }
        target = e;
    }
    let refname = format!("refs/heads/{branch}");
    if !cmd::update_ref(
        &app,
        &app.cfg.repo_path(ctx.id()),
        &refname,
        ZERO_SHA,
        Some(&target),
    )
    .await?
    {
        return Err(ApiError::conflict("Branch was updated concurrently"));
    }
    crate::events::on_push(
        &app,
        ctx.id(),
        auth.user_id(),
        vec![RefUpdate {
            old: target,
            new: ZERO_SHA.into(),
            refname,
            force: false,
        }],
    )
    .await?;
    Ok(no_content())
}

// ---- Tags ----

async fn tag_json(app: &App, ctx: &ProjectCtx, t: &repo::RefInfo) -> ApiResult<Value> {
    let c = commit_info(app, ctx.id(), oid(&t.target)?).await?;
    let release: Option<(String, String)> = sqlx::query_as(
        "SELECT tag_name, description FROM releases WHERE project_id = ? AND tag_name = ?",
    )
    .bind(ctx.id())
    .bind(&t.name)
    .fetch_optional(&app.db)
    .await?;
    let (message, created_at, target) = match &t.annotation {
        Some((m, tagger)) => (
            json!(m.trim_end()),
            json!(tagger.as_ref().map(|s| s.time.clone())),
            json!(t.target),
        ),
        None => (json!(""), Value::Null, json!(t.target)),
    };
    let tag_obj: Option<String> = {
        let n = t.name.clone();
        app.repos
            .with(app.cfg.repo_path(ctx.id()), move |r| {
                Ok(r.try_find_reference(format!("refs/tags/{n}").as_str())
                    .ok()
                    .flatten()
                    .and_then(|rf| rf.target().try_id().map(|i| i.to_string())))
            })
            .await?
    };
    Ok(json!({
        "name": t.name, "message": message, "target": tag_obj.map(Value::String).unwrap_or(target),
        "commit": entities::commit(app, &ctx.project, &c),
        "release": release.map(|(n, d)| json!({"tag_name": n, "description": d})), "protected": false, "created_at": created_at,
    }))
}

async fn tags(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let page = p.page()?;
    let mut list = app
        .repos
        .with(app.cfg.repo_path(ctx.id()), repo::tags)
        .await?;
    if let Some(s) = p.text("search") {
        let core = s.trim_start_matches('^').trim_end_matches('$').to_string();
        list.retain(|t| {
            if s.starts_with('^') {
                t.name.starts_with(&core)
            } else if s.ends_with('$') {
                t.name.ends_with(&core)
            } else {
                t.name.contains(&core)
            }
        });
    }
    // GitLab default: newest first by commit date; `order_by=name` sorts by name.
    let mut dated = vec![];
    for t in list {
        let c = commit_info(&app, ctx.id(), oid(&t.target)?).await?;
        dated.push((c.committer.time.clone(), t));
    }
    match p.str("order_by").as_deref() {
        Some("name") => dated.sort_by(|a, b| a.1.name.cmp(&b.1.name)),
        _ => dated.sort_by(|a, b| a.0.cmp(&b.0)),
    }
    if p.str("sort").as_deref() != Some("asc") {
        dated.reverse();
    }
    let total = dated.len() as i64;
    let mut items = vec![];
    for (_, t) in dated
        .iter()
        .skip(page.offset() as usize)
        .take(page.limit() as usize)
    {
        items.push(tag_json(&app, &ctx, t).await?);
    }
    entities::attach_commit_users(&app, &mut items).await?;
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

pub async fn find_tag(app: &App, ctx: &ProjectCtx, name: &str) -> ApiResult<Option<repo::RefInfo>> {
    let n = name.to_string();
    app.repos
        .with(app.cfg.repo_path(ctx.id()), move |r| {
            Ok(repo::tags(r)?.into_iter().find(|t| t.name == n))
        })
        .await
}

async fn get_tag(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, tag)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let t = find_tag(&app, &ctx, &tag)
        .await?
        .ok_or_else(|| ApiError::not_found("Tag"))?;
    let mut v = tag_json(&app, &ctx, &t).await?;
    entities::attach_commit_users(&app, std::slice::from_mut(&mut v)).await?;
    Ok(Json(v))
}

/// Creates a tag (annotated if `message` is given). Used by the tags and releases APIs.
pub async fn make_tag(
    app: &App,
    ctx: &ProjectCtx,
    name: &str,
    rev: &str,
    message: Option<&str>,
) -> ApiResult<()> {
    ctx.require(DEVELOPER)?;
    if !valid_ref_name(name) {
        return Err(ApiError::bad_request("Tag name invalid"));
    }
    let target = resolve(app, ctx, Some(rev.to_string()))
        .await
        .map_err(|_| ApiError::bad_request("Target ref is invalid"))?;
    let dir = app.cfg.repo_path(ctx.id());
    let user = ctx.user()?;
    let refname = format!("refs/tags/{name}");
    let obj = match message.filter(|m| !m.trim().is_empty()) {
        Some(m) => {
            let env = cmd::identity_env(&user.name, &cmd::user_email(app, user).await);
            let body = format!(
                "object {target}\ntype commit\ntag {name}\ntagger {} <{}> {} +0000\n\n{}\n",
                user.name,
                cmd::user_email(app, user).await,
                chrono::Utc::now().timestamp(),
                m.trim_end()
            );
            cmd::run_ok(app, &dir, &["mktag"], Some(body.as_bytes()), &env)
                .await?
                .text()
        }
        None => target.to_string(),
    };
    if !cmd::update_ref(app, &dir, &refname, &obj, Some(ZERO_SHA)).await? {
        return Err(ApiError::bad_request(format!("Tag {name} already exists")));
    }
    crate::events::on_push(
        app,
        ctx.id(),
        Some(user.id),
        vec![RefUpdate {
            old: ZERO_SHA.into(),
            new: obj,
            refname,
            force: false,
        }],
    )
    .await
}

async fn create_tag(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let name = p.req("tag_name")?;
    make_tag(
        &app,
        &ctx,
        &name,
        &p.req("ref")?,
        p.str("message").as_deref(),
    )
    .await?;
    let t = find_tag(&app, &ctx, &name)
        .await?
        .ok_or_else(|| ApiError::internal("tag vanished"))?;
    Ok(created(tag_json(&app, &ctx, &t).await?))
}

async fn delete_tag(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, tag)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let refname = format!("refs/tags/{tag}");
    let n = refname.clone();
    let old = app
        .repos
        .with(app.cfg.repo_path(ctx.id()), move |r| {
            Ok(r.try_find_reference(n.as_str())
                .ok()
                .flatten()
                .and_then(|rf| rf.target().try_id().map(|i| i.to_string())))
        })
        .await?
        .ok_or_else(|| ApiError::not_found("Tag"))?;
    // gitrs extension: `expected_sha` (the tag's `target`) deletes only if unchanged.
    if let Some(e) = p.text("expected_sha")
        && e != old
    {
        return Err(ApiError::conflict(format!(
            "Tag {tag} points to {old}, not {e}"
        )));
    }
    if !cmd::update_ref(
        &app,
        &app.cfg.repo_path(ctx.id()),
        &refname,
        ZERO_SHA,
        Some(&old),
    )
    .await?
    {
        return Err(ApiError::conflict("Tag was updated concurrently"));
    }
    crate::events::on_push(
        &app,
        ctx.id(),
        auth.user_id(),
        vec![RefUpdate {
            old,
            new: ZERO_SHA.into(),
            refname,
            force: false,
        }],
    )
    .await?;
    Ok(no_content())
}

// ---- Commits ----

fn parse_date(s: Option<String>) -> ApiResult<Option<i64>> {
    match s {
        None => Ok(None),
        Some(s) => chrono::DateTime::parse_from_rfc3339(&s)
            .map(|d| d.timestamp())
            .or_else(|_| {
                chrono::NaiveDate::parse_from_str(&s, "%Y-%m-%d")
                    .map(|d| d.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp())
            })
            .map(Some)
            .map_err(|_| ApiError::param("date is invalid")),
    }
}

async fn commits(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let page = p.page()?;
    if p.flag("all")? || p.flag("first_parent")? {
        return Err(ApiError::bad_request(
            "all and first_parent are not supported by gitrs",
        ));
    }
    let start = match resolve(&app, &ctx, p.text("ref_name")).await {
        Ok(s) => s,
        Err(_) if p.text("ref_name").is_none() => {
            return Ok(paginated(&app.cfg.external_url, &p, page, vec![], Some(0)));
        }
        Err(e) => return Err(e),
    };
    let since = parse_date(p.text("since"))?;
    let until = parse_date(p.text("until"))?;
    let path = p.text("path");
    let author = p.text("author");
    let list: Vec<CommitInfo> = match (path, author) {
        (None, None) => {
            let (skip, limit) = (page.offset() as usize, page.limit() as usize);
            app.repos
                .with(app.cfg.repo_path(ctx.id()), move |r| {
                    repo::log(r, start, skip, limit, until, since)
                })
                .await?
        }
        // History of one path or author walks everything: done by `git log`, outside the process.
        (path, author) => {
            let mut args = vec![
                "log".to_string(),
                "--format=%H".into(),
                format!("--skip={}", page.offset()),
                format!("-n{}", page.limit()),
            ];
            if let Some(s) = since {
                args.push(format!("--since=@{s}"));
            }
            if let Some(u) = until {
                args.push(format!("--until=@{u}"));
            }
            if let Some(a) = author {
                // GitLab matches the author name or e-mail as a case-insensitive substring.
                args.extend([
                    format!("--author={a}"),
                    "--fixed-strings".into(),
                    "--regexp-ignore-case".into(),
                ]);
            }
            args.extend([start.to_string(), "--".into()]);
            args.extend(path);
            let a: Vec<&str> = args.iter().map(String::as_str).collect();
            let out = cmd::run_ok(&app, &app.cfg.repo_path(ctx.id()), &a, None, &[]).await?;
            let ids: Vec<gix::ObjectId> = out
                .text()
                .lines()
                .filter_map(|l| gix::ObjectId::from_hex(l.trim().as_bytes()).ok())
                .collect();
            app.repos
                .with(app.cfg.repo_path(ctx.id()), move |r| {
                    ids.into_iter().map(|i| repo::commit_info(r, i)).collect()
                })
                .await?
        }
    };
    let with_stats = p.flag("with_stats")?;
    let mut items = vec![];
    for c in &list {
        let mut v = entities::commit(&app, &ctx.project, c);
        if with_stats {
            v["stats"] = stats(&app, ctx.id(), c).await?;
        }
        items.push(v);
    }
    entities::attach_commit_users(&app, &mut items).await?;
    let mut r = Json(Value::Array(items)).into_response();
    let has_more = list.len() as i64 == page.per_page;
    pagination_headers(
        r.headers_mut(),
        &app.cfg.external_url,
        &p,
        page,
        None,
        has_more,
    );
    Ok(r)
}

async fn stats(app: &App, project_id: i64, c: &CommitInfo) -> ApiResult<Value> {
    let parent = c
        .parents
        .first()
        .and_then(|p| gix::ObjectId::from_hex(p.as_bytes()).ok());
    let (files, _) = diff(app, project_id, parent, oid(&c.id)?).await?;
    let (a, d) = files
        .iter()
        .fold((0, 0), |(a, d), f| (a + f.additions, d + f.deletions));
    Ok(json!({"additions": a, "deletions": d, "total": a + d}))
}

async fn commit(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sha)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let cid = resolve(&app, &ctx, Some(sha)).await?;
    let mut v = commit_detail(&app, &ctx, cid).await?;
    if !p.bool("stats")?.unwrap_or(true) {
        v.as_object_mut().map(|o| o.remove("stats"));
    }
    Ok(Json(v))
}

/// The commit entity of `GET /repository/commits/:sha` (with stats, status and last pipeline).
pub(super) async fn commit_detail(
    app: &App,
    ctx: &ProjectCtx,
    cid: gix::ObjectId,
) -> ApiResult<Value> {
    let c = commit_info(app, ctx.id(), cid).await?;
    let mut v = entities::commit(app, &ctx.project, &c);
    entities::attach_commit_users(app, std::slice::from_mut(&mut v)).await?;
    v["stats"] = stats(app, ctx.id(), &c).await?;
    let pl: Option<crate::ci::pipeline::PipelineRow> = sqlx::query_as(
        "SELECT * FROM pipelines WHERE project_id = ? AND sha = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(ctx.id())
    .bind(&c.id)
    .fetch_optional(&app.db)
    .await?;
    v["status"] = json!(pl.as_ref().map(|p| p.status.clone()));
    v["project_id"] = json!(ctx.id());
    v["last_pipeline"] = match &pl {
        Some(pl) => crate::ci::pipeline::pipeline_full(app, &ctx.project, pl).await?,
        None => Value::Null,
    };
    Ok(v)
}

async fn commit_diff(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sha)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let page = p.page()?;
    let cid = resolve(&app, &ctx, Some(sha)).await?;
    let c = commit_info(&app, ctx.id(), cid).await?;
    let parent = c
        .parents
        .first()
        .and_then(|x| gix::ObjectId::from_hex(x.as_bytes()).ok());
    let (files, overflow) = diff(&app, ctx.id(), parent, cid).await?;
    let total = files.len() as i64;
    let items = files
        .iter()
        .skip(page.offset() as usize)
        .take(page.limit() as usize)
        .map(diff_json)
        .collect();
    let mut r = paginated(&app.cfg.external_url, &p, page, items, Some(total));
    mark_overflow(&mut r, overflow);
    Ok(r)
}

#[derive(sqlx::FromRow)]
struct CommitNoteRow {
    body: String,
    position: Option<String>,
    author_id: i64,
    created_at: String,
}

async fn commit_comments(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sha)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let page = p.page()?;
    let cid = resolve(&app, &ctx, Some(sha)).await?;
    let rows: Vec<CommitNoteRow> = sqlx::query_as(
        "SELECT body, position, author_id, created_at FROM notes WHERE project_id = ? AND noteable_type = 'Commit' AND commit_sha = ? AND system = 0 ORDER BY id LIMIT ? OFFSET ?",
    )
    .bind(ctx.id())
    .bind(cid.to_string())
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let (total,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM notes WHERE project_id = ? AND noteable_type = 'Commit' AND commit_sha = ? AND system = 0")
        .bind(ctx.id())
        .bind(cid.to_string())
        .fetch_one(&app.db)
        .await?;
    let users =
        entities::users_by_ids(&app, &rows.iter().map(|r| r.author_id).collect::<Vec<_>>()).await?;
    let items = rows
        .iter()
        .map(|r| {
            let pos: Value = r.position.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null);
            json!({"note": r.body, "path": pos["path"], "line": pos["line"], "line_type": pos["line_type"],
                   "author": entities::user_opt(&app, users.get(&r.author_id)), "created_at": r.created_at})
        })
        .collect();
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

async fn add_commit_comment(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sha)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    ctx.require_participate()?;
    let user = ctx.user()?.clone();
    let cid = resolve(&app, &ctx, Some(sha)).await?;
    let note = p.req("note")?;
    let path = p.text("path");
    let line = p.i64("line")?;
    let line_type = p.str("line_type");
    if line_type
        .as_deref()
        .is_some_and(|t| t != "new" && t != "old")
    {
        return Err(ApiError::param("line_type does not have a valid value"));
    }
    let position = path.as_ref().map(|pa| json!({"path": pa, "line": line, "line_type": line_type.clone().unwrap_or_else(|| "new".into())}));
    let note_id = super::notes::insert_note(
        &app,
        ctx.id(),
        "Commit",
        None,
        Some(&cid.to_string()),
        user.id,
        &note,
        position,
        None,
        false,
    )
    .await?;
    crate::webhooks::note_event(&app, &ctx.project, note_id, &user).await?;
    Ok(created(
        json!({"note": note, "path": path, "line": line, "line_type": line_type, "author": entities::user_basic(&app, &user), "created_at": db::now()}),
    ))
}

#[derive(sqlx::FromRow)]
struct StatusRow {
    id: i64,
    sha: String,
    r#ref: Option<String>,
    name: String,
    status: String,
    description: Option<String>,
    target_url: Option<String>,
    coverage: Option<f64>,
    author_id: Option<i64>,
    created_at: String,
    started_at: Option<String>,
    finished_at: Option<String>,
}

async fn statuses(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sha)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let page = p.page()?;
    let cid = resolve(&app, &ctx, Some(sha)).await?.to_string();
    let mut items: Vec<Value> = vec![];
    let pls: Vec<crate::ci::pipeline::PipelineRow> =
        sqlx::query_as("SELECT * FROM pipelines WHERE project_id = ? AND sha = ? ORDER BY id")
            .bind(ctx.id())
            .bind(&cid)
            .fetch_all(&app.db)
            .await?;
    let all = p.flag("all")?;
    for pl in &pls {
        if p.text("ref").is_some_and(|r| r != pl.r#ref) {
            continue;
        }
        let jobs: Vec<crate::ci::pipeline::JobRow> =
            sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
                "SELECT * FROM jobs WHERE pipeline_id = ?{} ORDER BY id",
                if all { "" } else { " AND retried = 0" }
            )))
            .bind(pl.id)
            .fetch_all(&app.db)
            .await?;
        let users = entities::users_by_ids(
            &app,
            &jobs.iter().filter_map(|j| j.user_id).collect::<Vec<_>>(),
        )
        .await?;
        for j in jobs {
            if p.text("stage").is_some_and(|s| s != j.stage)
                || p.text("name").is_some_and(|n| n != j.name)
            {
                continue;
            }
            items.push(json!({
                "id": j.id, "sha": pl.sha, "ref": pl.r#ref, "status": j.status, "name": j.name,
                "target_url": format!("{}/-/jobs/{}", entities::project_url(&app, &ctx.project), j.id), "description": null,
                "created_at": j.created_at, "started_at": j.started_at, "finished_at": j.finished_at, "allow_failure": j.allow_failure,
                "coverage": null, "pipeline_id": pl.id, "author": entities::user_opt(&app, j.user_id.and_then(|u| users.get(&u))),
            }));
        }
    }
    let ext: Vec<StatusRow> = sqlx::query_as("SELECT id, sha, ref, name, status, description, target_url, coverage, author_id, created_at, started_at, finished_at FROM commit_statuses WHERE project_id = ? AND sha = ? ORDER BY id")
        .bind(ctx.id())
        .bind(&cid)
        .fetch_all(&app.db)
        .await?;
    let users = entities::users_by_ids(
        &app,
        &ext.iter().filter_map(|s| s.author_id).collect::<Vec<_>>(),
    )
    .await?;
    for s in ext {
        if p.text("ref")
            .is_some_and(|r| Some(r) != s.r#ref.clone().filter(|x| !x.is_empty()))
            || p.text("name").is_some_and(|n| n != s.name)
        {
            continue;
        }
        items.push(status_json(&app, &s, &users));
    }
    let total = items.len() as i64;
    let items = items
        .into_iter()
        .skip(page.offset() as usize)
        .take(page.limit() as usize)
        .collect();
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

fn status_json(
    app: &App,
    s: &StatusRow,
    users: &std::collections::HashMap<i64, crate::models::User>,
) -> Value {
    json!({
        "id": s.id, "sha": s.sha, "ref": s.r#ref.as_deref().filter(|r| !r.is_empty()), "status": s.status, "name": s.name, "target_url": s.target_url,
        "description": s.description, "created_at": s.created_at, "started_at": s.started_at, "finished_at": s.finished_at,
        "allow_failure": false, "coverage": s.coverage, "pipeline_id": null,
        "author": entities::user_opt(app, s.author_id.and_then(|u| users.get(&u))),
    })
}

async fn set_status(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sha)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let state = p.req("state")?;
    if !matches!(
        state.as_str(),
        "pending" | "running" | "success" | "failed" | "canceled" | "skipped"
    ) {
        return Err(ApiError::param("state does not have a valid value"));
    }
    if p.has("pipeline_id") {
        return Err(ApiError::bad_request(
            "pipeline_id is not supported by gitrs",
        ));
    }
    let cid = resolve(&app, &ctx, Some(sha)).await?.to_string();
    let name = p
        .text("name")
        .or_else(|| p.text("context"))
        .unwrap_or_else(|| "default".into());
    // Stored as '' when absent so the (project, sha, name, ref) upsert key works (NULLs never conflict).
    let r#ref = p.text("ref").unwrap_or_default();
    let now = db::now();
    let started = matches!(
        state.as_str(),
        "running" | "success" | "failed" | "canceled"
    )
    .then(|| now.clone());
    let finished = matches!(
        state.as_str(),
        "success" | "failed" | "canceled" | "skipped"
    )
    .then(|| now.clone());
    sqlx::query(
        "INSERT INTO commit_statuses (project_id, sha, ref, name, status, description, target_url, coverage, author_id, created_at, started_at, finished_at) \
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(project_id, sha, name, ref) DO UPDATE SET status = excluded.status, \
         description = excluded.description, target_url = excluded.target_url, coverage = excluded.coverage, author_id = excluded.author_id, \
         started_at = COALESCE(commit_statuses.started_at, excluded.started_at), finished_at = excluded.finished_at",
    )
    .bind(ctx.id())
    .bind(&cid)
    .bind(&r#ref)
    .bind(&name)
    .bind(&state)
    .bind(p.str("description"))
    .bind(p.text("target_url"))
    .bind(p.str("coverage").and_then(|c| c.parse::<f64>().ok()))
    .bind(auth.user_id())
    .bind(&now)
    .bind(started)
    .bind(finished)
    .execute(&app.db)
    .await?;
    let row: StatusRow = sqlx::query_as(
        "SELECT id, sha, ref, name, status, description, target_url, coverage, author_id, created_at, started_at, finished_at FROM commit_statuses \
         WHERE project_id = ? AND sha = ? AND name = ? AND ref = ?",
    )
    .bind(ctx.id())
    .bind(&cid)
    .bind(&name)
    .bind(&r#ref)
    .fetch_one(&app.db)
    .await?;
    let users =
        entities::users_by_ids(&app, &row.author_id.into_iter().collect::<Vec<_>>()).await?;
    Ok(created(status_json(&app, &row, &users)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn ref_names() {
        assert!(super::valid_ref_name("feature/x-1"));
        assert!(!super::valid_ref_name("a..b"));
        assert!(!super::valid_ref_name("-x"));
        assert!(!super::valid_ref_name("x.lock"));
        assert!(!super::valid_ref_name("a b"));
        assert!(!super::valid_ref_name("HEAD"));
    }
}
