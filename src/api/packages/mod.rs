//! Package registry (SPEC-EVOLUTIVA E6.4): generic, npm, NuGet and Cargo packages under
//! `P/packages/<format>/`, and the packages API. Files live in
//! `<data>/packages/<project_id>/<package_file_id>`: uploads stream to a temporary file while
//! hashed and are renamed into place, downloads stream from disk.

mod cargo;
pub(super) mod npm;
mod nuget;
#[cfg(test)]
mod tests;

use std::fmt::Display;
use std::path::PathBuf;

use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get};
use axum::{Json, Router};
use futures_util::{Stream, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::auth::{Auth, Via};
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::models::{DEVELOPER, MAINTAINER, OWNER, Project};
use crate::params::{Params, paginated};
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v4/projects/{id}/packages", get(list))
        .route(
            "/api/v4/projects/{id}/packages/{package_id}",
            get(show).delete(remove),
        )
        .route(
            "/api/v4/projects/{id}/packages/{package_id}/package_files",
            get(files),
        )
        .route(
            "/api/v4/projects/{id}/packages/{package_id}/package_files/{file_id}",
            delete(remove_file),
        )
        .route(
            "/api/v4/projects/{id}/packages/generic/{name}/{version}/{file}",
            get(generic_get).put(generic_put),
        )
        .merge(npm::router())
        .merge(nuget::router())
        .merge(cargo::router())
        .layer(axum::middleware::map_response(basic_challenge))
        .layer(axum::middleware::map_request(client_token))
        .layer(axum::extract::DefaultBodyLimit::disable())
}

/// Package clients send tokens where `Auth` does not look: HTTP Basic (NuGet,
/// `gitlab-ci-token:<job token>`), `X-NuGet-ApiKey`, the bare token in `Authorization` (Cargo), or
/// a job token as npm's Bearer `_authToken`. They move to `PRIVATE-TOKEN` / `JOB-TOKEN`, which
/// `Auth` checks as usual (scopes, rate limit).
async fn client_token(mut req: Request) -> Request {
    use base64::Engine;
    let h = req.headers_mut();
    if h.contains_key("private-token") || h.contains_key("job-token") {
        return req;
    }
    let authorization = h
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string());
    let api_key = h
        .get("x-nuget-apikey")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string());
    let (user, token) = match (authorization, api_key) {
        (Some(a), _) if a.starts_with("Basic ") => {
            let raw = base64::engine::general_purpose::STANDARD
                .decode(a[6..].trim())
                .ok()
                .and_then(|b| String::from_utf8(b).ok());
            match raw.as_deref().and_then(|r| r.split_once(':')) {
                Some((u, p)) => (u.to_string(), p.to_string()),
                None => return req,
            }
        }
        (Some(a), _) => (
            String::new(),
            a.strip_prefix("Bearer ").unwrap_or(&a).trim().to_string(),
        ),
        (None, Some(k)) => (String::new(), k),
        (None, None) => return req,
    };
    let kind = if user == "gitlab-ci-token" || token.starts_with("glcbt-") {
        "job-token"
    } else {
        "private-token"
    };
    if let Ok(v) = HeaderValue::from_str(&token) {
        h.remove(header::AUTHORIZATION);
        h.insert(kind, v);
    }
    req
}

/// .NET (NuGet) sends credentials only after a Basic challenge.
async fn basic_challenge(mut res: Response) -> Response {
    if res.status() == StatusCode::UNAUTHORIZED {
        res.headers_mut().append(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Basic realm=\"gitrs\""),
        );
    }
    res
}

fn bad(e: impl Display) -> ApiError {
    ApiError::bad_request(e.to_string())
}

/// The project of a packages endpoint, if the caller may read its packages (Reporter, anyone on
/// projects they can see that are not private). Everything is 404 when the registry is disabled.
async fn ctx(app: &App, auth: &Auth, id: &str) -> ApiResult<ProjectCtx> {
    if !app.cfg.packages_enabled {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "404 Not Found"));
    }
    let c = perm::project_ctx(app, auth, id).await?;
    c.require_code()?;
    Ok(c)
}

/// `ctx` for package clients: anonymous callers get 401 instead of 403/404, so that npm, NuGet
/// and Cargo retry with their credentials.
async fn client_ctx(app: &App, auth: &Auth, id: &str) -> ApiResult<ProjectCtx> {
    match ctx(app, auth, id).await {
        Err(e)
            if app.cfg.packages_enabled
                && matches!(auth.via, Via::Anonymous)
                && matches!(e.status, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN) =>
        {
            Err(ApiError::unauthorized())
        }
        r => r,
    }
}

/// Publishing needs Developer; a CI job publishes with the role of the user who runs it.
async fn require_publish(app: &App, ctx: &ProjectCtx) -> ApiResult<()> {
    let access = match (ctx.job_id, &ctx.user) {
        (None, None) => return Err(ApiError::unauthorized()),
        (None, Some(_)) => ctx.access,
        (Some(_), None) => 0,
        (Some(_), Some(u)) if u.is_admin => OWNER,
        (Some(_), Some(u)) => perm::member_level(app, &ctx.project, u.id)
            .await?
            .unwrap_or(0),
    };
    if access >= DEVELOPER {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

/// A file being received, streamed to `<data>/packages/tmp` while hashed. The temporary file goes
/// away with the value (after `save` renamed it, that is a no-op).
struct Upload {
    tmp: PathBuf,
    file: tokio::fs::File,
    size: u64,
    limit: u64,
    sha256: Sha256,
    sha1: gix::hash::Hasher,
}

impl Upload {
    async fn new(app: &App) -> ApiResult<Self> {
        let dir = app.cfg.data_dir.join("packages").join("tmp");
        tokio::fs::create_dir_all(&dir).await?;
        let tmp = dir.join(crate::crypto::random_alnum(16));
        Ok(Self {
            file: tokio::fs::File::create(&tmp).await?,
            tmp,
            size: 0,
            limit: app.cfg.max_package_size,
            sha256: Sha256::new(),
            sha1: gix::hash::hasher(gix::hash::Kind::Sha1),
        })
    }

    async fn write(&mut self, data: &[u8]) -> ApiResult<()> {
        self.size += data.len() as u64;
        if self.size > self.limit {
            return Err(ApiError::too_large("File is too large"));
        }
        self.sha256.update(data);
        self.sha1.update(data);
        Ok(self.file.write_all(data).await?)
    }

    /// Copies a request body. Past the size limit the rest is read and dropped: reverse proxies
    /// deliver the 413 only once the body is consumed (see `params::drain_field`).
    async fn read(&mut self, s: impl Stream<Item = ApiResult<Bytes>>) -> ApiResult<()> {
        let mut s = std::pin::pin!(s);
        while let Some(chunk) = s.next().await {
            let res = match chunk {
                Ok(c) => self.write(&c).await,
                Err(e) => Err(e),
            };
            if let Err(e) = res {
                if e.status == StatusCode::PAYLOAD_TOO_LARGE {
                    let mut cap = crate::params::drain_cap(self.limit);
                    while let Some(Ok(c)) = s.next().await {
                        let Some(left) = cap.checked_sub(c.len() as u64) else {
                            break;
                        };
                        cap = left;
                    }
                }
                return Err(e);
            }
        }
        Ok(self.file.flush().await?)
    }

    fn sha256(&self) -> String {
        hex::encode(self.sha256.clone().finalize())
    }

    /// None if the content is a SHA-1 collision attack.
    fn sha1(&self) -> Option<String> {
        self.sha1.clone().try_finalize().ok().map(|h| h.to_string())
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.tmp);
    }
}

fn file_path(app: &App, project_id: i64, file_id: i64) -> PathBuf {
    app.cfg
        .data_dir
        .join("packages")
        .join(project_id.to_string())
        .join(file_id.to_string())
}

/// The id of a package version (NuGet and Cargo names are case-insensitive).
async fn package_id(
    app: &App,
    project_id: i64,
    kind: &str,
    name: &str,
    version: &str,
) -> ApiResult<Option<i64>> {
    let cmp = if matches!(kind, "nuget" | "cargo") {
        " COLLATE NOCASE"
    } else {
        ""
    };
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM packages WHERE project_id = ? AND package_type = ? AND name = ?{cmp} AND version = ?"
    )))
    .bind(project_id)
    .bind(kind)
    .bind(name)
    .bind(version)
    .fetch_optional(&app.db)
    .await?)
}

/// The newest file of a package version, by name or any (generic uploads add files: latest wins).
async fn latest_file(
    app: &App,
    package_id: i64,
    file_name: Option<&str>,
) -> ApiResult<(i64, String)> {
    sqlx::query_as("SELECT id, file_name FROM package_files WHERE package_id = ?1 AND (?2 IS NULL OR file_name = ?2) ORDER BY id DESC LIMIT 1")
        .bind(package_id)
        .bind(file_name)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found("Package file"))
}

/// The metadata of one version: anyone who sees the project may ask for that of every version.
const MAX_MANIFEST: usize = 1 << 20;

/// Stores a received file: the package row (a version that exists is a 409, except generic
/// packages, which get one more file), the file row, the file itself. Returns (package, file) ids.
#[allow(clippy::too_many_arguments)]
async fn save(
    app: &App,
    ctx: &ProjectCtx,
    kind: &str,
    name: &str,
    version: &str,
    metadata: &Value,
    file_name: &str,
    up: Upload,
) -> ApiResult<(i64, i64)> {
    if kind != "generic"
        && package_id(app, ctx.id(), kind, name, version)
            .await?
            .is_some()
    {
        return Err(ApiError::conflict(format!(
            "{name} {version} already exists"
        )));
    }
    let now = db::now();
    let upsert = if kind == "generic" {
        " ON CONFLICT (project_id, package_type, name, version) DO UPDATE SET updated_at = excluded.updated_at"
    } else {
        ""
    };
    let mut tx = app.db.begin().await?;
    let package_id: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "INSERT INTO packages (project_id, package_type, name, version, metadata, created_by_id, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?){upsert} RETURNING id"
    )))
    .bind(ctx.id())
    .bind(kind)
    .bind(name)
    .bind(version)
    .bind(metadata.to_string())
    .bind(ctx.user.as_ref().map(|u| u.id))
    .bind(&now)
    .bind(&now)
    .fetch_one(&mut *tx)
    .await?;
    let file_id: i64 = sqlx::query_scalar(
        "INSERT INTO package_files (package_id, project_id, file_name, size, file_sha256, file_sha1, created_at) VALUES (?,?,?,?,?,?,?) RETURNING id",
    )
    .bind(package_id)
    .bind(ctx.id())
    .bind(file_name)
    .bind(up.size as i64)
    .bind(up.sha256())
    .bind(up.sha1())
    .bind(&now)
    .fetch_one(&mut *tx)
    .await?;
    if kind == "npm" {
        npm::check_owner(&mut *tx, &ctx.project, name).await?;
    }
    let dest = file_path(app, ctx.id(), file_id);
    tokio::fs::create_dir_all(dest.parent().expect("parent")).await?;
    tokio::fs::rename(&up.tmp, &dest).await?;
    if let Err(e) = tx.commit().await {
        let _ = tokio::fs::remove_file(&dest).await;
        return Err(e.into());
    }
    Ok((package_id, file_id))
}

/// Streams a stored package file.
async fn serve(app: &App, project_id: i64, file_id: i64, file_name: &str) -> ApiResult<Response> {
    let f = tokio::fs::File::open(file_path(app, project_id, file_id))
        .await
        .map_err(|_| ApiError::not_found("Package file"))?;
    let len = f.metadata().await?.len();
    let disposition = HeaderValue::from_str(&format!("attachment; filename=\"{file_name}\""))
        .unwrap_or(HeaderValue::from_static("attachment"));
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            ),
            (header::CONTENT_LENGTH, HeaderValue::from(len)),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        Body::from_stream(tokio_util::io::ReaderStream::new(f)),
    )
        .into_response())
}

// ---- Packages API ----

#[derive(sqlx::FromRow)]
struct Package {
    id: i64,
    package_type: String,
    name: String,
    version: String,
    status: String,
    created_at: String,
}

const PACKAGE_COLS: &str = "id, package_type, name, version, status, created_at";

async fn package_json(app: &App, project: &Project, p: &Package) -> ApiResult<Value> {
    let tags: Vec<String> =
        sqlx::query_scalar("SELECT tag FROM package_tags WHERE package_id = ? ORDER BY tag")
            .bind(p.id)
            .fetch_all(&app.db)
            .await?;
    Ok(json!({
        "id": p.id, "name": p.name, "version": p.version, "package_type": p.package_type, "status": p.status,
        "_links": {
            "web_path": format!("/{}/-/packages/{}", project.full_path(), p.id),
            "delete_api_path": app.url(&format!("/api/v4/projects/{}/packages/{}", project.id, p.id)),
        },
        "created_at": p.created_at, "last_downloaded_at": null, "pipeline": null, "pipelines": [],
        "tags": tags.iter().map(|t| json!({"package_id": p.id, "name": t})).collect::<Vec<_>>(),
    }))
}

#[derive(sqlx::FromRow)]
struct PackageFile {
    id: i64,
    package_id: i64,
    created_at: String,
    file_name: String,
    size: i64,
    file_md5: Option<String>,
    file_sha1: Option<String>,
    file_sha256: String,
}

const FILE_COLS: &str =
    "id, package_id, created_at, file_name, size, file_md5, file_sha1, file_sha256";

impl PackageFile {
    fn json(&self) -> Value {
        json!({
            "id": self.id, "package_id": self.package_id, "created_at": self.created_at, "file_name": self.file_name,
            "size": self.size, "file_md5": self.file_md5, "file_sha1": self.file_sha1, "file_sha256": self.file_sha256, "pipelines": [],
        })
    }
}

/// `GET P/packages` (`package_type`, `package_name`, `package_version`, `status`, `order_by`,
/// `sort`). Hidden packages (yanked crates) only with `status=hidden`, like GitLab.
async fn list(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = ctx(&app, &auth, &id).await?;
    let (col, dir) = p.order(
        &[
            ("created_at", "id"),
            ("name", "name"),
            ("version", "version"),
            ("type", "package_type"),
        ],
        "id",
    )?;
    let dir = if p.has("sort") { dir } else { "ASC" };
    let mut cond = format!("project_id = {}", ctx.id());
    let mut binds = vec![];
    for (k, sql) in [
        ("package_type", " AND package_type = ?"),
        ("package_version", " AND version = ?"),
        ("status", " AND status = ?"),
    ] {
        if let Some(v) = p.str(k) {
            cond += sql;
            binds.push(v);
        }
    }
    if let Some(n) = p.str("package_name") {
        cond += " AND name LIKE ? ESCAPE '\\'";
        binds.push(db::like_pattern(&n));
    }
    if !p.has("status") {
        cond += " AND status <> 'hidden'";
    }
    let page = p.page()?;
    let mut count = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM packages WHERE {cond}"
    )));
    let mut rows = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {PACKAGE_COLS} FROM packages WHERE {cond} ORDER BY {col} {dir}, id {dir} LIMIT {} OFFSET {}",
        page.limit(),
        page.offset()
    )));
    for b in &binds {
        count = count.bind(b);
        rows = rows.bind(b);
    }
    let total: i64 = count.fetch_one(&app.db).await?;
    let rows: Vec<Package> = rows.fetch_all(&app.db).await?;
    let mut items = vec![];
    for r in &rows {
        items.push(package_json(&app, &ctx.project, r).await?);
    }
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

async fn package(app: &App, ctx: &ProjectCtx, id: i64) -> ApiResult<Package> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {PACKAGE_COLS} FROM packages WHERE id = ? AND project_id = ?"
    )))
    .bind(id)
    .bind(ctx.id())
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found("Package"))
}

/// `GET P/packages/:package_id`.
async fn show(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, pkg)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = ctx(&app, &auth, &id).await?;
    let p = package(&app, &ctx, pkg).await?;
    Ok(Json(package_json(&app, &ctx.project, &p).await?))
}

/// `DELETE P/packages/:package_id` (Maintainer): the package, its files and tags.
async fn remove(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, pkg)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let ctx = ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let p = package(&app, &ctx, pkg).await?;
    let files: Vec<i64> = sqlx::query_scalar("SELECT id FROM package_files WHERE package_id = ?")
        .bind(p.id)
        .fetch_all(&app.db)
        .await?;
    sqlx::query("DELETE FROM packages WHERE id = ?")
        .bind(p.id)
        .execute(&app.db)
        .await?;
    for f in files {
        let _ = tokio::fs::remove_file(file_path(&app, ctx.id(), f)).await;
    }
    Ok(super::no_content())
}

/// `GET P/packages/:package_id/package_files`.
async fn files(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, pkg)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = ctx(&app, &auth, &id).await?;
    let pkg = package(&app, &ctx, pkg).await?;
    let page = p.page()?;
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM package_files WHERE package_id = ?")
        .bind(pkg.id)
        .fetch_one(&app.db)
        .await?;
    let rows: Vec<PackageFile> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {FILE_COLS} FROM package_files WHERE package_id = ? ORDER BY id LIMIT ? OFFSET ?"
    )))
    .bind(pkg.id)
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        rows.iter().map(PackageFile::json).collect(),
        Some(total),
    ))
}

/// `DELETE P/packages/:package_id/package_files/:file_id` (Maintainer).
async fn remove_file(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, pkg, file)): Path<(String, i64, i64)>,
) -> ApiResult<Response> {
    let ctx = ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let pkg = package(&app, &ctx, pkg).await?;
    let r = sqlx::query("DELETE FROM package_files WHERE id = ? AND package_id = ?")
        .bind(file)
        .bind(pkg.id)
        .execute(&app.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(ApiError::not_found("Package file"));
    }
    let _ = tokio::fs::remove_file(file_path(&app, ctx.id(), file)).await;
    // An npm, NuGet or Cargo version is its one file: without it the version goes too, so the
    // indexes never list a version whose download is gone.
    sqlx::query("DELETE FROM packages WHERE id = ? AND package_type != 'generic' AND NOT EXISTS (SELECT 1 FROM package_files WHERE package_id = ?)")
        .bind(pkg.id)
        .bind(pkg.id)
        .execute(&app.db)
        .await?;
    Ok(super::no_content())
}

// ---- Generic packages ----

/// Generic package names, versions and file names.
fn valid_generic(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && s != "."
        && s != ".."
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-+~@".contains(c))
}

#[derive(serde::Deserialize)]
struct GenericQuery {
    select: Option<String>,
}

/// `PUT P/packages/generic/:name/:version/:file` (Developer): 201, or the file with
/// `select=package_file`. Uploading the same file again adds a file; downloads get the latest.
async fn generic_put(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, name, version, file)): Path<(String, String, String, String)>,
    Query(q): Query<GenericQuery>,
    body: Body,
) -> ApiResult<Response> {
    let ctx = client_ctx(&app, &auth, &id).await?;
    require_publish(&app, &ctx).await?;
    if ![&name, &version, &file].iter().all(|s| valid_generic(s)) {
        return Err(ApiError::bad_request(
            "invalid package name, version or file name",
        ));
    }
    let mut up = Upload::new(&app).await?;
    up.read(body.into_data_stream().map(|r| r.map_err(bad)))
        .await?;
    let (_, file_id) = save(
        &app,
        &ctx,
        "generic",
        &name,
        &version,
        &json!({}),
        &file,
        up,
    )
    .await?;
    if q.select.as_deref() == Some("package_file") {
        let f: PackageFile = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {FILE_COLS} FROM package_files WHERE id = ?"
        )))
        .bind(file_id)
        .fetch_one(&app.db)
        .await?;
        return Ok(Json(f.json()).into_response());
    }
    Ok(super::created(json!({"message": "201 Created"})))
}

/// `GET P/packages/generic/:name/:version/:file`.
async fn generic_get(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, name, version, file)): Path<(String, String, String, String)>,
) -> ApiResult<Response> {
    let ctx = client_ctx(&app, &auth, &id).await?;
    let pkg = package_id(&app, ctx.id(), "generic", &name, &version)
        .await?
        .ok_or_else(|| ApiError::not_found("Package"))?;
    let (fid, _) = latest_file(&app, pkg, Some(&file)).await?;
    serve(&app, ctx.id(), fid, &file).await
}
