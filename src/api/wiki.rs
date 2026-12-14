//! Project wikis (SPEC-EVOLUTIVA E6.2): a bare repository `<project_id>.wiki.git`, cloned and
//! pushed as `<path>.wiki.git`. Pages are markdown files (`<slug>.md`, at any depth); `_sidebar`
//! is a page like the others. Writes are commits made with git plumbing on a temporary index.

use std::path::{Path as FsPath, PathBuf};

use axum::body::Body;
use axum::extract::{Multipart, Path, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use super::{created, no_content};
use crate::auth::Auth;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::git::cmd::{self, ZERO_SHA};
use crate::models::{DEVELOPER, User};
use crate::params::Params;
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

/// The wiki's branch.
pub const BRANCH: &str = "main";
const UPLOADS: &str = "uploads/";

pub fn router() -> Router<AppState> {
    let w = "/api/v4/projects/{id}/wikis";
    Router::new()
        .route(w, get(list).post(create))
        .route(
            &format!("{w}/attachments"),
            post(attach).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route(
            &format!("{w}/{{slug}}"),
            get(show).put(update).delete(remove),
        )
        .route("/-/projects/{id}/wikis/{slug}/history", get(history))
        .route("/-/projects/{id}/wikis/{slug}/diff", get(diff))
        .route("/-/projects/{id}/wikis/-/raw/{*path}", get(raw))
}

/// The wiki repository, created empty on first use.
pub async fn ensure_repo(app: &App, project_id: i64) -> ApiResult<PathBuf> {
    let dir = app.cfg.wiki_path(project_id);
    if !dir.exists() {
        cmd::init_bare(app, &dir, BRANCH).await?;
    }
    Ok(dir)
}

fn title_of(slug: &str) -> String {
    slug.rsplit('/').next().unwrap_or(slug).replace('-', " ")
}

fn slug_of(title: &str) -> String {
    title.trim().trim_matches('/').replace(' ', "-")
}

/// Page slugs: non-empty path segments, none hidden or `..`, outside `uploads/`.
fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !s.starts_with(UPLOADS)
        && s.split('/').all(|seg| {
            !seg.is_empty()
                && !seg.starts_with('.')
                && !seg.chars().any(|c| c.is_control() || c == '\\')
        })
}

fn page_json(slug: &str, content: Option<String>) -> Value {
    let mut v =
        json!({"format": "markdown", "slug": slug, "title": title_of(slug), "encoding": "UTF-8"});
    if let Some(c) = content {
        v["content"] = json!(c);
    }
    v
}

async fn read_ctx(app: &App, auth: &Auth, id: &str) -> ApiResult<ProjectCtx> {
    // Anyone who sees the project reads its wiki.
    perm::project_ctx(app, auth, id).await
}

/// Markdown files of the wiki at `rev`, as slugs.
async fn pages(app: &App, pid: i64, rev: &str) -> ApiResult<Vec<String>> {
    let dir = app.cfg.wiki_path(pid);
    if !dir.exists() {
        return Ok(vec![]);
    }
    let out = cmd::run(
        app,
        &dir,
        &["ls-tree", "-r", "-z", "--name-only", rev],
        None,
        &[],
    )
    .await?;
    if !out.ok() {
        return Ok(vec![]); // no commit yet
    }
    let mut v: Vec<String> = out
        .stdout
        .split(|b| *b == 0)
        .filter_map(|p| std::str::from_utf8(p).ok())
        .filter(|p| !p.starts_with(UPLOADS))
        .filter_map(|p| p.strip_suffix(".md"))
        .map(str::to_string)
        .collect();
    v.sort_by_key(|s| s.to_lowercase());
    Ok(v)
}

async fn content(app: &App, pid: i64, rev: &str, path: &str) -> ApiResult<Option<Vec<u8>>> {
    let dir = app.cfg.wiki_path(pid);
    if !dir.exists() {
        return Ok(None);
    }
    let spec = format!("{rev}:{path}");
    let out = cmd::run(app, &dir, &["cat-file", "blob", &spec], None, &[]).await?;
    Ok(out.ok().then_some(out.stdout))
}

/// One commit on the wiki branch: each change writes (`Some`) or removes (`None`) a path; a blob
/// may also be given as a file to hash (`attach`). Returns the new commit.
async fn commit(
    app: &App,
    pid: i64,
    user: &User,
    message: &str,
    changes: Vec<(String, Option<Vec<u8>>)>,
    file: Option<(&str, &FsPath)>,
) -> ApiResult<String> {
    // Paths end with a NUL in the index input below.
    let paths = changes.iter().map(|c| c.0.as_str());
    if paths.chain(file.map(|f| f.0)).any(|p| p.contains('\0')) {
        return Err(ApiError::bad_request("a file name cannot contain NUL"));
    }
    let dir = ensure_repo(app, pid).await?;
    let refname = format!("refs/heads/{BRANCH}");
    let parent = cmd::run(
        app,
        &dir,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{refname}^{{commit}}"),
        ],
        None,
        &[],
    )
    .await?;
    let parent = parent.ok().then(|| parent.text());
    let index = std::env::temp_dir().join(format!(
        "gitrs-wiki-index-{}",
        crate::crypto::random_alnum(16)
    ));
    let env = [("GIT_INDEX_FILE", index.to_string_lossy().into_owned())];
    let res: ApiResult<String> = async {
        match &parent {
            Some(p) => cmd::run_ok(app, &dir, &["read-tree", p], None, &env).await?,
            None => cmd::run_ok(app, &dir, &["read-tree", "--empty"], None, &env).await?,
        };
        let mut entries = vec![];
        for (path, data) in &changes {
            match data {
                Some(d) => {
                    let sha =
                        cmd::run_ok(app, &dir, &["hash-object", "-w", "--stdin"], Some(d), &[])
                            .await?
                            .text();
                    entries.push(format!("100644 {sha}\t{path}\0"));
                }
                None => entries.push(format!("0 {ZERO_SHA}\t{path}\0")),
            }
        }
        if let Some((path, f)) = file {
            let sha = cmd::run_ok(
                app,
                &dir,
                &["hash-object", "-w", &f.to_string_lossy()],
                None,
                &[],
            )
            .await?
            .text();
            entries.push(format!("100644 {sha}\t{path}\0"));
        }
        cmd::run_ok(
            app,
            &dir,
            &["update-index", "-z", "--index-info"],
            Some(entries.concat().as_bytes()),
            &env,
        )
        .await?;
        Ok(cmd::run_ok(app, &dir, &["write-tree"], None, &env)
            .await?
            .text())
    }
    .await;
    let _ = std::fs::remove_file(&index);
    let tree = res?;
    let email = cmd::user_email(app, user).await;
    let ident = cmd::identity_env(&user.name, &email);
    let mut args = vec!["commit-tree".to_string(), tree];
    if let Some(p) = &parent {
        args.extend(["-p".into(), p.clone()]);
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let new = cmd::run_ok(app, &dir, &args, Some(message.as_bytes()), &ident)
        .await?
        .text();
    let old = parent.unwrap_or_else(|| ZERO_SHA.to_string());
    if !cmd::update_ref(app, &dir, &refname, &new, Some(&old)).await? {
        return Err(ApiError::conflict(
            "The wiki was changed by someone else meanwhile; try again",
        ));
    }
    Ok(new)
}

#[allow(clippy::too_many_arguments)]
async fn hook(
    app: &App,
    ctx: &ProjectCtx,
    user: &User,
    slug: &str,
    action: &str,
    message: &str,
    sha: &str,
    text: Option<&str>,
) -> ApiResult<()> {
    let web = entities::project_url(app, &ctx.project);
    let body = json!({
        "object_kind": "wiki_page", "user": crate::webhooks::user_json(app, Some(user)),
        "project": crate::webhooks::project_json(app, &ctx.project),
        "wiki": {"web_url": format!("{web}/-/wikis/home"), "git_ssh_url": null, "git_http_url": format!("{web}.wiki.git"),
            "path_with_namespace": format!("{}.wiki", ctx.project.full_path()), "default_branch": BRANCH},
        "object_attributes": {"title": title_of(slug), "content": text, "format": "markdown", "message": message, "slug": slug,
            "url": format!("{web}/-/wikis/{slug}"), "action": action, "diff_url": format!("{web}/-/wikis/{slug}/diff?version_id={sha}"),
            "version_id": sha},
    });
    crate::webhooks::trigger(
        app,
        ctx.id(),
        "wiki_page_events",
        "Wiki Page Hook",
        body,
        None,
    )
    .await
}

fn check_format(p: &Params) -> ApiResult<()> {
    match p.str("format").as_deref() {
        None | Some("markdown") => Ok(()),
        Some(_) => Err(ApiError::bad_request(
            "format: only markdown pages are supported by gitrs",
        )),
    }
}

async fn list(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = read_ctx(&app, &auth, &id).await?;
    let with = p.flag("with_content")?;
    let mut out = vec![];
    for s in pages(&app, ctx.id(), "HEAD").await? {
        let c = match with {
            true => content(&app, ctx.id(), "HEAD", &format!("{s}.md"))
                .await?
                .map(|b| String::from_utf8_lossy(&b).into_owned()),
            false => None,
        };
        out.push(page_json(&s, c));
    }
    Ok(Json(Value::Array(out)))
}

async fn show(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, slug)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = read_ctx(&app, &auth, &id).await?;
    let rev = p
        .text("version")
        .filter(|v| v.len() >= 7 && v.chars().all(|c| c.is_ascii_hexdigit()))
        .unwrap_or_else(|| "HEAD".into());
    let text = content(&app, ctx.id(), &rev, &format!("{slug}.md"))
        .await?
        .ok_or_else(|| ApiError::not_found("Wiki Page"))?;
    let text = String::from_utf8_lossy(&text).into_owned();
    let text = if p.flag("render_html")? {
        crate::markdown::render(&text, Some(&ctx.project))
    } else {
        text
    };
    Ok(Json(page_json(&slug, Some(text))))
}

async fn create(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let user = ctx.user()?.clone();
    check_format(&p)?;
    let title = p.req("title")?;
    let slug = slug_of(&title);
    if !valid_slug(&slug) {
        return Err(ApiError::validation("title", "is invalid"));
    }
    if pages(&app, ctx.id(), "HEAD")
        .await?
        .iter()
        .any(|s| s.eq_ignore_ascii_case(&slug))
    {
        return Err(ApiError::bad_request(
            "Duplicate page: A page with that title already exists",
        ));
    }
    let text = p.str("content").unwrap_or_default();
    let message = p
        .text("message")
        .unwrap_or_else(|| format!("Create {slug}"));
    let sha = commit(
        &app,
        ctx.id(),
        &user,
        &message,
        vec![(format!("{slug}.md"), Some(text.clone().into_bytes()))],
        None,
    )
    .await?;
    hook(
        &app,
        &ctx,
        &user,
        &slug,
        "create",
        &message,
        &sha,
        Some(&text),
    )
    .await?;
    Ok(created(page_json(&slug, Some(text))))
}

/// `PUT P/wikis/:slug`: new content and/or a new title (which moves the page).
async fn update(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, slug)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let user = ctx.user()?.clone();
    check_format(&p)?;
    let old = content(&app, ctx.id(), "HEAD", &format!("{slug}.md"))
        .await?
        .ok_or_else(|| ApiError::not_found("Wiki Page"))?;
    let new_slug = match p.text("title") {
        Some(t) => slug_of(&t),
        None => slug.clone(),
    };
    if !valid_slug(&new_slug) {
        return Err(ApiError::validation("title", "is invalid"));
    }
    if new_slug != slug
        && pages(&app, ctx.id(), "HEAD")
            .await?
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&new_slug))
    {
        return Err(ApiError::bad_request(
            "Duplicate page: A page with that title already exists",
        ));
    }
    let text = p
        .str("content")
        .unwrap_or_else(|| String::from_utf8_lossy(&old).into_owned());
    let mut changes = vec![];
    if new_slug != slug {
        changes.push((format!("{slug}.md"), None));
    }
    changes.push((format!("{new_slug}.md"), Some(text.clone().into_bytes())));
    let message = p
        .text("message")
        .unwrap_or_else(|| format!("Update {new_slug}"));
    let sha = commit(&app, ctx.id(), &user, &message, changes, None).await?;
    hook(
        &app,
        &ctx,
        &user,
        &new_slug,
        "update",
        &message,
        &sha,
        Some(&text),
    )
    .await?;
    Ok(Json(page_json(&new_slug, Some(text))))
}

async fn remove(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, slug)): Path<(String, String)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let user = ctx.user()?.clone();
    content(&app, ctx.id(), "HEAD", &format!("{slug}.md"))
        .await?
        .ok_or_else(|| ApiError::not_found("Wiki Page"))?;
    let message = format!("Delete {slug}");
    let sha = commit(
        &app,
        ctx.id(),
        &user,
        &message,
        vec![(format!("{slug}.md"), None)],
        None,
    )
    .await?;
    hook(&app, &ctx, &user, &slug, "delete", &message, &sha, None).await?;
    Ok(no_content())
}

/// `POST P/wikis/attachments` (field `file`): committed to `uploads/<hash>/<name>`; streamed to a
/// temporary file, at most `limits.max_upload_size`.
async fn attach(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    mut mp: Multipart,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(DEVELOPER)?;
    let user = ctx.user()?.clone();
    let tmp = app.cfg.data_dir.join("tmp");
    tokio::fs::create_dir_all(&tmp).await?;
    let path = tmp.join(format!("wiki-upload-{}", crate::crypto::random_alnum(16)));
    let mut name = None;
    while let Some(mut field) = mp
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?
    {
        if field.name() != Some("file") {
            continue;
        }
        name = field
            .file_name()
            .map(|n| n.rsplit(['/', '\\']).next().unwrap_or(n).to_string());
        let mut f = tokio::fs::File::create(&path).await?;
        let mut size: u64 = 0;
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|e| ApiError::bad_request(e.to_string()))?
        {
            size += chunk.len() as u64;
            if size > app.cfg.max_upload_size {
                drop(f);
                let _ = tokio::fs::remove_file(&path).await;
                crate::params::drain_field(
                    field,
                    crate::params::drain_cap(app.cfg.max_upload_size),
                )
                .await;
                return Err(ApiError::too_large("The file is too large"));
            }
            f.write_all(&chunk).await?;
        }
        f.flush().await?;
        break;
    }
    let name = name
        .filter(|n| !n.is_empty() && !n.starts_with('.'))
        .ok_or_else(|| {
            let _ = std::fs::remove_file(&path);
            ApiError::param("file is missing")
        })?;
    let rel = format!(
        "{UPLOADS}{}/{name}",
        crate::crypto::random_alnum(32).to_lowercase()
    );
    let res = commit(
        &app,
        ctx.id(),
        &user,
        &format!("Upload attachment {name}"),
        vec![],
        Some((&rel, &path)),
    )
    .await;
    let _ = tokio::fs::remove_file(&path).await;
    res?;
    let image = matches!(
        name.rsplit('.')
            .next()
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp")
    );
    let markdown = if image {
        format!("![{name}]({rel})")
    } else {
        format!("[{name}]({rel})")
    };
    Ok(created(
        json!({"file_name": name, "file_path": rel, "branch": BRANCH, "link": {"url": rel, "markdown": markdown}}),
    ))
}

/// `GET /-/projects/:id/wikis/:slug/history`: commits that touched the page, newest first.
async fn history(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, slug)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = read_ctx(&app, &auth, &id).await?;
    let dir = app.cfg.wiki_path(ctx.id());
    if !dir.exists() {
        return Err(ApiError::not_found("Wiki Page"));
    }
    let path = format!("{slug}.md");
    let out = cmd::run(
        &app,
        &dir,
        &[
            "log",
            "-n100",
            "-z",
            "--format=%H%x1f%an%x1f%ae%x1f%aI%x1f%s",
            "--follow",
            "--",
            &path,
        ],
        None,
        &[],
    )
    .await?;
    let items: Vec<Value> = out
        .stdout
        .split(|b| *b == 0)
        .filter_map(|r| std::str::from_utf8(r).ok())
        .filter_map(|r| {
            let f: Vec<&str> = r.trim_start_matches('\n').split('\x1f').collect();
            (f.len() == 5).then(|| json!({"id": f[0], "short_id": &f[0][..8.min(f[0].len())], "author_name": f[1], "author_email": f[2], "authored_date": f[3], "title": f[4]}))
        })
        .collect();
    Ok(Json(Value::Array(items)))
}

/// `GET /-/projects/:id/wikis/:slug/diff?version=<sha>`: that commit's change to the page.
async fn diff(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, slug)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = read_ctx(&app, &auth, &id).await?;
    let version = p.req("version")?;
    if !(7..=40).contains(&version.len()) || !version.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApiError::param("version is invalid"));
    }
    let dir = app.cfg.wiki_path(ctx.id());
    let path = format!("{slug}.md");
    let out = cmd::run(
        &app,
        &dir,
        &[
            "show",
            "--format=",
            "--no-color",
            "--no-ext-diff",
            &version,
            "--",
            &path,
        ],
        None,
        &[],
    )
    .await?;
    if !out.ok() {
        return Err(ApiError::not_found("Version"));
    }
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.truncate(app.cfg.max_blob_render_size as usize);
    Ok(Json(json!({"version": version, "diff": text})))
}

/// `GET /-/projects/:id/wikis/-/raw/<path>`: an attachment; images inline, the rest as download,
/// always `nosniff` and sandboxed.
async fn raw(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, path)): Path<(String, String)>,
) -> ApiResult<Response> {
    let ctx = read_ctx(&app, &auth, &id).await?;
    if path.split('/').any(|s| s == ".." || s.is_empty()) {
        return Err(ApiError::not_found("File"));
    }
    let data = content(&app, ctx.id(), "HEAD", &path)
        .await?
        .ok_or_else(|| ApiError::not_found("File"))?;
    let ext = path
        .rsplit('.')
        .next()
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let mime = match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    };
    let mut r = Body::from(data).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(mime.unwrap_or("application/octet-stream")),
    );
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    if mime.is_none() {
        let name = path.rsplit('/').next().unwrap_or("file").replace('"', "");
        if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
            h.insert(header::CONTENT_DISPOSITION, v);
        }
    }
    Ok(r)
}
