//! User and project avatars: upload (GitLab's `PUT /user/avatar`, plus internal endpoints for
//! projects and for removal), storage under `data_dir/avatars/<kind>/<id>/<hash>.<ext>` and
//! serving at GitLab's `/uploads/-/system/<kind>/avatar/<id>/<file>` paths.

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::{Multipart, Path, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, put};
use serde_json::{Value, json};

use crate::auth::Auth;
use crate::error::{ApiError, ApiResult};
use crate::models::{MAINTAINER, Namespace, OWNER, Project, User};
use crate::perm;
use crate::state::{App, AppState};

/// GitLab's limit for avatars.
const MAX_SIZE: u64 = 200 * 1024;

#[derive(Clone, Copy)]
enum Kind {
    User,
    Project,
    Group,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::User => "user",
            Kind::Project => "project",
            Kind::Group => "group",
        }
    }
    fn table(self) -> &'static str {
        match self {
            Kind::User => "users",
            Kind::Project => "projects",
            Kind::Group => "namespaces",
        }
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v4/user/avatar",
            put(upload_user).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route("/-/profile/avatar", delete(remove_user))
        .route(
            "/-/projects/{id}/avatar",
            put(upload_project)
                .delete(remove_project)
                .layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route("/api/v4/projects/{id}/avatar", get(project_avatar))
        .route(
            "/-/groups/{id}/avatar",
            put(upload_group)
                .delete(remove_group)
                .layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route(
            "/uploads/-/system/group/avatar/{id}/{file}",
            get(serve_group),
        )
        .route("/uploads/-/system/user/avatar/{id}/{file}", get(serve_user))
        .route(
            "/uploads/-/system/project/avatar/{id}/{file}",
            get(serve_project),
        )
}

fn url(app: &App, kind: Kind, id: i64, file: Option<&str>) -> Value {
    match file {
        Some(f) => json!(app.url(&format!(
            "/uploads/-/system/{}/avatar/{id}/{f}",
            kind.name()
        ))),
        None => Value::Null,
    }
}

pub fn user_url(app: &App, u: &User) -> Value {
    url(app, Kind::User, u.id, u.avatar.as_deref())
}

pub fn project_url(app: &App, p: &Project) -> Value {
    url(app, Kind::Project, p.id, p.avatar.as_deref())
}

pub fn group_url(app: &App, g: &Namespace) -> Value {
    url(app, Kind::Group, g.id, g.avatar.as_deref())
}

async fn upload_group(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    mp: Multipart,
) -> ApiResult<Json<Value>> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(OWNER)?;
    Ok(Json(
        json!({"avatar_url": store(&app, Kind::Group, ctx.id(), mp).await?}),
    ))
}

async fn remove_group(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id).await?;
    ctx.require(OWNER)?;
    set(&app, Kind::Group, ctx.id(), None).await?;
    Ok(crate::api::no_content())
}

async fn serve_group(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, file)): Path<(i64, String)>,
) -> ApiResult<Response> {
    let ctx = perm::group_ctx(&app, &auth, &id.to_string()).await?;
    serve(
        &app,
        Kind::Group,
        ctx.id(),
        &file,
        ctx.group.visibility != "public",
    )
    .await
}

/// The image type from its first bytes (never SVG: it can carry scripts).
fn sniff(d: &[u8]) -> Option<&'static str> {
    if d.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if d.starts_with(b"\xff\xd8\xff") {
        Some("jpg")
    } else if d.starts_with(b"GIF87a") || d.starts_with(b"GIF89a") {
        Some("gif")
    } else if d.len() >= 12 && &d[..4] == b"RIFF" && &d[8..12] == b"WEBP" {
        Some("webp")
    } else if d.starts_with(b"BM") {
        Some("bmp")
    } else if d.starts_with(b"\0\0\x01\0") {
        Some("ico")
    } else if d.starts_with(b"II*\0") || d.starts_with(b"MM\0*") {
        Some("tiff")
    } else {
        None
    }
}

fn mime(ext: &str) -> &'static str {
    match ext {
        "png" => "image/png",
        "jpg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        _ => "image/tiff",
    }
}

fn dir(app: &App, kind: Kind, id: i64) -> std::path::PathBuf {
    app.cfg
        .data_dir
        .join("avatars")
        .join(kind.name())
        .join(id.to_string())
}

/// Reads the `avatar` field, checks it, stores it and records it; returns the new URL.
async fn store(app: &App, kind: Kind, id: i64, mut mp: Multipart) -> ApiResult<Value> {
    let mut data = Vec::new();
    while let Some(mut field) = mp
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?
    {
        if field.name() != Some("avatar") {
            continue;
        }
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|e| ApiError::bad_request(e.to_string()))?
        {
            data.extend_from_slice(&chunk);
            if data.len() as u64 > MAX_SIZE {
                crate::params::drain_field(field, crate::params::drain_cap(MAX_SIZE)).await;
                return Err(ApiError::too_large(
                    "Avatar is too big (should be at most 200 KB)",
                ));
            }
        }
        break;
    }
    if data.is_empty() {
        return Err(ApiError::param("avatar is missing"));
    }
    let ext = sniff(&data).ok_or_else(|| {
        ApiError::bad_request("Avatar must be a PNG, JPEG, GIF, WebP, BMP, ICO or TIFF image")
    })?;
    let file = format!("{}.{ext}", &crate::crypto::sha256_hex(&data)[..16]);
    let d = dir(app, kind, id);
    tokio::fs::create_dir_all(&d).await?;
    tokio::fs::write(d.join(&file), &data).await?;
    set(app, kind, id, Some(&file)).await?;
    Ok(url(app, kind, id, Some(&file)))
}

/// Records the avatar (or none) and deletes the other files of that owner.
async fn set(app: &App, kind: Kind, id: i64, file: Option<&str>) -> ApiResult<()> {
    sqlx::query(sqlx::AssertSqlSafe(&*format!(
        "UPDATE {} SET avatar = ? WHERE id = ?",
        kind.table()
    )))
    .bind(file)
    .bind(id)
    .execute(&app.db)
    .await?;
    if let Ok(mut rd) = tokio::fs::read_dir(dir(app, kind, id)).await {
        while let Ok(Some(e)) = rd.next_entry().await {
            if Some(e.file_name().to_string_lossy().as_ref()) != file {
                let _ = tokio::fs::remove_file(e.path()).await;
            }
        }
    }
    Ok(())
}

async fn upload_user(
    State(app): State<AppState>,
    auth: Auth,
    mp: Multipart,
) -> ApiResult<Json<Value>> {
    let u = auth.user()?;
    Ok(Json(
        json!({"avatar_url": store(&app, Kind::User, u.id, mp).await?}),
    ))
}

async fn remove_user(State(app): State<AppState>, auth: Auth) -> ApiResult<Response> {
    let u = auth.user()?;
    set(&app, Kind::User, u.id, None).await?;
    Ok(crate::api::no_content())
}

async fn upload_project(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    mp: Multipart,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    Ok(Json(
        json!({"avatar_url": store(&app, Kind::Project, ctx.id(), mp).await?}),
    ))
}

async fn remove_project(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    set(&app, Kind::Project, ctx.id(), None).await?;
    Ok(crate::api::no_content())
}

/// GitLab's `GET /projects/:id/avatar`: the image itself.
async fn project_avatar(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    let Some(file) = ctx.project.avatar.clone() else {
        return Err(ApiError::not_found("Avatar"));
    };
    serve(
        &app,
        Kind::Project,
        ctx.id(),
        &file,
        ctx.project.visibility != "public",
    )
    .await
}

async fn serve_user(
    State(app): State<AppState>,
    Path((id, file)): Path<(i64, String)>,
) -> ApiResult<Response> {
    // Public, as on GitLab: avatars show next to public content.
    serve(&app, Kind::User, id, &file, false).await
}

async fn serve_project(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, file)): Path<(i64, String)>,
) -> ApiResult<Response> {
    // Only to those who can see the project.
    let ctx = perm::project_ctx(&app, &auth, &id.to_string()).await?;
    serve(
        &app,
        Kind::Project,
        ctx.id(),
        &file,
        ctx.project.visibility != "public",
    )
    .await
}

async fn serve(app: &App, kind: Kind, id: i64, file: &str, private: bool) -> ApiResult<Response> {
    let ext = file
        .rsplit_once('.')
        .filter(|(stem, ext)| {
            stem.len() == 16
                && stem.chars().all(|c| c.is_ascii_hexdigit())
                && matches!(
                    *ext,
                    "png" | "jpg" | "gif" | "webp" | "bmp" | "ico" | "tiff"
                )
        })
        .map(|(_, ext)| ext)
        .ok_or_else(|| ApiError::not_found("Avatar"))?;
    let data = tokio::fs::read(dir(app, kind, id).join(file))
        .await
        .map_err(|_| ApiError::not_found("Avatar"))?;
    let mut r = Body::from(data).into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime(ext)));
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    // The name is a content hash, so a given URL never changes.
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if private {
            "private, max-age=31536000, immutable"
        } else {
            "public, max-age=31536000, immutable"
        }),
    );
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffing() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nrest"), Some("png"));
        assert_eq!(sniff(b"\xff\xd8\xff\xe0"), Some("jpg"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(sniff(b"<svg xmlns=\"http://www.w3.org/2000/svg\">"), None);
        assert_eq!(sniff(b"<html>"), None);
    }
}
