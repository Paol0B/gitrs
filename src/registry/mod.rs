//! Container registry (SPEC-EVOLUTIVA E6.5): the OCI Distribution API on `/v2/`, HTTP Basic with
//! tokens (no token service). Image names are `<project path>[/<name>]`, up to two extra levels.
//! Blobs live in `<data>/registry/blobs/sha256/<aa>/<hex>`, shared between repositories; a
//! repository may read only the blobs linked to it. Uploads append to `<data>/registry/uploads/<uuid>`
//! and the digest is computed by re-reading the file when the upload is closed.

pub mod api;

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::{Json, Router};
use futures_util::StreamExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::auth::routes::ClientIp;
use crate::auth::{GitIdentity, git_basic_auth};
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::models::{DEVELOPER, MAINTAINER, OWNER, Project, REPORTER};
use crate::perm;
use crate::state::{App, AppState};

const OCI_MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
const OCI_INDEX: &str = "application/vnd.oci.image.index.v1+json";
const DOCKER_MANIFEST: &str = "application/vnd.docker.distribution.manifest.v2+json";
const DOCKER_LIST: &str = "application/vnd.docker.distribution.manifest.list.v2+json";
const MAX_MANIFEST: usize = 4 << 20;
const DIGEST_HEADER: HeaderName = HeaderName::from_static("docker-content-digest");

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v2", any(dispatch))
        .route("/v2/", any(dispatch))
        .route("/v2/{*rest}", any(dispatch))
        .layer(axum::extract::DefaultBodyLimit::disable())
        .layer(tower_http::set_header::SetResponseHeaderLayer::overriding(
            HeaderName::from_static("docker-distribution-api-version"),
            HeaderValue::from_static("registry/2.0"),
        ))
}

/// `host[:port]` of `external_url`: the registry is served on the same host.
pub fn host(app: &App) -> String {
    let u = url::Url::parse(&app.cfg.external_url).ok();
    let port = u
        .as_ref()
        .and_then(|u| u.port())
        .map(|p| format!(":{p}"))
        .unwrap_or_default();
    format!("{}{port}", app.cfg.host).to_lowercase()
}

/// `<registry host>/<project path>`, or None when the registry is disabled.
pub fn image_prefix(app: &App, p: &Project) -> Option<String> {
    app.cfg
        .registry_enabled
        .then(|| format!("{}/{}", host(app), p.full_path().to_lowercase()))
}

fn blob_path(app: &App, digest: &str) -> PathBuf {
    let hex = &digest["sha256:".len()..];
    app.cfg
        .data_dir
        .join("registry/blobs/sha256")
        .join(&hex[..2])
        .join(hex)
}

fn uploads_dir(app: &App) -> PathBuf {
    app.cfg.data_dir.join("registry/uploads")
}

fn valid_digest(d: &str) -> bool {
    d.strip_prefix("sha256:").is_some_and(|h| {
        h.len() == 64
            && h.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// A path component of a repository name (OCI: `[a-z0-9]+([._-][a-z0-9]+)*`, slightly looser).
fn valid_component(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
        && s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.ends_with(|c: char| c.is_ascii_alphanumeric())
}

fn valid_tag(t: &str) -> bool {
    t.len() <= 128
        && t.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// An error in the OCI format: `{"errors": [{"code", "message", "detail"}]}`.
#[derive(Debug)]
pub struct RegError(StatusCode, &'static str, String, Value);

fn oci(status: StatusCode, code: &'static str, msg: impl Into<String>) -> RegError {
    RegError(status, code, msg.into(), Value::Null)
}

fn unauthorized() -> RegError {
    oci(
        StatusCode::UNAUTHORIZED,
        "UNAUTHORIZED",
        "authentication required: use a personal access token as password",
    )
}

fn blob_unknown(digest: &str) -> RegError {
    RegError(
        StatusCode::NOT_FOUND,
        "BLOB_UNKNOWN",
        "blob unknown to registry".into(),
        json!(digest),
    )
}

fn upload_unknown() -> RegError {
    oci(
        StatusCode::NOT_FOUND,
        "BLOB_UPLOAD_UNKNOWN",
        "blob upload unknown to registry",
    )
}

fn manifest_invalid(msg: &str) -> RegError {
    oci(StatusCode::BAD_REQUEST, "MANIFEST_INVALID", msg)
}

impl IntoResponse for RegError {
    fn into_response(self) -> Response {
        let mut r = (
            self.0,
            Json(json!({"errors": [{"code": self.1, "message": self.2, "detail": self.3}]})),
        )
            .into_response();
        if self.0 == StatusCode::UNAUTHORIZED {
            // Basic, never Bearer: clients would look for a token service.
            r.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Basic realm=\"gitrs\""),
            );
        }
        r
    }
}

impl From<ApiError> for RegError {
    fn from(e: ApiError) -> Self {
        let code = match e.status.as_u16() {
            401 => "UNAUTHORIZED",
            403 => "DENIED",
            404 => "NAME_UNKNOWN",
            429 => "TOOMANYREQUESTS",
            _ => "UNKNOWN",
        };
        let msg = e.body["message"].as_str().unwrap_or("error").to_string();
        RegError(e.status, code, msg, Value::Null)
    }
}

impl From<sqlx::Error> for RegError {
    fn from(e: sqlx::Error) -> Self {
        ApiError::from(e).into()
    }
}

impl From<std::io::Error> for RegError {
    fn from(e: std::io::Error) -> Self {
        ApiError::internal(e).into()
    }
}

type R = Result<Response, RegError>;

enum Op<'a> {
    Base,
    Tags,
    Manifest(&'a str),
    Blob(&'a str),
    Upload(Option<&'a str>),
}

fn leaf<'a>((n, x): (&'a str, &'a str)) -> Option<(&'a str, &'a str)> {
    (!x.contains('/') && !x.is_empty()).then_some((n, x))
}

/// Splits the path after `/v2` into the image name and the operation.
fn parse(rest: &str) -> Option<(&str, Op<'_>)> {
    let rest = rest.trim_start_matches('/');
    if rest.is_empty() {
        return Some(("", Op::Base));
    }
    if let Some(n) = rest.strip_suffix("/tags/list") {
        return Some((n, Op::Tags));
    }
    if let Some((n, r)) = rest.rsplit_once("/manifests/").and_then(leaf) {
        return Some((n, Op::Manifest(r)));
    }
    let t = rest.strip_suffix('/').unwrap_or(rest);
    if let Some(n) = t.strip_suffix("/blobs/uploads") {
        return Some((n, Op::Upload(None)));
    }
    if let Some((n, u)) = t.rsplit_once("/blobs/uploads/").and_then(leaf) {
        return Some((n, Op::Upload(Some(u))));
    }
    t.rsplit_once("/blobs/")
        .and_then(leaf)
        .map(|(n, d)| (n, Op::Blob(d)))
}

async fn dispatch(
    State(app): State<AppState>,
    ClientIp(ip): ClientIp,
    method: Method,
    uri: Uri,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !app.cfg.registry_enabled {
        return crate::api::not_found().await;
    }
    let rest = uri.path().strip_prefix("/v2").unwrap_or("");
    handle(&app, ip, method, rest, &q, &headers, body)
        .await
        .unwrap_or_else(IntoResponse::into_response)
}

const READ_SCOPES: &[&str] = &["api", "read_registry", "write_registry"];
const WRITE_SCOPES: &[&str] = &["api", "write_registry"];

async fn handle(
    app: &App,
    ip: std::net::IpAddr,
    method: Method,
    rest: &str,
    q: &HashMap<String, String>,
    headers: &HeaderMap,
    body: Body,
) -> R {
    let Some((name, op)) = parse(rest) else {
        return Err(oci(
            StatusCode::NOT_FOUND,
            "NAME_UNKNOWN",
            "unknown registry path",
        ));
    };
    let ident = git_basic_auth(app, headers, ip)
        .await?
        .ok_or_else(unauthorized)?;
    if let Op::Base = op {
        return match ident {
            GitIdentity::Anonymous => Err(unauthorized()),
            GitIdentity::User { scopes, .. }
                if !scopes.iter().any(|s| READ_SCOPES.contains(&s.as_str())) =>
            {
                Err(oci(
                    StatusCode::FORBIDDEN,
                    "DENIED",
                    "the token needs the read_registry, write_registry or api scope",
                ))
            }
            _ => Ok(Json(json!({})).into_response()),
        };
    }
    // Image names are lowercase; project paths resolve case-insensitively.
    let t = target(app, ident, &name.to_ascii_lowercase()).await?;
    let head = method == Method::HEAD;
    match (op, method) {
        (Op::Blob(d), Method::GET | Method::HEAD) => {
            t.need(false)?;
            blob_get(app, t.repo_id(app, false).await?, d, head).await
        }
        (Op::Upload(None), Method::POST) => {
            // Cross-repository mounts (`?mount=&from=`) fall back to a normal upload session.
            t.need(true)?;
            let repo = t.repo_id(app, true).await?;
            check_room(app, t.project_id).await?;
            let uuid = hex::encode(crate::crypto::random_bytes::<16>());
            sqlx::query(
                "INSERT INTO registry_uploads (uuid, repository_id, created_at) VALUES (?,?,?)",
            )
            .bind(&uuid)
            .bind(repo)
            .bind(db::now())
            .execute(&app.db)
            .await?;
            tokio::fs::create_dir_all(uploads_dir(app)).await?;
            tokio::fs::File::create(uploads_dir(app).join(&uuid)).await?;
            match q.get("digest") {
                Some(d) => upload_finish(app, &t, repo, &uuid, d, body).await,
                None => Ok(upload_status(&t, &uuid, 0, StatusCode::ACCEPTED)),
            }
        }
        (Op::Upload(Some(uuid)), m) => {
            t.need(true)?;
            let repo = t.repo_id(app, false).await?;
            let _writer = match m {
                Method::GET => None,
                _ => Some(Writer::of(uuid)?),
            };
            let size = session(app, repo, uuid).await?;
            match m {
                Method::GET => Ok(upload_status(&t, uuid, size, StatusCode::NO_CONTENT)),
                Method::DELETE => {
                    cancel(app, uuid).await;
                    Ok(StatusCode::NO_CONTENT.into_response())
                }
                Method::PATCH => {
                    let start = headers
                        .get(header::CONTENT_RANGE)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.trim_start_matches("bytes ").split_once('-'))
                        .map(|(s, _)| s.trim().parse::<u64>());
                    if start.is_some_and(|s| s != Ok(size)) {
                        return Err(oci(
                            StatusCode::RANGE_NOT_SATISFIABLE,
                            "BLOB_UPLOAD_INVALID",
                            format!("the upload continues at byte {size}"),
                        ));
                    }
                    let size = append(app, t.project_id, uuid, body).await?;
                    Ok(upload_status(&t, uuid, size, StatusCode::ACCEPTED))
                }
                Method::PUT => {
                    let d = q.get("digest").ok_or_else(|| {
                        oci(
                            StatusCode::BAD_REQUEST,
                            "DIGEST_INVALID",
                            "the digest parameter is missing",
                        )
                    })?;
                    upload_finish(app, &t, repo, uuid, d, body).await
                }
                _ => Err(unsupported()),
            }
        }
        (Op::Manifest(r), Method::GET | Method::HEAD) => {
            t.need(false)?;
            let (_, digest, media_type, content) =
                manifest_row(app, t.repo_id(app, false).await?, r).await?;
            let len = content.len();
            let hdrs = [
                (header::CONTENT_TYPE, media_type),
                (header::CONTENT_LENGTH, len.to_string()),
                (DIGEST_HEADER, digest),
            ];
            Ok((
                hdrs,
                if head {
                    Body::empty()
                } else {
                    Body::from(content)
                },
            )
                .into_response())
        }
        (Op::Manifest(r), Method::PUT) => {
            t.need(true)?;
            manifest_put(app, &t, r, headers, body).await
        }
        (Op::Manifest(r), Method::DELETE) => {
            t.need_manage()?;
            let repo = t.repo_id(app, false).await?;
            let found = if r.contains(':') {
                sqlx::query("DELETE FROM registry_manifests WHERE repository_id = ? AND digest = ?")
                    .bind(repo)
                    .bind(r)
                    .execute(&app.db)
                    .await?
                    .rows_affected()
                    > 0
            } else {
                drop_tag(app, repo, r).await?
            };
            if !found {
                return Err(oci(
                    StatusCode::NOT_FOUND,
                    "MANIFEST_UNKNOWN",
                    "manifest unknown to registry",
                ));
            }
            Ok(StatusCode::ACCEPTED.into_response())
        }
        (Op::Tags, Method::GET) => {
            t.need(false)?;
            tags_list(app, &t, q).await
        }
        _ => Err(unsupported()),
    }
}

fn unsupported() -> RegError {
    oci(
        StatusCode::METHOD_NOT_ALLOWED,
        "UNSUPPORTED",
        "the operation is unsupported",
    )
}

/// The project and repository an image name designates, and what the caller may do there.
struct Target {
    name: String,
    project_id: i64,
    repo: String,
    pull: bool,
    push: bool,
    /// Delete tags and manifests, as in the REST API: Maintainer.
    manage: bool,
    anonymous: bool,
}

impl Target {
    fn need(&self, push: bool) -> Result<(), RegError> {
        self.allow(if push { self.push } else { self.pull })
    }

    fn need_manage(&self) -> Result<(), RegError> {
        self.allow(self.manage)
    }

    fn allow(&self, ok: bool) -> Result<(), RegError> {
        if ok {
            Ok(())
        } else if self.anonymous {
            Err(unauthorized())
        } else {
            Err(oci(
                StatusCode::FORBIDDEN,
                "DENIED",
                "requested access to the resource is denied",
            ))
        }
    }

    /// The repository row; created on push.
    async fn repo_id(&self, app: &App, create: bool) -> Result<i64, RegError> {
        if create {
            if !self.repo.is_empty() && !self.repo.split('/').all(valid_component) {
                return Err(oci(
                    StatusCode::BAD_REQUEST,
                    "NAME_INVALID",
                    "invalid repository name",
                ));
            }
            sqlx::query("INSERT OR IGNORE INTO registry_repositories (project_id, name, created_at) VALUES (?,?,?)")
                .bind(self.project_id)
                .bind(&self.repo)
                .bind(db::now())
                .execute(&app.db)
                .await?;
        }
        sqlx::query_scalar("SELECT id FROM registry_repositories WHERE project_id = ? AND name = ?")
            .bind(self.project_id)
            .bind(&self.repo)
            .fetch_optional(&app.db)
            .await?
            .ok_or_else(|| {
                oci(
                    StatusCode::NOT_FOUND,
                    "NAME_UNKNOWN",
                    "repository name not known to registry",
                )
            })
    }
}

/// Resolves `name` to the longest prefix that is a project (the rest, at most two levels, names
/// the repository) and checks access: pull = Reporter or a visible non-private project, push =
/// Developer; a job token pushes and pulls its own project.
async fn target(app: &App, ident: GitIdentity, name: &str) -> Result<Target, RegError> {
    let segs: Vec<&str> = name.split('/').collect();
    let mut found = None;
    if !segs.iter().any(|s| s.is_empty()) {
        // At least two segments: `find_project` reads a bare number as a project id.
        for k in (2.max(segs.len().saturating_sub(2))..=segs.len()).rev() {
            if let Some(p) = perm::find_project(app, &segs[..k].join("/")).await? {
                found = Some((p, segs[k..].join("/")));
                break;
            }
        }
    }
    let anonymous = matches!(ident, GitIdentity::Anonymous);
    let Some((project, repo)) = found else {
        return Err(if anonymous {
            unauthorized()
        } else {
            oci(
                StatusCode::NOT_FOUND,
                "NAME_UNKNOWN",
                "repository name not known to registry",
            )
        });
    };
    let mut t = Target {
        name: name.to_string(),
        project_id: project.id,
        repo,
        pull: false,
        push: false,
        manage: false,
        anonymous,
    };
    let (user, scopes) = match ident {
        GitIdentity::Job { project_id, .. } if project_id == project.id => {
            (t.pull, t.push) = (true, true);
            return Ok(t);
        }
        // Other projects: the job's user may pull what they can read.
        GitIdentity::Job { user, .. } => (user, vec!["read_registry".to_string()]),
        GitIdentity::User { user, scopes, .. } => (Some(user), scopes),
        GitIdentity::Anonymous => (None, vec!["read_registry".to_string()]),
    };
    let member = match &user {
        Some(u) => perm::member_level(app, &project, u.id).await?,
        None => None,
    };
    if !perm::visible(&project, user.as_ref(), member) {
        return Err(if user.is_none() {
            unauthorized()
        } else {
            oci(
                StatusCode::NOT_FOUND,
                "NAME_UNKNOWN",
                "repository name not known to registry",
            )
        });
    }
    let access = if user.as_ref().is_some_and(|u| u.is_admin) {
        OWNER
    } else {
        member.unwrap_or(0)
    };
    let has = |set: &[&str]| scopes.iter().any(|s| set.contains(&s.as_str()));
    t.pull = has(READ_SCOPES) && (access >= REPORTER || project.visibility != "private");
    t.push = user.is_some() && has(WRITE_SCOPES) && access >= DEVELOPER;
    t.manage = t.push && access >= MAINTAINER;
    Ok(t)
}

async fn blob_get(app: &App, repo: i64, digest: &str, head: bool) -> R {
    let size: Option<i64> = sqlx::query_scalar("SELECT b.size FROM registry_blobs b JOIN registry_repository_blobs l ON l.digest = b.digest WHERE l.repository_id = ? AND b.digest = ?")
        .bind(repo)
        .bind(digest)
        .fetch_optional(&app.db)
        .await?;
    let Some(size) = size.filter(|_| valid_digest(digest)) else {
        return Err(blob_unknown(digest));
    };
    let hdrs = [
        (header::CONTENT_TYPE, "application/octet-stream".to_string()),
        (header::CONTENT_LENGTH, size.to_string()),
        (DIGEST_HEADER, digest.to_string()),
    ];
    if head {
        return Ok((hdrs, Body::empty()).into_response());
    }
    let f = tokio::fs::File::open(blob_path(app, digest))
        .await
        .map_err(|_| blob_unknown(digest))?;
    Ok((
        hdrs,
        Body::from_stream(tokio_util::io::ReaderStream::new(f)),
    )
        .into_response())
}

fn upload_status(t: &Target, uuid: &str, size: u64, status: StatusCode) -> Response {
    let hdrs = [
        (
            header::LOCATION,
            format!("/v2/{}/blobs/uploads/{uuid}", t.name),
        ),
        (header::RANGE, format!("0-{}", size.saturating_sub(1))),
        (
            HeaderName::from_static("docker-upload-uuid"),
            uuid.to_string(),
        ),
        (header::CONTENT_LENGTH, "0".to_string()),
    ];
    (status, hdrs).into_response()
}

/// An upload session of this repository: its current size.
async fn session(app: &App, repo: i64, uuid: &str) -> Result<u64, RegError> {
    if !uuid.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(upload_unknown());
    }
    let ok: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM registry_uploads WHERE uuid = ? AND repository_id = ?")
            .bind(uuid)
            .bind(repo)
            .fetch_optional(&app.db)
            .await?;
    if ok.is_none() {
        return Err(upload_unknown());
    }
    Ok(tokio::fs::metadata(uploads_dir(app).join(uuid))
        .await
        .map_err(|_| upload_unknown())?
        .len())
}

/// The upload sessions a request is writing to.
static WRITERS: std::sync::Mutex<BTreeSet<String>> = std::sync::Mutex::new(BTreeSet::new());

/// The one request that may change an upload session: the size, the digest and the file of a blob
/// must come from the same bytes.
struct Writer(String);

impl Writer {
    fn of(uuid: &str) -> Result<Writer, RegError> {
        if WRITERS.lock().unwrap().insert(uuid.to_string()) {
            Ok(Writer(uuid.to_string()))
        } else {
            Err(oci(
                StatusCode::CONFLICT,
                "BLOB_UPLOAD_INVALID",
                "another request is writing to this upload",
            ))
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        WRITERS.lock().unwrap().remove(&self.0);
    }
}

async fn cancel(app: &App, uuid: &str) {
    let _ = sqlx::query("DELETE FROM registry_uploads WHERE uuid = ?")
        .bind(uuid)
        .execute(&app.db)
        .await;
    let _ = tokio::fs::remove_file(uploads_dir(app).join(uuid)).await;
}

/// Uploads a project may have open: clients send a few layers at a time, and the cleanup job removes
/// what they abandon.
const MAX_UPLOADS: i64 = 100;
/// How often a running upload is checked against the project's limit.
const ROOM_STEP: u64 = 32 << 20;

/// Is there room for more in the project: uploads open, and bytes of what it stores and uploads?
async fn check_room(app: &App, project_id: i64) -> Result<(), RegError> {
    let (open, uploading): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(u.size), 0) FROM registry_uploads u JOIN registry_repositories r ON r.id = u.repository_id WHERE r.project_id = ?",
    )
    .bind(project_id)
    .fetch_one(&app.db)
    .await?;
    if open > MAX_UPLOADS {
        return Err(oci(
            StatusCode::TOO_MANY_REQUESTS,
            "TOOMANYREQUESTS",
            "the project has too many uploads in progress",
        ));
    }
    let stored: i64 = sqlx::query_scalar(
        "SELECT (SELECT COALESCE(SUM(size), 0) FROM registry_blobs WHERE digest IN (SELECT l.digest FROM registry_repository_blobs l \
         JOIN registry_repositories r ON r.id = l.repository_id WHERE r.project_id = ?1)) \
         + (SELECT COALESCE(SUM(length(m.content)), 0) FROM registry_manifests m JOIN registry_repositories r ON r.id = m.repository_id WHERE r.project_id = ?1)",
    )
    .bind(project_id)
    .fetch_one(&app.db)
    .await?;
    if (stored + uploading) as u64 >= app.cfg.max_registry_project_size {
        return Err(oci(
            StatusCode::PAYLOAD_TOO_LARGE,
            "DENIED",
            "the images of the project reached limits.max_registry_project_size",
        ));
    }
    Ok(())
}

/// Held while a blob's file and row change together, so that the cleanup never takes a file that was
/// just uploaded again.
static STORE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn save_size(app: &App, uuid: &str, size: u64) -> Result<(), RegError> {
    sqlx::query("UPDATE registry_uploads SET size = ? WHERE uuid = ?")
        .bind(size as i64)
        .bind(uuid)
        .execute(&app.db)
        .await?;
    Ok(())
}

/// Streams `body` to the end of the upload file; the session is dropped when it, or what the
/// project stores, grows too large.
async fn append(app: &App, project_id: i64, uuid: &str, body: Body) -> Result<u64, RegError> {
    let mut f = tokio::fs::OpenOptions::new()
        .append(true)
        .open(uploads_dir(app).join(uuid))
        .await?;
    let mut n = f.metadata().await?.len();
    let mut checked = n;
    let mut first = true;
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        // An upload comes in as many requests as its client likes: each one that brings data is
        // checked, not only every ROOM_STEP.
        if std::mem::take(&mut first)
            && let Err(e) = check_room(app, project_id).await
        {
            drop(f);
            cancel(app, uuid).await;
            return Err(e);
        }
        let chunk = chunk.map_err(|e| {
            oci(
                StatusCode::BAD_REQUEST,
                "BLOB_UPLOAD_INVALID",
                e.to_string(),
            )
        })?;
        n += chunk.len() as u64;
        if n > app.cfg.max_registry_blob_size {
            drop(f);
            cancel(app, uuid).await;
            return Err(oci(
                StatusCode::PAYLOAD_TOO_LARGE,
                "SIZE_INVALID",
                "the blob is larger than the allowed size",
            ));
        }
        f.write_all(&chunk).await?;
        if n - checked >= ROOM_STEP {
            checked = n;
            save_size(app, uuid, n).await?;
            if let Err(e) = check_room(app, project_id).await {
                drop(f);
                cancel(app, uuid).await;
                return Err(e);
            }
        }
    }
    f.flush().await?;
    save_size(app, uuid, n).await?;
    Ok(n)
}

/// Appends the last chunk, checks the digest by re-reading the file and stores the blob.
async fn upload_finish(
    app: &App,
    t: &Target,
    repo: i64,
    uuid: &str,
    digest: &str,
    body: Body,
) -> R {
    if !valid_digest(digest) {
        cancel(app, uuid).await;
        return Err(oci(
            StatusCode::BAD_REQUEST,
            "DIGEST_INVALID",
            "only sha256 digests are supported",
        ));
    }
    append(app, t.project_id, uuid, body).await?;
    let tmp = uploads_dir(app).join(uuid);
    let path = tmp.clone();
    let (got, size) = tokio::task::spawn_blocking(move || -> std::io::Result<(String, u64)> {
        let mut h = Sha256::new();
        let n = std::io::copy(&mut std::fs::File::open(path)?, &mut h)?;
        Ok((format!("sha256:{}", hex::encode(h.finalize())), n))
    })
    .await
    .map_err(std::io::Error::other)??;
    if got != digest {
        cancel(app, uuid).await;
        return Err(RegError(
            StatusCode::BAD_REQUEST,
            "DIGEST_INVALID",
            "provided digest did not match uploaded content".into(),
            json!(digest),
        ));
    }
    let dest = blob_path(app, digest);
    tokio::fs::create_dir_all(dest.parent().expect("parent")).await?;
    let _lock = STORE.lock().await;
    // Same digest, same bytes: overwriting is harmless and repairs a missing file.
    tokio::fs::rename(&tmp, &dest).await?;
    sqlx::query("INSERT INTO registry_blobs (digest, size, created_at) VALUES (?,?,?) ON CONFLICT(digest) DO UPDATE SET size = excluded.size, unreferenced_since = NULL")
        .bind(digest)
        .bind(size as i64)
        .bind(db::now())
        .execute(&app.db)
        .await?;
    sqlx::query(
        "INSERT OR IGNORE INTO registry_repository_blobs (repository_id, digest) VALUES (?,?)",
    )
    .bind(repo)
    .bind(digest)
    .execute(&app.db)
    .await?;
    sqlx::query("DELETE FROM registry_uploads WHERE uuid = ?")
        .bind(uuid)
        .execute(&app.db)
        .await?;
    let hdrs = [
        (header::LOCATION, format!("/v2/{}/blobs/{digest}", t.name)),
        (DIGEST_HEADER, digest.to_string()),
        (header::CONTENT_LENGTH, "0".to_string()),
    ];
    Ok((StatusCode::CREATED, hdrs).into_response())
}

/// (id, digest, media type, content) of a manifest by tag or digest.
async fn manifest_row(
    app: &App,
    repo: i64,
    reference: &str,
) -> Result<(i64, String, String, Vec<u8>), RegError> {
    let sql = if reference.contains(':') {
        "SELECT id, digest, media_type, content FROM registry_manifests WHERE repository_id = ? AND digest = ?"
    } else {
        "SELECT m.id, m.digest, m.media_type, m.content FROM registry_manifests m JOIN registry_tags t ON t.manifest_id = m.id WHERE t.repository_id = ? AND t.name = ?"
    };
    sqlx::query_as(sql)
        .bind(repo)
        .bind(reference)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| {
            oci(
                StatusCode::NOT_FOUND,
                "MANIFEST_UNKNOWN",
                "manifest unknown to registry",
            )
        })
}

/// Stores a manifest as sent (digest = SHA-256 of the exact bytes) once everything it references
/// is in the repository: the config and layers of an image, the child manifests of an index.
async fn manifest_put(
    app: &App,
    t: &Target,
    reference: &str,
    headers: &HeaderMap,
    body: Body,
) -> R {
    let repo = t.repo_id(app, true).await?;
    check_room(app, t.project_id).await?;
    let bytes = axum::body::to_bytes(body, MAX_MANIFEST)
        .await
        .map_err(|_| {
            oci(
                StatusCode::PAYLOAD_TOO_LARGE,
                "SIZE_INVALID",
                "the manifest is too large",
            )
        })?;
    let v: Value = serde_json::from_slice(&bytes)
        .map_err(|_| manifest_invalid("the manifest is not valid JSON"))?;
    let ctype = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or("").trim())
        .filter(|s| s.starts_with("application/vnd."));
    let media_type = ctype
        .or(v["mediaType"].as_str())
        .unwrap_or(if v["manifests"].is_array() {
            OCI_INDEX
        } else {
            OCI_MANIFEST
        })
        .to_string();
    if v["schemaVersion"] == 1 || media_type.contains("distribution.manifest.v1") {
        return Err(manifest_invalid(
            "Docker schema 1 manifests are not supported: push with a current client",
        ));
    }
    let index = match media_type.as_str() {
        OCI_INDEX | DOCKER_LIST => true,
        OCI_MANIFEST | DOCKER_MANIFEST => false,
        _ => {
            return Err(oci(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "UNSUPPORTED",
                format!("unsupported manifest type {media_type}"),
            ));
        }
    };
    if v["schemaVersion"] != 2 {
        return Err(manifest_invalid("schemaVersion must be 2"));
    }
    let digest = format!("sha256:{}", crate::crypto::sha256_hex(&bytes));
    let tag = !reference.contains(':');
    if !tag && reference != digest {
        return Err(RegError(
            StatusCode::BAD_REQUEST,
            "DIGEST_INVALID",
            "the manifest digest does not match the reference".into(),
            json!(reference),
        ));
    }
    if tag && !valid_tag(reference) {
        return Err(manifest_invalid("invalid tag"));
    }
    let descriptors: Vec<&Value> = if index {
        v["manifests"].as_array().into_iter().flatten().collect()
    } else {
        if !v["config"].is_object() {
            return Err(manifest_invalid("the manifest has no config"));
        }
        std::iter::once(&v["config"])
            .chain(v["layers"].as_array().into_iter().flatten())
            .collect()
    };
    let mut refs = vec![];
    let mut total = 0;
    for d in descriptors {
        let d = d["digest"]
            .as_str()
            .filter(|d| valid_digest(d))
            .ok_or_else(|| manifest_invalid("invalid descriptor digest"))?;
        let sql = if index {
            "SELECT total_size FROM registry_manifests WHERE repository_id = ? AND digest = ?"
        } else {
            "SELECT b.size FROM registry_blobs b JOIN registry_repository_blobs l ON l.digest = b.digest WHERE l.repository_id = ? AND b.digest = ?"
        };
        let size: Option<i64> = sqlx::query_scalar(sql)
            .bind(repo)
            .bind(d)
            .fetch_optional(&app.db)
            .await?;
        total += size.ok_or_else(|| {
            RegError(
                StatusCode::BAD_REQUEST,
                "MANIFEST_BLOB_UNKNOWN",
                "blob unknown to registry".into(),
                json!(d),
            )
        })?;
        refs.push(d);
    }
    let now = db::now();
    let mut tx = app.db.begin().await?;
    sqlx::query("INSERT OR IGNORE INTO registry_manifests (repository_id, digest, media_type, content, total_size, created_at) VALUES (?,?,?,?,?,?)")
        .bind(repo)
        .bind(&digest)
        .bind(&media_type)
        .bind(&bytes[..])
        .bind(total)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    let id: i64 = sqlx::query_scalar(
        "SELECT id FROM registry_manifests WHERE repository_id = ? AND digest = ?",
    )
    .bind(repo)
    .bind(&digest)
    .fetch_one(&mut *tx)
    .await?;
    for d in refs {
        sqlx::query(
            "INSERT OR IGNORE INTO registry_manifest_refs (manifest_id, digest) VALUES (?,?)",
        )
        .bind(id)
        .bind(d)
        .execute(&mut *tx)
        .await?;
    }
    // A retagged manifest (`:latest` on every CI push) goes away once nothing points to it, so its
    // layers become candidates for the cleanup instead of piling up.
    let previous: Option<i64> = match tag {
        true => {
            sqlx::query_scalar(
                "SELECT manifest_id FROM registry_tags WHERE repository_id = ? AND name = ?",
            )
            .bind(repo)
            .bind(reference)
            .fetch_optional(&mut *tx)
            .await?
        }
        false => None,
    };
    if tag {
        sqlx::query("INSERT INTO registry_tags (repository_id, name, manifest_id, updated_at) VALUES (?,?,?,?) ON CONFLICT(repository_id, name) DO UPDATE SET manifest_id = excluded.manifest_id, updated_at = excluded.updated_at")
            .bind(repo)
            .bind(reference)
            .bind(id)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    if let Some(old) = previous.filter(|o| *o != id) {
        prune(app, repo, old).await?;
    }
    let hdrs = [
        (
            header::LOCATION,
            format!("/v2/{}/manifests/{digest}", t.name),
        ),
        (DIGEST_HEADER, digest),
        (header::CONTENT_LENGTH, "0".to_string()),
    ];
    Ok((StatusCode::CREATED, hdrs).into_response())
}

/// Removes a tag, then its manifest if nothing else points to it (and so on down an index), so
/// that the blobs become candidates for the cleanup. False if there is no such tag.
pub(crate) async fn drop_tag(app: &App, repo: i64, tag: &str) -> ApiResult<bool> {
    let mid: Option<i64> = sqlx::query_scalar(
        "DELETE FROM registry_tags WHERE repository_id = ? AND name = ? RETURNING manifest_id",
    )
    .bind(repo)
    .bind(tag)
    .fetch_optional(&app.db)
    .await?;
    let Some(mid) = mid else { return Ok(false) };
    prune(app, repo, mid).await?;
    Ok(true)
}

/// Deletes a manifest that no tag and no other manifest points to, and so on down an index.
async fn prune(app: &App, repo: i64, mid: i64) -> ApiResult<()> {
    let mut todo = vec![mid];
    while let Some(id) = todo.pop() {
        let used: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM registry_tags WHERE manifest_id = ?1) OR EXISTS (SELECT 1 FROM registry_manifest_refs r JOIN registry_manifests m ON m.id = r.manifest_id \
             WHERE m.repository_id = ?2 AND r.digest = (SELECT digest FROM registry_manifests WHERE id = ?1))",
        )
        .bind(id)
        .bind(repo)
        .fetch_one(&app.db)
        .await?;
        if used {
            continue;
        }
        let children: Vec<i64> = sqlx::query_scalar("SELECT c.id FROM registry_manifest_refs r JOIN registry_manifests c ON c.digest = r.digest AND c.repository_id = ?2 WHERE r.manifest_id = ?1")
            .bind(id)
            .bind(repo)
            .fetch_all(&app.db)
            .await?;
        sqlx::query("DELETE FROM registry_manifests WHERE id = ?")
            .bind(id)
            .execute(&app.db)
            .await?;
        todo.extend(children);
    }
    Ok(())
}

/// `GET /v2/<name>/tags/list?n=&last=`: tags in lexical order, `Link` to the next page.
async fn tags_list(app: &App, t: &Target, q: &HashMap<String, String>) -> R {
    let repo = t.repo_id(app, false).await?;
    let n: Option<i64> = q.get("n").and_then(|n| n.parse().ok()).filter(|n| *n >= 0);
    let last = q.get("last").map(String::as_str).unwrap_or("");
    let mut tags: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM registry_tags WHERE repository_id = ? AND name > ? ORDER BY name LIMIT ?",
    )
    .bind(repo)
    .bind(last)
    .bind(n.map_or(-1, |n| n + 1))
    .fetch_all(&app.db)
    .await?;
    let more = n.is_some_and(|n| tags.len() as i64 > n);
    tags.truncate(n.map_or(usize::MAX, |n| n as usize));
    let mut r = Json(json!({"name": t.name, "tags": tags})).into_response();
    if more && let (Some(n), Some(l)) = (n, tags.last()) {
        let link = format!("</v2/{}/tags/list?n={n}&last={l}>; rel=\"next\"", t.name);
        r.headers_mut()
            .insert(header::LINK, HeaderValue::from_str(&link).expect("ascii"));
    }
    Ok(r)
}

/// The cleanup job: marks blobs no manifest references, deletes those unreferenced for more than
/// 24 hours, and upload sessions older than 24 hours or left without their repository.
pub async fn gc(app: &App) -> ApiResult<()> {
    sqlx::query("UPDATE registry_blobs SET unreferenced_since = NULL WHERE unreferenced_since IS NOT NULL AND digest IN (SELECT digest FROM registry_manifest_refs)")
        .execute(&app.db)
        .await?;
    sqlx::query("UPDATE registry_blobs SET unreferenced_since = ? WHERE unreferenced_since IS NULL AND digest NOT IN (SELECT digest FROM registry_manifest_refs)")
        .bind(db::now())
        .execute(&app.db)
        .await?;
    let cutoff = db::in_secs(-86400);
    let old: Vec<String> =
        sqlx::query_scalar("SELECT digest FROM registry_blobs WHERE unreferenced_since < ?")
            .bind(&cutoff)
            .fetch_all(&app.db)
            .await?;
    for d in old {
        let _lock = STORE.lock().await;
        // Re-checked in the DELETE: a manifest pushed meanwhile keeps the blob.
        let gone = sqlx::query("DELETE FROM registry_blobs WHERE digest = ? AND unreferenced_since < ? AND digest NOT IN (SELECT digest FROM registry_manifest_refs)")
            .bind(&d)
            .bind(&cutoff)
            .execute(&app.db)
            .await?
            .rows_affected();
        if gone == 1 && valid_digest(&d) {
            let _ = tokio::fs::remove_file(blob_path(app, &d)).await;
        }
    }
    sqlx::query("DELETE FROM registry_uploads WHERE created_at < ?")
        .bind(&cutoff)
        .execute(&app.db)
        .await?;
    if let Ok(mut dir) = tokio::fs::read_dir(uploads_dir(app)).await {
        while let Some(e) = dir.next_entry().await? {
            let uuid = e.file_name().to_string_lossy().to_string();
            let known: Option<i64> =
                sqlx::query_scalar("SELECT 1 FROM registry_uploads WHERE uuid = ?")
                    .bind(&uuid)
                    .fetch_optional(&app.db)
                    .await?;
            if known.is_none() {
                let _ = tokio::fs::remove_file(e.path()).await;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{HeaderMap, Method, Request, StatusCode};
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use crate::api::tests::{Env, call, env, ok, project};
    use crate::crypto;
    use crate::models::User;
    use crate::state::AppState;

    async fn token(app: &AppState, u: &User, scopes: &str) -> String {
        let t = crypto::new_token("glpat-");
        sqlx::query("INSERT INTO personal_access_tokens (user_id, name, token_hash, scopes, created_at) VALUES (?, 't', ?, ?, ?)")
            .bind(u.id)
            .bind(crypto::hash_token(&t))
            .bind(scopes)
            .bind(crate::db::now())
            .execute(&app.db)
            .await
            .unwrap();
        t
    }

    struct Res {
        status: StatusCode,
        headers: HeaderMap,
        body: Vec<u8>,
    }

    impl Res {
        fn header(&self, k: &str) -> &str {
            self.headers
                .get(k)
                .map(|v| v.to_str().unwrap())
                .unwrap_or("")
        }
        fn code(&self) -> String {
            serde_json::from_slice::<Value>(&self.body).unwrap()["errors"][0]["code"]
                .as_str()
                .unwrap()
                .to_string()
        }
    }

    async fn req_with(
        app: &AppState,
        tok: Option<&str>,
        method: Method,
        uri: &str,
        body: &[u8],
        extra: &[(&str, &str)],
    ) -> Res {
        let mut b = Request::builder().method(method).uri(uri);
        for (k, v) in extra {
            b = b.header(*k, *v);
        }
        if let Some(t) = tok {
            b = b.header(
                "authorization",
                format!(
                    "Basic {}",
                    base64::Engine::encode(
                        &base64::engine::general_purpose::STANDARD,
                        format!("u:{t}")
                    )
                ),
            );
        }
        let r = crate::server::router(app.clone())
            .oneshot(b.body(Body::from(body.to_vec())).unwrap())
            .await
            .unwrap();
        let (status, headers) = (r.status(), r.headers().clone());
        Res {
            status,
            headers,
            body: axum::body::to_bytes(r.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        }
    }

    async fn req(
        app: &AppState,
        tok: Option<&str>,
        method: Method,
        uri: &str,
        body: &[u8],
        ctype: &str,
    ) -> Res {
        req_with(app, tok, method, uri, body, &[("content-type", ctype)]).await
    }

    fn digest(b: &[u8]) -> String {
        format!("sha256:{}", crypto::sha256_hex(b))
    }

    async fn push_blob(app: &AppState, tok: &str, name: &str, data: &[u8]) -> String {
        let d = digest(data);
        let r = req(
            app,
            Some(tok),
            Method::POST,
            &format!("/v2/{name}/blobs/uploads/?digest={d}"),
            data,
            "application/octet-stream",
        )
        .await;
        assert_eq!(r.status, 201, "{}", String::from_utf8_lossy(&r.body));
        assert_eq!(r.header("docker-content-digest"), d);
        d
    }

    fn image(config: &[u8], layers: &[&[u8]]) -> Vec<u8> {
        let desc =
            |b: &[u8], mt: &str| json!({"mediaType": mt, "digest": digest(b), "size": b.len()});
        let layers: Vec<Value> = layers
            .iter()
            .map(|l| desc(l, "application/vnd.oci.image.layer.v1.tar"))
            .collect();
        json!({"schemaVersion": 2, "mediaType": super::OCI_MANIFEST, "config": desc(config, "application/vnd.oci.image.config.v1+json"), "layers": layers}).to_string().into_bytes()
    }

    async fn put_manifest(app: &AppState, tok: &str, name: &str, reference: &str, m: &[u8]) -> Res {
        req(
            app,
            Some(tok),
            Method::PUT,
            &format!("/v2/{name}/manifests/{reference}"),
            m,
            super::OCI_MANIFEST,
        )
        .await
    }

    async fn path_of(e: &Env, pid: i64) -> String {
        ok(
            &e.app,
            &e.alice,
            Method::GET,
            &format!("/api/v4/projects/{pid}"),
            Value::Null,
        )
        .await["path_with_namespace"]
            .as_str()
            .unwrap()
            .to_lowercase()
    }

    #[tokio::test]
    async fn e6_5_push_pull_and_permissions() {
        let e = env().await;
        let pid = project(&e, &e.alice, "private", false).await;
        let name = path_of(&e, pid).await;
        let w = token(&e.app, &e.alice, "[\"write_registry\"]").await;

        let r = req(&e.app, None, Method::GET, "/v2/", b"", "").await;
        assert_eq!(r.status, 401);
        assert!(r.header("www-authenticate").starts_with("Basic "));
        assert_eq!(r.header("docker-distribution-api-version"), "registry/2.0");
        assert_eq!(
            req(&e.app, Some(&w), Method::GET, "/v2/", b"", "")
                .await
                .status,
            200
        );
        assert_eq!(
            req(&e.app, Some("glpat-wrong"), Method::GET, "/v2/", b"", "")
                .await
                .status,
            401
        );

        // Monolithic upload, then a wrong digest.
        let layer = push_blob(&e.app, &w, &name, b"layer one").await;
        let bad = req(
            &e.app,
            Some(&w),
            Method::POST,
            &format!("/v2/{name}/blobs/uploads/?digest={}", digest(b"other")),
            b"layer one",
            "application/octet-stream",
        )
        .await;
        assert_eq!(
            (bad.status, bad.code()),
            (StatusCode::BAD_REQUEST, "DIGEST_INVALID".into())
        );
        let h = req(
            &e.app,
            Some(&w),
            Method::HEAD,
            &format!("/v2/{name}/blobs/{layer}"),
            b"",
            "",
        )
        .await;
        assert_eq!(
            (h.status, h.header("content-length")),
            (StatusCode::OK, "9")
        );
        assert_eq!(
            req(
                &e.app,
                Some(&w),
                Method::GET,
                &format!("/v2/{name}/blobs/{layer}"),
                b"",
                ""
            )
            .await
            .body,
            b"layer one"
        );

        // Chunked upload with a resumed PATCH.
        let s = req(
            &e.app,
            Some(&w),
            Method::POST,
            &format!("/v2/{name}/blobs/uploads/"),
            b"",
            "",
        )
        .await;
        assert_eq!((s.status, s.header("range")), (StatusCode::ACCEPTED, "0-0"));
        let loc = s.header("location").to_string();
        assert!(
            loc.starts_with(&format!("/v2/{name}/blobs/uploads/"))
                && !s.header("docker-upload-uuid").is_empty()
        );
        let p = req(
            &e.app,
            Some(&w),
            Method::PATCH,
            &loc,
            b"abc",
            "application/octet-stream",
        )
        .await;
        assert_eq!((p.status, p.header("range")), (StatusCode::ACCEPTED, "0-2"));
        let g = req(&e.app, Some(&w), Method::GET, &loc, b"", "").await;
        assert_eq!(
            (g.status, g.header("range")),
            (StatusCode::NO_CONTENT, "0-2")
        );
        let r = req_with(
            &e.app,
            Some(&w),
            Method::PATCH,
            &loc,
            b"xyz",
            &[("content-range", "0-2")],
        )
        .await;
        assert_eq!(r.status, 416);
        let r = req_with(
            &e.app,
            Some(&w),
            Method::PATCH,
            &loc,
            b"def",
            &[("content-range", "3-5")],
        )
        .await;
        assert_eq!(r.header("range"), "0-5");
        let f = req(
            &e.app,
            Some(&w),
            Method::PUT,
            &format!("{loc}?digest={}", digest(b"abcdef")),
            b"",
            "",
        )
        .await;
        assert_eq!(f.status, 201);
        assert_eq!(
            req(
                &e.app,
                Some(&w),
                Method::GET,
                &format!("/v2/{name}/blobs/{}", digest(b"abcdef")),
                b"",
                ""
            )
            .await
            .body,
            b"abcdef"
        );

        // Manifests: a missing blob, schema 1, then a valid one under three tags.
        let config = b"{\"architecture\":\"amd64\"}";
        let m = image(config, &[b"layer one", b"abcdef"]);
        let r = put_manifest(&e.app, &w, &name, "latest", &m).await;
        assert_eq!(
            (r.status, r.code()),
            (StatusCode::BAD_REQUEST, "MANIFEST_BLOB_UNKNOWN".into())
        );
        let s1 = req(
            &e.app,
            Some(&w),
            Method::PUT,
            &format!("/v2/{name}/manifests/old"),
            br#"{"schemaVersion":1,"name":"x","tag":"old","fsLayers":[]}"#,
            "application/vnd.docker.distribution.manifest.v1+prettyjws",
        )
        .await;
        assert_eq!(
            (s1.status, s1.code()),
            (StatusCode::BAD_REQUEST, "MANIFEST_INVALID".into())
        );
        let cfg = push_blob(&e.app, &w, &name, config).await;
        for t in ["latest", "v1", "v2"] {
            let r = put_manifest(&e.app, &w, &name, t, &m).await;
            assert_eq!(r.status, 201, "{}", String::from_utf8_lossy(&r.body));
            assert_eq!(r.header("docker-content-digest"), digest(&m));
        }
        let g = req(
            &e.app,
            Some(&w),
            Method::GET,
            &format!("/v2/{name}/manifests/latest"),
            b"",
            "",
        )
        .await;
        assert_eq!(
            (g.status, g.header("content-type"), &g.body),
            (StatusCode::OK, super::OCI_MANIFEST, &m)
        );
        assert_eq!(
            req(
                &e.app,
                Some(&w),
                Method::GET,
                &format!("/v2/{name}/manifests/{}", digest(&m)),
                b"",
                ""
            )
            .await
            .body,
            m
        );
        let t = req(
            &e.app,
            Some(&w),
            Method::GET,
            &format!("/v2/{name}/tags/list?n=2"),
            b"",
            "",
        )
        .await;
        assert_eq!(
            serde_json::from_slice::<Value>(&t.body).unwrap()["tags"],
            json!(["latest", "v1"])
        );
        assert_eq!(
            t.header("link"),
            format!("</v2/{name}/tags/list?n=2&last=v1>; rel=\"next\"")
        );
        let t = req(
            &e.app,
            Some(&w),
            Method::GET,
            &format!("/v2/{name}/tags/list?n=2&last=v1"),
            b"",
            "",
        )
        .await;
        assert_eq!(
            (
                serde_json::from_slice::<Value>(&t.body).unwrap()["tags"].clone(),
                t.header("link")
            ),
            (json!(["v2"]), "")
        );

        // A repository below the project, then the REST view.
        push_blob(&e.app, &w, &format!("{name}/web"), config).await;
        assert_eq!(
            put_manifest(
                &e.app,
                &w,
                &format!("{name}/web"),
                "main",
                &image(config, &[])
            )
            .await
            .status,
            201
        );
        let repos = ok(
            &e.app,
            &e.alice,
            Method::GET,
            &format!("/api/v4/projects/{pid}/registry/repositories?tags=true&tags_count=true"),
            Value::Null,
        )
        .await;
        assert_eq!(repos[0]["path"], name);
        assert_eq!(repos[0]["location"], format!("git.example.test/{name}"));
        assert_eq!(repos[0]["tags_count"], 3);
        assert_eq!(repos[1]["name"], "web");
        assert_eq!(
            repos[1]["tags"][0]["location"],
            format!("git.example.test/{name}/web:main")
        );
        let rid = repos[0]["id"].as_i64().unwrap();
        let tag = ok(
            &e.app,
            &e.alice,
            Method::GET,
            &format!("/api/v4/projects/{pid}/registry/repositories/{rid}/tags/v1"),
            Value::Null,
        )
        .await;
        assert_eq!(
            (tag["digest"].as_str(), tag["revision"].as_str()),
            (Some(digest(&m).as_str()), Some(&cfg[7..]))
        );
        assert_eq!(tag["total_size"], config.len() + 9 + 6);
        let p = ok(
            &e.app,
            &e.alice,
            Method::GET,
            &format!("/api/v4/projects/{pid}"),
            Value::Null,
        )
        .await;
        assert_eq!(
            p["container_registry_image_prefix"],
            format!("git.example.test/{name}")
        );

        // At most two levels below the project.
        push_blob(&e.app, &w, &format!("{name}/a/b"), config).await;
        let r = req(
            &e.app,
            Some(&w),
            Method::POST,
            &format!("/v2/{name}/a/b/c/blobs/uploads/"),
            b"",
            "",
        )
        .await;
        assert_eq!(
            (r.status, r.code()),
            (StatusCode::NOT_FOUND, "NAME_UNKNOWN".into())
        );

        // Reporter: pull yes, push no; wrong scope: denied; non-member: not found; anonymous: challenge.
        ok(
            &e.app,
            &e.alice,
            Method::POST,
            &format!("/api/v4/projects/{pid}/members"),
            json!({"user_id": e.bob.id, "access_level": 20}),
        )
        .await;
        for scopes in ["[\"read_registry\"]", "[\"write_registry\"]"] {
            let b = token(&e.app, &e.bob, scopes).await;
            assert_eq!(
                req(
                    &e.app,
                    Some(&b),
                    Method::GET,
                    &format!("/v2/{name}/manifests/v1"),
                    b"",
                    ""
                )
                .await
                .status,
                200
            );
            let r = req(
                &e.app,
                Some(&b),
                Method::POST,
                &format!("/v2/{name}/blobs/uploads/"),
                b"",
                "",
            )
            .await;
            assert_eq!(
                (r.status, r.code()),
                (StatusCode::FORBIDDEN, "DENIED".into())
            );
        }
        let rr = token(&e.app, &e.bob, "[\"read_repository\"]").await;
        assert_eq!(
            req(
                &e.app,
                Some(&rr),
                Method::GET,
                &format!("/v2/{name}/manifests/v1"),
                b"",
                ""
            )
            .await
            .status,
            403
        );
        let c = token(&e.app, &e.carol, "[\"api\"]").await;
        let r = req(
            &e.app,
            Some(&c),
            Method::GET,
            &format!("/v2/{name}/manifests/v1"),
            b"",
            "",
        )
        .await;
        assert_eq!(
            (r.status, r.code()),
            (StatusCode::NOT_FOUND, "NAME_UNKNOWN".into())
        );
        assert_eq!(
            req(
                &e.app,
                None,
                Method::GET,
                &format!("/v2/{name}/manifests/v1"),
                b"",
                ""
            )
            .await
            .status,
            401
        );

        // Deletions: Reporters can't use the REST endpoint; deleting a tag keeps the manifest
        // while another tag points to it.
        let r = call(
            &e.app,
            &e.bob,
            Method::DELETE,
            &format!("/api/v4/projects/{pid}/registry/repositories/{rid}/tags/v2"),
            Value::Null,
        )
        .await;
        assert_eq!(r.status, 403);
        ok(
            &e.app,
            &e.alice,
            Method::DELETE,
            &format!("/api/v4/projects/{pid}/registry/repositories/{rid}/tags/v2"),
            Value::Null,
        )
        .await;
        assert_eq!(
            req(
                &e.app,
                Some(&w),
                Method::DELETE,
                &format!("/v2/{name}/manifests/v1"),
                b"",
                ""
            )
            .await
            .status,
            202
        );
        assert_eq!(
            req(
                &e.app,
                Some(&w),
                Method::GET,
                &format!("/v2/{name}/manifests/{}", digest(&m)),
                b"",
                ""
            )
            .await
            .status,
            200
        );
        assert_eq!(
            req(
                &e.app,
                Some(&w),
                Method::DELETE,
                &format!("/v2/{name}/manifests/latest"),
                b"",
                ""
            )
            .await
            .status,
            202
        );
        let r = req(
            &e.app,
            Some(&w),
            Method::GET,
            &format!("/v2/{name}/manifests/{}", digest(&m)),
            b"",
            "",
        )
        .await;
        assert_eq!(
            (r.status, r.code()),
            (StatusCode::NOT_FOUND, "MANIFEST_UNKNOWN".into())
        );
    }

    #[tokio::test]
    async fn e6_5_cleanup() {
        let e = env().await;
        let pid = project(&e, &e.alice, "public", false).await;
        let name = path_of(&e, pid).await;
        let w = token(&e.app, &e.alice, "[\"api\"]").await;
        let orphan = push_blob(&e.app, &w, &name, b"orphan").await;
        let cfg = push_blob(&e.app, &w, &name, b"{}").await;
        assert_eq!(
            put_manifest(&e.app, &w, &name, "latest", &image(b"{}", &[]))
                .await
                .status,
            201
        );
        // Anonymous pull of a public project.
        assert_eq!(
            req(
                &e.app,
                None,
                Method::GET,
                &format!("/v2/{name}/blobs/{cfg}"),
                b"",
                ""
            )
            .await
            .body,
            b"{}"
        );
        let s = req(
            &e.app,
            Some(&w),
            Method::POST,
            &format!("/v2/{name}/blobs/uploads/"),
            b"",
            "",
        )
        .await;
        let uuid = s.header("docker-upload-uuid").to_string();

        let since = async |d: &str| -> Option<Option<String>> {
            sqlx::query_scalar("SELECT unreferenced_since FROM registry_blobs WHERE digest = ?")
                .bind(d)
                .fetch_optional(&e.app.db)
                .await
                .unwrap()
        };
        super::gc(&e.app).await.unwrap();
        assert!(since(&orphan).await.unwrap().is_some());
        assert_eq!(since(&cfg).await, Some(None));
        assert!(super::blob_path(&e.app, &orphan).exists());

        sqlx::query(
            "UPDATE registry_blobs SET unreferenced_since = ? WHERE unreferenced_since IS NOT NULL",
        )
        .bind(crate::db::in_secs(-25 * 3600))
        .execute(&e.app.db)
        .await
        .unwrap();
        sqlx::query("UPDATE registry_uploads SET created_at = ?")
            .bind(crate::db::in_secs(-25 * 3600))
            .execute(&e.app.db)
            .await
            .unwrap();
        super::gc(&e.app).await.unwrap();
        assert_eq!(since(&orphan).await, None);
        assert!(!super::blob_path(&e.app, &orphan).exists());
        assert_eq!(since(&cfg).await, Some(None), "referenced blobs stay");
        assert!(super::blob_path(&e.app, &cfg).exists());
        assert!(!super::uploads_dir(&e.app).join(&uuid).exists());

        // Retagging `latest` drops the manifest it pointed to, so its layer becomes a candidate.
        let layer = push_blob(&e.app, &w, &name, b"layer-v1").await;
        let v1 = image(b"{}", &[b"layer-v1"]);
        assert_eq!(
            put_manifest(&e.app, &w, &name, "latest", &v1).await.status,
            201
        );
        push_blob(&e.app, &w, &name, b"layer-v2").await;
        assert_eq!(
            put_manifest(&e.app, &w, &name, "latest", &image(b"{}", &[b"layer-v2"]))
                .await
                .status,
            201
        );
        assert_eq!(
            req(
                &e.app,
                Some(&w),
                Method::GET,
                &format!("/v2/{name}/manifests/{}", digest(&v1)),
                b"",
                ""
            )
            .await
            .status,
            404
        );
        super::gc(&e.app).await.unwrap();
        assert!(since(&layer).await.unwrap().is_some());
        assert_eq!(since(&cfg).await, Some(None), "still used by the new image");

        // Deleting the repository makes its blobs candidates.
        let repos = ok(
            &e.app,
            &e.alice,
            Method::GET,
            &format!("/api/v4/projects/{pid}/registry/repositories"),
            Value::Null,
        )
        .await;
        let r = call(
            &e.app,
            &e.alice,
            Method::DELETE,
            &format!(
                "/api/v4/projects/{pid}/registry/repositories/{}",
                repos[0]["id"]
            ),
            Value::Null,
        )
        .await;
        assert_eq!(r.status, 202);
        super::gc(&e.app).await.unwrap();
        assert!(since(&cfg).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn e6_5_job_token() {
        let e = env().await;
        let pid = project(&e, &e.alice, "private", true).await;
        let other = project(&e, &e.alice, "private", false).await;
        let bobs = project(&e, &e.bob, "private", false).await;
        let (name, other, bobs) = (
            path_of(&e, pid).await,
            path_of(&e, other).await,
            ok(
                &e.app,
                &e.bob,
                Method::GET,
                &format!("/api/v4/projects/{bobs}"),
                Value::Null,
            )
            .await,
        );
        let r = ok(
            &e.app,
            &e.alice,
            Method::POST,
            "/api/v4/user/runners",
            json!({"runner_type": "project_type", "project_id": pid}),
        )
        .await;
        ok(
            &e.app,
            &e.alice,
            Method::POST,
            &format!("/api/v4/projects/{pid}/repository/files/.gitlab-ci.yml"),
            json!({"branch": "main", "content": "j:\n  script: x\n", "commit_message": "ci"}),
        )
        .await;
        let job = call(
            &e.app,
            &e.alice,
            Method::POST,
            "/api/v4/jobs/request",
            json!({"token": r["token"]}),
        )
        .await;
        assert_eq!(job.status, 201);
        let jt = job.json["token"].as_str().unwrap().to_string();
        let var = |k: &str| {
            job.json["variables"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["key"] == k)
                .cloned()
                .unwrap_or(Value::Null)
        };
        assert_eq!(var("CI_REGISTRY")["value"], "git.example.test");
        assert_eq!(
            var("CI_REGISTRY_IMAGE")["value"],
            format!("git.example.test/{name}")
        );
        assert_eq!(var("CI_REGISTRY_USER")["value"], "gitlab-ci-token");
        assert_eq!(
            (
                var("CI_REGISTRY_PASSWORD")["value"].as_str(),
                var("CI_REGISTRY_PASSWORD")["masked"].as_bool()
            ),
            (Some(jt.as_str()), Some(true))
        );

        assert_eq!(
            req(&e.app, Some(&jt), Method::GET, "/v2/", b"", "")
                .await
                .status,
            200
        );
        push_blob(&e.app, &jt, &name, b"from ci").await;
        // Other projects: what the job's user can read, never a push.
        let r = req(
            &e.app,
            Some(&jt),
            Method::POST,
            &format!("/v2/{other}/blobs/uploads/"),
            b"",
            "",
        )
        .await;
        assert_eq!(
            (r.status, r.code()),
            (StatusCode::FORBIDDEN, "DENIED".into())
        );
        let r = req(
            &e.app,
            Some(&jt),
            Method::GET,
            &format!(
                "/v2/{}/tags/list",
                bobs["path_with_namespace"].as_str().unwrap().to_lowercase()
            ),
            b"",
            "",
        )
        .await;
        assert_eq!(r.status, 404);
    }

    #[tokio::test]
    async fn one_request_at_a_time_writes_to_an_upload() {
        let e = env().await;
        let pid = project(&e, &e.alice, "private", false).await;
        let name = path_of(&e, pid).await;
        let t = token(&e.app, &e.alice, "[\"api\"]").await;
        let uploads = format!("/v2/{name}/blobs/uploads/");
        let r = req(&e.app, Some(&t), Method::POST, &uploads, b"", "").await;
        let session = r.header("location").to_string();
        let data = b"the bytes of a layer".to_vec();
        // The closing request stays open while another one tries to write.
        let go = std::sync::Arc::new(tokio::sync::Notify::new());
        let (wait, bytes) = (go.clone(), data.clone());
        let body = Body::from_stream(futures_util::stream::once(async move {
            wait.notified().await;
            Ok::<_, std::io::Error>(bytes)
        }));
        let basic =
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, format!("u:{t}"));
        let put = Request::builder()
            .method(Method::PUT)
            .uri(format!("{session}?digest={}", digest(&data)))
            .header("authorization", format!("Basic {basic}"))
            .body(body)
            .unwrap();
        let put = tokio::spawn(crate::server::router(e.app.clone()).oneshot(put));
        while super::WRITERS.lock().unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        for m in [Method::PATCH, Method::PUT, Method::DELETE] {
            let r = req(&e.app, Some(&t), m, &session, b"other", "").await;
            assert_eq!(r.status, StatusCode::CONFLICT);
        }
        go.notify_one();
        assert_eq!(put.await.unwrap().unwrap().status(), StatusCode::CREATED);
        let size: i64 = sqlx::query_scalar("SELECT size FROM registry_blobs")
            .fetch_one(&e.app.db)
            .await
            .unwrap();
        assert_eq!(size, data.len() as i64);
        // A size recorded wrong by an older version is repaired by the next push.
        sqlx::query("UPDATE registry_blobs SET size = 0")
            .execute(&e.app.db)
            .await
            .unwrap();
        let d = push_blob(&e.app, &t, &name, &data).await;
        let blob = format!("/v2/{name}/blobs/{d}");
        let r = req(&e.app, Some(&t), Method::GET, &blob, b"", "").await;
        assert_eq!((r.body.len(), r.header("content-length")), (20, "20"));
    }

    #[tokio::test]
    async fn deleting_images_needs_maintainer() {
        let e = env().await;
        let pid = project(&e, &e.alice, "private", false).await;
        crate::api::tests::member(&e, &e.alice, pid, &e.bob, 30).await;
        let name = path_of(&e, pid).await;
        let (alice, bob) = (
            token(&e.app, &e.alice, "[\"api\"]").await,
            token(&e.app, &e.bob, "[\"api\"]").await,
        );
        push_blob(&e.app, &bob, &name, b"{}").await;
        let m = image(b"{}", &[]);
        put_manifest(&e.app, &bob, &name, "v1", &m).await;
        for reference in ["v1".to_string(), digest(&m)] {
            let uri = format!("/v2/{name}/manifests/{reference}");
            let r = req(&e.app, Some(&bob), Method::DELETE, &uri, b"", "").await;
            assert_eq!(r.status, StatusCode::FORBIDDEN);
        }
        // Its names carry the project's path, which does not change under them.
        let one = format!("/api/v4/projects/{pid}");
        let r = call(
            &e.app,
            &e.alice,
            Method::PUT,
            &one,
            json!({"path": "moved"}),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
        let uri = format!("/v2/{name}/manifests/v1");
        let r = req(&e.app, Some(&alice), Method::DELETE, &uri, b"", "").await;
        assert_eq!(r.status, StatusCode::ACCEPTED);
        ok(
            &e.app,
            &e.alice,
            Method::PUT,
            &one,
            json!({"path": "moved"}),
        )
        .await;
    }

    #[tokio::test]
    async fn e6_5_size_limit_and_disabled() {
        let dir = std::env::temp_dir().join(format!("gitrs-reg-{}", crypto::random_alnum(12)));
        let instance = async |n: &str, extra: &str| {
            let toml = format!(
                "external_url = 'https://git.example.test'\ndata_dir = '{}'\n{extra}",
                dir.join(n).display()
            );
            let app = crate::server::open_app(
                crate::config::Config::from_table(&toml.parse().unwrap()).unwrap(),
            )
            .await
            .unwrap();
            let u = crate::auth::routes::insert_user(&app, "dave", "dave", false, "active")
                .await
                .unwrap();
            ok(
                &app,
                &u,
                Method::POST,
                "/api/v4/projects",
                json!({"name": "p"}),
            )
            .await;
            let t = token(&app, &u, "[\"api\"]").await;
            (app, u, t)
        };
        let (app, _, t) = instance("a", "[limits]\nmax_registry_blob_size = 8\n").await;
        let r = req(
            &app,
            Some(&t),
            Method::POST,
            &format!("/v2/dave/p/blobs/uploads/?digest={}", digest(b"123456789")),
            b"123456789",
            "",
        )
        .await;
        assert_eq!(
            (r.status, r.code()),
            (StatusCode::PAYLOAD_TOO_LARGE, "SIZE_INVALID".into())
        );
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM registry_uploads")
            .fetch_one(&app.db)
            .await
            .unwrap();
        assert_eq!(left, 0, "the upload is dropped");
        push_blob(&app, &t, "dave/p", b"12345678").await;
        // The project's limit counts what it stores and what it uploads.
        let (app, _, t) = instance("c", "[limits]\nmax_registry_project_size = 10\n").await;
        push_blob(&app, &t, "dave/p", b"12345678").await;
        push_blob(&app, &t, "dave/p", b"1234").await;
        let uploads = "/v2/dave/p/blobs/uploads/";
        let r = req(&app, Some(&t), Method::POST, uploads, b"", "").await;
        assert_eq!(
            (r.status, r.code()),
            (StatusCode::PAYLOAD_TOO_LARGE, "DENIED".into())
        );
        // Small requests are checked like large ones.
        let (app, _, t) = instance("e", "[limits]\nmax_registry_project_size = 10\n").await;
        let r = req(&app, Some(&t), Method::POST, uploads, b"", "").await;
        let session = r.header("location").to_string();
        for (data, status) in [(&b"123456789012"[..], 202), (b"3", 413)] {
            let r = req(&app, Some(&t), Method::PATCH, &session, data, "").await;
            assert_eq!(r.status, status);
        }
        let (app, _, t) = instance("d", "").await;
        for _ in 0..=super::MAX_UPLOADS {
            let r = req(&app, Some(&t), Method::POST, uploads, b"", "").await;
            assert_eq!(r.status, StatusCode::ACCEPTED);
        }
        let r = req(&app, Some(&t), Method::POST, uploads, b"", "").await;
        assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
        let (app, u, t) = instance("b", "[registry]\nenabled = false\n").await;
        assert_eq!(
            req(&app, Some(&t), Method::GET, "/v2/", b"", "")
                .await
                .status,
            404
        );
        let p = ok(
            &app,
            &u,
            Method::GET,
            "/api/v4/projects/dave%2Fp",
            Value::Null,
        )
        .await;
        assert_eq!(p["container_registry_image_prefix"], Value::Null);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
