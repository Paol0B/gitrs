//! Smart HTTP transport: authenticate, authorize, then pipe the HTTP stream through
//! `git upload-pack` / `git receive-pack --stateless-rpc`. Packs are never buffered.

use std::process::Stdio;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures_util::{Stream, StreamExt};
use serde::Deserialize;
use tokio::io::AsyncWriteExt;
use tokio::process::ChildStdin;

use crate::auth::routes::ClientIp;
use crate::auth::{GitIdentity, git_basic_auth};
use crate::error::{ApiError, ApiResult};
use crate::git::cmd::{self, Pace};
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
    /// The personal access token used, if any.
    pub token_id: Option<i64>,
    /// May the caller read the project's code? Not implied by reading its wiki.
    pub code: bool,
    /// `<project>.wiki.git`: the project's wiki repository (E6.2).
    pub wiki: bool,
    /// Who the git process works for (`cmd::client_key`).
    pub client: String,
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
            let user_id = user.map(|u| u.id);
            Ok(Authorized {
                project_id: project.id,
                user_id,
                token_id: None,
                code: true,
                wiki,
                client: cmd::client_key(user_id, ip),
            })
        }
        GitIdentity::Anonymous => {
            if svc == Service::Upload && project.visibility == "public" {
                Ok(Authorized {
                    project_id: project.id,
                    user_id: None,
                    token_id: None,
                    code: true,
                    wiki,
                    client: cmd::client_key(None, ip),
                })
            } else {
                Err(need_auth())
            }
        }
        GitIdentity::User {
            user,
            scopes,
            token_id,
        } => {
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
            let code = access >= crate::models::REPORTER || project.visibility != "private";
            let can = match svc {
                // Anyone who sees the project reads its wiki.
                Service::Upload => wiki || code,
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
                token_id: Some(token_id),
                code,
                wiki,
                client: cmd::client_key(Some(user.id), ip),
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
    match spawn(&app, &auth, svc, proto, None).await {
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
    match spawn(&app, &auth, svc, proto, Some(body)).await {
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

/// Runs git for a client and returns its output as a body stream.
async fn spawn(
    app: &AppState,
    auth: &Authorized,
    svc: Service,
    proto: Option<String>,
    body: Option<Body>,
) -> ApiResult<impl Stream<Item = std::io::Result<Bytes>> + Send + 'static> {
    let dir = if auth.wiki {
        crate::api::wiki::ensure_repo(app, auth.project_id).await?
    } else {
        app.cfg.repo_path(auth.project_id)
    };
    let permit = cmd::client_permit(app, &auth.client).await?;
    let mut c = cmd::command(app, None);
    c.arg(svc.name()).arg("--stateless-rpc");
    if body.is_none() {
        c.arg("--http-backend-info-refs");
    }
    c.arg(&dir).stdout(Stdio::piped()).stderr(Stdio::null());
    if let Some(p) = proto {
        c.env("GIT_PROTOCOL", p);
    }
    // Dropped, and forgotten, with the process.
    let mut push = None;
    if svc == Service::Receive && body.is_some() {
        let token = crate::git::hooks::register_push(crate::git::hooks::PushCtx {
            project_id: auth.project_id,
            user_id: auth.user_id.unwrap_or(0),
            token_id: auth.token_id,
            wiki: auth.wiki,
        });
        c.env("GITRS_HOOK_TOKEN", &token.0)
            .env("GITRS_SOCKET", &app.cfg.socket);
        push = Some(token);
    }
    if body.is_some() {
        c.stdin(Stdio::piped());
    }
    let mut child = c
        .spawn()
        .map_err(|e| ApiError::internal(format!("spawning git {}: {e}", svc.name())))?;
    if let Some(body) = body {
        let stdin = child.stdin.take().expect("stdin piped");
        // Like `git http-backend` behind a CGI server, the response starts only once the request
        // has been read entirely: reverse proxies such as nginx are not full-duplex and stop
        // forwarding the request body once response headers arrive. Nothing is buffered here,
        // git reads straight from the pipe. A client that stalls ends its request early, which git
        // refuses.
        feed(stdin, body, crate::params::drain_cap(app.cfg.max_push_size)).await;
    }
    Ok(cmd::stream_output(
        child,
        svc == Service::Receive,
        (permit, push),
    ))
}

/// Copies the request body to git. If git stops reading early (e.g. the pack exceeds
/// receive.maxInputSize) the request is still drained, up to `drain_cap`, so the client gets git's
/// error report instead of a broken stream. Git may also stop reading because its own output waits
/// for a client that is still sending: that too ends the request after a while.
async fn feed(mut stdin: ChildStdin, body: Body, drain_cap: u64) {
    let mut s = body.into_data_stream();
    let mut pace = Pace::default();
    let mut open = true;
    let mut drained: u64 = 0;
    while let Some(Some(Ok(chunk))) = pace.wait(s.next()).await {
        pace.moved(chunk.len());
        if open {
            match pace.wait(stdin.write_all(&chunk)).await {
                Some(r) => open = r.is_ok(),
                None => break,
            }
        }
        if !open {
            drained += chunk.len() as u64;
            if drained > drain_cap {
                break;
            }
        }
    }
    let _ = stdin.shutdown().await;
}
