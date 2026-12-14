//! Git LFS (SPEC-EVOLUTIVA E4.4): batch API with the `basic` transfer. Objects live in
//! `<data>/lfs/<aa>/<bb>/<oid>`, addressed by SHA-256 and shared between projects; a project may
//! read only objects linked to it. Uploads stream to a temporary file and are kept only if their
//! hash and size match. The locking API is not offered (404).

use std::path::PathBuf;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use futures_util::StreamExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use super::http::{Authorized, Service, authorize, plain};
use crate::auth::routes::ClientIp;
use crate::db;
use crate::state::{App, AppState};

const LFS_JSON: &str = "application/vnd.git-lfs+json";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/{ns}/{repo}/info/lfs/objects/batch", post(batch))
        .route("/{ns}/{repo}/info/lfs/objects/verify", post(verify))
        .route("/{ns}/{repo}/gitlab-lfs/objects/{oid}", get(download))
        .route("/{ns}/{repo}/gitlab-lfs/objects/{oid}/{size}", put(upload))
}

pub fn object_path(app: &App, oid: &str) -> PathBuf {
    app.cfg
        .data_dir
        .join("lfs")
        .join(&oid[..2])
        .join(&oid[2..4])
        .join(oid)
}

fn valid_oid(oid: &str) -> bool {
    oid.len() == 64
        && oid
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn lfs_error(status: StatusCode, msg: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, LFS_JSON)],
        Json(json!({"message": msg})),
    )
        .into_response()
}

async fn auth_lfs(
    app: &App,
    ns: &str,
    repo: &str,
    svc: Service,
    headers: &HeaderMap,
    ip: std::net::IpAddr,
) -> Result<Authorized, Response> {
    if !app.cfg.lfs_enabled {
        return Err(lfs_error(
            StatusCode::NOT_IMPLEMENTED,
            "Git LFS is not enabled on this server",
        ));
    }
    let a = authorize(app, ns, repo, svc, headers, ip).await?;
    // Objects belong to the project, also when asked for through its wiki.
    if !a.code {
        return Err(lfs_error(
            StatusCode::FORBIDDEN,
            "You are not allowed to download code from this project",
        ));
    }
    let enabled: bool = sqlx::query_scalar("SELECT lfs_enabled FROM projects WHERE id = ?")
        .bind(a.project_id)
        .fetch_one(&app.db)
        .await
        .map_err(|e| crate::error::ApiError::from(e).into_response())?;
    if !enabled {
        return Err(lfs_error(
            StatusCode::NOT_IMPLEMENTED,
            "Git LFS is not enabled for this project",
        ));
    }
    Ok(a)
}

async fn linked(app: &App, project_id: i64, oid: &str) -> Result<Option<i64>, Response> {
    sqlx::query_scalar("SELECT o.size FROM lfs_objects o JOIN lfs_objects_projects l ON l.oid = o.oid WHERE l.project_id = ? AND o.oid = ?")
        .bind(project_id)
        .bind(oid)
        .fetch_optional(&app.db)
        .await
        .map_err(|e| crate::error::ApiError::from(e).into_response())
}

/// `POST /<path>.git/info/lfs/objects/batch`.
async fn batch(
    State(app): State<AppState>,
    Path((ns, repo)): Path<(String, String)>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<Value>,
) -> Response {
    let op = req["operation"].as_str().unwrap_or("");
    let svc = match op {
        "download" => Service::Upload,
        "upload" => Service::Receive,
        _ => {
            return lfs_error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "operation must be download or upload",
            );
        }
    };
    let a = match auth_lfs(&app, &ns, &repo, svc, &headers, ip).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    if let Some(t) = req["transfers"].as_array()
        && !t.iter().any(|x| x == "basic")
    {
        return lfs_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "only the basic transfer is supported",
        );
    }
    let base = format!("{}/{ns}/{repo}", app.cfg.external_url);
    let mut hdr = serde_json::Map::new();
    if let Some(v) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        hdr.insert("Authorization".into(), json!(v));
    }
    let mut out = vec![];
    for o in req["objects"].as_array().into_iter().flatten().take(1000) {
        let oid = o["oid"].as_str().unwrap_or("").to_string();
        let size = o["size"].as_i64().unwrap_or(-1);
        if !valid_oid(&oid) || size < 0 {
            out.push(json!({"oid": oid, "size": size, "error": {"code": 422, "message": "Invalid object"}}));
            continue;
        }
        let have = match linked(&app, a.project_id, &oid).await {
            Ok(h) => h,
            Err(r) => return r,
        };
        let obj = if op == "download" {
            match have {
                Some(s) => json!({"oid": oid, "size": s, "authenticated": true, "actions": {
                    "download": {"href": format!("{base}/gitlab-lfs/objects/{oid}"), "header": hdr, "expires_in": 3600}}}),
                None => {
                    json!({"oid": oid, "size": size, "error": {"code": 404, "message": "Object does not exist on the server"}})
                }
            }
        } else if size as u64 > app.cfg.max_lfs_object_size {
            json!({"oid": oid, "size": size, "error": {"code": 413, "message": "Object is larger than the allowed size"}})
        } else if have.is_some() || link_existing(&app, &a, &oid, size).await {
            // Already here (or in another project the caller reads: shared, not uploaded again).
            json!({"oid": oid, "size": size, "authenticated": true})
        } else {
            json!({"oid": oid, "size": size, "authenticated": true, "actions": {
                "upload": {"href": format!("{base}/gitlab-lfs/objects/{oid}/{size}"), "header": hdr, "expires_in": 3600},
                "verify": {"href": format!("{base}/info/lfs/objects/verify"), "header": hdr, "expires_in": 3600}}})
        };
        out.push(obj);
    }
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, LFS_JSON)],
        Json(json!({"transfer": "basic", "objects": out, "hash_algo": "sha256"})),
    )
        .into_response()
}

/// Held while an object's file and rows change together, so that the cleanup never takes a file that
/// is being linked.
static STORE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Links an object already stored (same size) for a project whose code the caller reads. For any
/// other object the caller must upload the content: knowing its hash is not having it.
async fn link_existing(app: &App, a: &Authorized, oid: &str, size: i64) -> bool {
    let Some(Ok(Some(user))) = (match a.user_id {
        Some(id) => Some(crate::auth::user_by_id(app, id).await),
        None => None,
    }) else {
        return false;
    };
    let _lock = STORE.lock().await;
    let exists: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT o.size FROM lfs_objects o WHERE o.oid = ? AND EXISTS (SELECT 1 FROM lfs_objects_projects l \
         JOIN projects p ON p.id = l.project_id WHERE l.oid = o.oid AND {})",
        crate::perm::code_filter(Some(&user))
    )))
    .bind(oid)
    .fetch_optional(&app.db)
    .await
    .ok()
    .flatten();
    if exists != Some(size) || !object_path(app, oid).exists() {
        return false;
    }
    sqlx::query(
        "INSERT OR IGNORE INTO lfs_objects_projects (project_id, oid, created_at) VALUES (?,?,?)",
    )
    .bind(a.project_id)
    .bind(oid)
    .bind(db::now())
    .execute(&app.db)
    .await
    .is_ok()
}

/// `GET /<path>.git/gitlab-lfs/objects/:oid`.
async fn download(
    State(app): State<AppState>,
    Path((ns, repo, oid)): Path<(String, String, String)>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Response {
    let a = match auth_lfs(&app, &ns, &repo, Service::Upload, &headers, ip).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    if !valid_oid(&oid) {
        return plain(StatusCode::NOT_FOUND, "Not found");
    }
    match linked(&app, a.project_id, &oid).await {
        Ok(Some(size)) => serve(&app, &oid, size).await,
        Ok(None) => plain(StatusCode::NOT_FOUND, "Not found"),
        Err(r) => r,
    }
}

/// Streams a stored object.
pub async fn serve(app: &App, oid: &str, size: i64) -> Response {
    match tokio::fs::File::open(object_path(app, oid)).await {
        Ok(f) => (
            [
                (header::CONTENT_TYPE, "application/octet-stream".to_string()),
                (header::CONTENT_LENGTH, size.to_string()),
            ],
            Body::from_stream(tokio_util::io::ReaderStream::new(f)),
        )
            .into_response(),
        Err(_) => plain(StatusCode::NOT_FOUND, "Not found"),
    }
}

/// `PUT /<path>.git/gitlab-lfs/objects/:oid/:size`: streamed to a temporary file, kept only if
/// the SHA-256 and size match.
async fn upload(
    State(app): State<AppState>,
    Path((ns, repo, oid, size)): Path<(String, String, String, i64)>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let a = match auth_lfs(&app, &ns, &repo, Service::Receive, &headers, ip).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    if !valid_oid(&oid) || size < 0 {
        return lfs_error(StatusCode::UNPROCESSABLE_ENTITY, "Invalid object");
    }
    if size as u64 > app.cfg.max_lfs_object_size {
        return lfs_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Object is larger than the allowed size",
        );
    }
    let tmp_dir = app.cfg.data_dir.join("lfs").join("tmp");
    if let Err(e) = tokio::fs::create_dir_all(&tmp_dir).await {
        return lfs_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string());
    }
    let tmp = tmp_dir.join(crate::crypto::random_alnum(16));
    let res: Result<(), (StatusCode, String)> = async {
        let mut f = tokio::fs::File::create(&tmp).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let mut hasher = Sha256::new();
        let mut n: u64 = 0;
        let mut stream = body.into_data_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
            n += chunk.len() as u64;
            if n > size as u64 {
                return Err((StatusCode::UNPROCESSABLE_ENTITY, "The object is larger than declared".into()));
            }
            hasher.update(&chunk);
            f.write_all(&chunk).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        }
        f.flush().await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        if n != size as u64 {
            return Err((StatusCode::UNPROCESSABLE_ENTITY, "The object size does not match".into()));
        }
        if hex::encode(hasher.finalize()) != oid {
            return Err((StatusCode::UNPROCESSABLE_ENTITY, "The object content does not match its SHA-256".into()));
        }
        let dest = object_path(&app, &oid);
        tokio::fs::create_dir_all(dest.parent().expect("parent")).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let _lock = STORE.lock().await;
        tokio::fs::rename(&tmp, &dest).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let now = db::now();
        let db_err = |e: sqlx::Error| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
        sqlx::query("INSERT OR IGNORE INTO lfs_objects (oid, size, created_at) VALUES (?,?,?)").bind(&oid).bind(size).bind(&now).execute(&app.db).await.map_err(db_err)?;
        sqlx::query("INSERT OR IGNORE INTO lfs_objects_projects (project_id, oid, created_at) VALUES (?,?,?)")
            .bind(a.project_id)
            .bind(&oid)
            .bind(&now)
            .execute(&app.db)
            .await
            .map_err(db_err)?;
        Ok(())
    }
    .await;
    let _ = tokio::fs::remove_file(&tmp).await;
    match res {
        Ok(()) => StatusCode::OK.into_response(),
        Err((s, m)) => lfs_error(s, &m),
    }
}

/// `POST /<path>.git/info/lfs/objects/verify`: 200 if the object is stored for this project.
async fn verify(
    State(app): State<AppState>,
    Path((ns, repo)): Path<(String, String)>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<Value>,
) -> Response {
    let a = match auth_lfs(&app, &ns, &repo, Service::Receive, &headers, ip).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let oid = req["oid"].as_str().unwrap_or("");
    match linked(&app, a.project_id, oid).await {
        Ok(Some(s)) if Some(s) == req["size"].as_i64() => StatusCode::OK.into_response(),
        Ok(_) => lfs_error(StatusCode::NOT_FOUND, "Object does not exist on the server"),
        Err(r) => r,
    }
}

/// Parses a Git LFS pointer file: (oid, size).
pub fn parse_pointer(data: &[u8]) -> Option<(String, i64)> {
    if data.len() > 512 {
        return None;
    }
    let text = std::str::from_utf8(data).ok()?;
    if !text.starts_with("version https://git-lfs.github.com/spec/v1") {
        return None;
    }
    let mut oid = None;
    let mut size = None;
    for l in text.lines() {
        if let Some(o) = l.strip_prefix("oid sha256:") {
            oid = Some(o.trim().to_string());
        } else if let Some(s) = l.strip_prefix("size ") {
            size = s.trim().parse().ok();
        }
    }
    Some((oid.filter(|o| valid_oid(o))?, size?))
}

/// Deletes stored objects no project references any more (after a project deletion).
pub async fn collect_garbage(app: &App) -> crate::error::ApiResult<()> {
    let orphans: Vec<String> = sqlx::query_scalar(
        "SELECT oid FROM lfs_objects WHERE oid NOT IN (SELECT oid FROM lfs_objects_projects)",
    )
    .fetch_all(&app.db)
    .await?;
    for oid in orphans {
        let _lock = STORE.lock().await;
        // Only if it is still an orphan.
        let gone = sqlx::query("DELETE FROM lfs_objects WHERE oid = ? AND oid NOT IN (SELECT oid FROM lfs_objects_projects)").bind(&oid).execute(&app.db).await?;
        if gone.rows_affected() > 0 {
            let _ = tokio::fs::remove_file(object_path(app, &oid)).await;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn pointers() {
        let oid = "a".repeat(64);
        let p = format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize 123\n");
        assert_eq!(super::parse_pointer(p.as_bytes()), Some((oid, 123)));
        assert!(super::parse_pointer(b"hello").is_none());
    }
}
