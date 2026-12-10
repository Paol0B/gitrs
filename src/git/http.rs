//! Smart HTTP transport: authenticate, authorize, then pipe the HTTP stream through
//! `git upload-pack` / `git receive-pack --stateless-rpc`. Packs are never buffered.

use std::pin::Pin;
use std::process::Stdio;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures_util::{Stream, StreamExt};
use serde::Deserialize;
use std::future::Future;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, ChildStdout};
use tokio::sync::OwnedSemaphorePermit;
use tokio_util::io::ReaderStream;

use crate::auth::routes::ClientIp;
use crate::auth::{GitIdentity, git_basic_auth};
use crate::error::{ApiError, ApiResult};
use crate::models::DEVELOPER;
use crate::perm;
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/{ns}/{repo}/info/refs", get(info_refs))
        .route("/{ns}/{repo}/git-upload-pack", post(upload_pack))
        .route("/{ns}/{repo}/git-receive-pack", post(receive_pack))
        .layer(tower_http::decompression::RequestDecompressionLayer::new().gzip(true))
        .layer(axum::extract::DefaultBodyLimit::disable())
}

/// The git and LFS endpoints below a repository path.
const GIT_SUFFIXES: &[&str] = &[
    "/info/refs",
    "/git-upload-pack",
    "/git-receive-pack",
    "/info/lfs/objects/batch",
    "/info/lfs/objects/verify",
];

/// Projects in subgroups (`/group/sub/project.git/info/refs`): the routes take the namespace as one
/// segment, so its slashes are percent-encoded before routing (the `Path` extractor decodes them).
pub fn nested_path(mut req: axum::extract::Request) -> axum::extract::Request {
    let path = req.uri().path();
    if path.starts_with("/api/") || path.starts_with("/-/") {
        return req;
    }
    let at = GIT_SUFFIXES
        .iter()
        .find_map(|s| path.strip_suffix(s).map(str::len))
        .or_else(|| path.find("/gitlab-lfs/objects/"));
    let Some(at) = at else { return req };
    let (prefix, suffix) = path.split_at(at);
    let segs: Vec<&str> = prefix.trim_start_matches('/').split('/').collect();
    if segs.len() < 3 || segs.iter().any(|s| s.is_empty()) {
        return req;
    }
    let (repo, ns) = segs.split_last().expect("3 segments");
    let mut pq = format!("/{}/{repo}{suffix}", ns.join("%2F"));
    if let Some(q) = req.uri().query() {
        pq = format!("{pq}?{q}");
    }
    let mut parts = req.uri().clone().into_parts();
    if let Ok(pq) = pq.parse() {
        parts.path_and_query = Some(pq);
        if let Ok(u) = axum::http::Uri::from_parts(parts) {
            *req.uri_mut() = u;
        }
    }
    req
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Service {
    Upload,
    Receive,
}

impl Service {
    fn name(self) -> &'static str {
        match self {
            Service::Upload => "upload-pack",
            Service::Receive => "receive-pack",
        }
    }
}

pub(crate) fn plain(status: StatusCode, msg: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        format!("{msg}\n"),
    )
        .into_response()
}

fn need_auth() -> Response {
    let mut r = plain(
        StatusCode::UNAUTHORIZED,
        "HTTP Basic: Access denied. Use a personal access token as password.",
    );
    r.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static("Basic realm=\"gitrs\""),
    );
    r
}

pub(crate) struct Authorized {
    pub project_id: i64,
    pub user_id: Option<i64>,
    pub access: i64,
    /// `<project>.wiki.git`: the project's wiki repository (E6.2).
    pub wiki: bool,
}

/// Resolves the project and checks the caller may use `svc` on it.
pub(crate) async fn authorize(
    app: &App,
    ns: &str,
    repo: &str,
    svc: Service,
    headers: &HeaderMap,
    ip: std::net::IpAddr,
) -> Result<Authorized, Response> {
    let ident = match git_basic_auth(app, headers, ip).await {
        Ok(Some(i)) => i,
        Ok(None) => return Err(need_auth()),
        Err(e) => return Err(e.into_response()),
    };
    let name = repo.strip_suffix(".git").unwrap_or(repo);
    let (name, wiki) = match name.strip_suffix(".wiki") {
        Some(n) => (n, true),
        None => (name, false),
    };
    let path = format!("{ns}/{name}");
    let project = match perm::find_project(app, &path).await {
        Ok(p) => p,
        Err(e) => return Err(e.into_response()),
    };
    let anonymous = matches!(ident, GitIdentity::Anonymous);
    let Some(project) = project else {
        return Err(if anonymous {
            need_auth()
        } else {
            plain(
                StatusCode::NOT_FOUND,
                "The project you were looking for could not be found.",
            )
        });
    };
    match ident {
        GitIdentity::Job { project_id, user } => {
            if svc == Service::Receive || project_id != project.id {
                return Err(plain(
                    StatusCode::FORBIDDEN,
                    "The CI job token can only read its own project.",
                ));
            }
            Ok(Authorized {
                project_id: project.id,
                user_id: user.map(|u| u.id),
                access: 0,
                wiki,
            })
        }
        GitIdentity::Anonymous => {
            if svc == Service::Upload && project.visibility == "public" {
                Ok(Authorized {
                    project_id: project.id,
                    user_id: None,
                    access: 0,
                    wiki,
                })
            } else {
                Err(need_auth())
            }
        }
        GitIdentity::User { user, scopes } => {
            let scope_ok = scopes.iter().any(|s| {
                s == "api"
                    || s == "write_repository"
                    || (svc == Service::Upload && s == "read_repository")
            });
            if !scope_ok {
                return Err(plain(
                    StatusCode::FORBIDDEN,
                    "The token does not have the required scope.",
                ));
            }
            let member = perm::member_level(app, &project, user.id)
                .await
                .map_err(IntoResponse::into_response)?;
            if !perm::visible(&project, Some(&user), member) {
                return Err(plain(
                    StatusCode::NOT_FOUND,
                    "The project you were looking for could not be found.",
                ));
            }
            let access = if user.is_admin {
                crate::models::OWNER
            } else {
                member.unwrap_or(0)
            };
            let can = match svc {
                // Anyone who sees the project reads its wiki.
                Service::Upload => {
                    wiki || access >= crate::models::REPORTER || project.visibility != "private"
                }
                Service::Receive => access >= DEVELOPER,
            };
            if !can {
                return Err(plain(
                    StatusCode::FORBIDDEN,
                    "You are not allowed to push code to this project.",
                ));
            }
            Ok(Authorized {
                project_id: project.id,
                user_id: Some(user.id),
                access,
                wiki,
            })
        }
    }
}

fn protocol_env(headers: &HeaderMap) -> Option<String> {
    let v = headers.get("git-protocol")?.to_str().ok()?;
    // Only pass through well-formed `key=value[:key=value]` (e.g. "version=2").
    v.split(':')
        .all(|kv| {
            kv.split_once('=').is_some_and(|(k, val)| {
                !k.is_empty()
                    && k.chars()
                        .chain(val.chars())
                        .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
            })
        })
        .then(|| v.to_string())
}

#[derive(Deserialize)]
struct RefsQuery {
    service: Option<String>,
}

async fn info_refs(
    State(app): State<AppState>,
    Path((ns, repo)): Path<(String, String)>,
    ClientIp(ip): ClientIp,
    Query(q): Query<RefsQuery>,
    headers: HeaderMap,
) -> Response {
    let svc = match q.service.as_deref() {
        Some("git-upload-pack") => Service::Upload,
        Some("git-receive-pack") => Service::Receive,
        _ => {
            return plain(
                StatusCode::FORBIDDEN,
                "Only the smart HTTP protocol is supported.",
            );
        }
    };
    let auth = match authorize(&app, &ns, &repo, svc, &headers, ip).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let proto = protocol_env(&headers);
    let v2 = svc == Service::Upload && proto.as_deref().is_some_and(|p| p.contains("version=2"));
    let mut prefix = Vec::new();
    if !v2 {
        let line = format!("# service=git-{}\n", svc.name());
        prefix.extend_from_slice(format!("{:04x}{line}0000", line.len() + 4).as_bytes());
    }
    match spawn(&app, &auth, svc, true, proto, Body::empty()).await {
        Ok(stream) => {
            let body =
                futures_util::stream::once(
                    async move { Ok::<_, std::io::Error>(Bytes::from(prefix)) },
                )
                .chain(stream);
            git_response(
                &format!("application/x-git-{}-advertisement", svc.name()),
                Body::from_stream(body),
            )
        }
        Err(e) => e.into_response(),
    }
}

async fn upload_pack(
    State(app): State<AppState>,
    Path((ns, repo)): Path<(String, String)>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    body: Body,
) -> Response {
    rpc(app, ns, repo, ip, headers, body, Service::Upload).await
}

async fn receive_pack(
    State(app): State<AppState>,
    Path((ns, repo)): Path<(String, String)>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    body: Body,
) -> Response {
    rpc(app, ns, repo, ip, headers, body, Service::Receive).await
}

async fn rpc(
    app: AppState,
    ns: String,
    repo: String,
    ip: std::net::IpAddr,
    headers: HeaderMap,
    body: Body,
    svc: Service,
) -> Response {
    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if ct != format!("application/x-git-{}-request", svc.name()) {
        return plain(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Unexpected content type.",
        );
    }
    let auth = match authorize(&app, &ns, &repo, svc, &headers, ip).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let proto = protocol_env(&headers);
    match spawn(&app, &auth, svc, false, proto, body).await {
        Ok(stream) => git_response(
            &format!("application/x-git-{}-result", svc.name()),
            Body::from_stream(stream),
        ),
        Err(e) => e.into_response(),
    }
}

fn git_response(ctype: &str, body: Body) -> Response {
    let mut r = Response::new(body);
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_str(ctype).unwrap());
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, max-age=0, must-revalidate"),
    );
    h.insert(
        header::EXPIRES,
        HeaderValue::from_static("Fri, 01 Jan 1980 00:00:00 GMT"),
    );
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    r
}

/// Child process output as a body stream; keeps the semaphore permit until git exits.
struct ProcStream {
    inner: ReaderStream<ChildStdout>,
    child: Option<Child>,
    permit: Option<OwnedSemaphorePermit>,
    /// Resolves once the request body has been fully read: the response only ends after that,
    /// so reverse proxies never see a response completing before its request.
    body_done: Option<tokio::sync::oneshot::Receiver<()>>,
}

impl Stream for ProcStream {
    type Item = std::io::Result<Bytes>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match Pin::new(&mut self.inner).poll_next(cx) {
            Poll::Ready(None) => match self.body_done.as_mut() {
                Some(rx) => match Pin::new(rx).poll(cx) {
                    Poll::Ready(_) => {
                        self.body_done = None;
                        Poll::Ready(None)
                    }
                    Poll::Pending => Poll::Pending,
                },
                None => Poll::Ready(None),
            },
            other => other,
        }
    }
}

impl Drop for ProcStream {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let permit = self.permit.take();
            tokio::spawn(async move {
                // Let git finish (post-receive hooks run after the report); hard cap at 1 h.
                if tokio::time::timeout(Duration::from_secs(3600), child.wait())
                    .await
                    .is_err()
                {
                    let _ = child.kill().await;
                }
                drop(permit);
            });
        }
    }
}

async fn spawn(
    app: &AppState,
    auth: &Authorized,
    svc: Service,
    advertise: bool,
    proto: Option<String>,
    body: Body,
) -> ApiResult<ProcStream> {
    let dir = if auth.wiki {
        crate::api::wiki::ensure_repo(app, auth.project_id).await?
    } else {
        app.cfg.repo_path(auth.project_id)
    };
    let permit = crate::git::cmd::permit(app).await?;
    let mut c = crate::git::cmd::command(app, None);
    c.arg(svc.name()).arg("--stateless-rpc");
    if advertise {
        c.arg("--http-backend-info-refs");
    }
    c.arg(&dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(Stdio::piped());
    if let Some(p) = proto {
        c.env("GIT_PROTOCOL", p);
    }
    if svc == Service::Receive && !advertise {
        let token = crate::git::hooks::register_push(
            app,
            auth.project_id,
            auth.user_id.unwrap_or(0),
            auth.access,
            auth.wiki,
        );
        c.env("GITRS_HOOK_TOKEN", token)
            .env("GITRS_SOCKET", app.cfg.socket_path());
    }
    let mut child = c
        .spawn()
        .map_err(|e| ApiError::internal(format!("spawning git {}: {e}", svc.name())))?;
    let mut stdin = child.stdin.take().expect("stdin piped");
    let stdout = child.stdout.take().expect("stdout piped");
    // If git stops reading early (e.g. the pack exceeds receive.maxInputSize) keep draining the
    // request, up to a cap, so the client gets git's error report instead of a broken stream.
    let drain_cap = crate::params::drain_cap(app.cfg.max_push_size);
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let mut s = body.into_data_stream();
        let mut open = true;
        let mut drained: u64 = 0;
        while let Some(chunk) = s.next().await {
            let Ok(chunk) = chunk else { break };
            if open && stdin.write_all(&chunk).await.is_err() {
                open = false;
            }
            if !open {
                drained += chunk.len() as u64;
                if drained > drain_cap {
                    break;
                }
            }
        }
        let _ = stdin.shutdown().await;
        drop(stdin);
        let _ = done_tx.send(());
    });
    // Like `git http-backend` behind a CGI server, the response starts only once the request
    // has been read entirely: reverse proxies such as nginx are not full-duplex and stop
    // forwarding the request body once response headers arrive. Nothing is buffered here,
    // git reads straight from the pipe.
    if !advertise {
        let _ = done_rx.await;
        return Ok(ProcStream {
            inner: ReaderStream::with_capacity(stdout, 64 * 1024),
            child: Some(child),
            permit: Some(permit),
            body_done: None,
        });
    }
    Ok(ProcStream {
        inner: ReaderStream::with_capacity(stdout, 64 * 1024),
        child: Some(child),
        permit: Some(permit),
        body_done: Some(done_rx),
    })
}
