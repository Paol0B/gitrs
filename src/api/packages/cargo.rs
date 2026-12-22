//! Cargo sparse registry (E6.4): `config.json`, index files, download, publish, yank. The index
//! root is `P/packages/cargo/`, so cargo asks for `…/cargo/3/s/syn`; the same files are also served
//! under `…/cargo/index/`. Each version's index line is kept in `packages.metadata`; yanked
//! versions have status `hidden`.

use std::collections::HashMap;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, put};
use axum::{Json, Router};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

use super::{Upload, bad, client_ctx, require_publish, save, serve};
use crate::auth::Auth;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    const C: &str = "/api/v4/projects/{id}/packages/cargo";
    Router::new()
        .route(&format!("{C}/config.json"), get(config))
        .route(&format!("{C}/{{a}}/{{name}}"), get(index))
        .route(&format!("{C}/{{a}}/{{b}}/{{name}}"), get(index))
        .route(&format!("{C}/index/{{a}}/{{name}}"), get(index))
        .route(&format!("{C}/index/{{a}}/{{b}}/{{name}}"), get(index))
        .route(&format!("{C}/api/v1/crates/new"), put(publish))
        .route(
            &format!("{C}/api/v1/crates/{{name}}/{{version}}/download"),
            get(download),
        )
        .route(
            &format!("{C}/api/v1/crates/{{name}}/{{version}}/yank"),
            delete(yank),
        )
        .route(
            &format!("{C}/api/v1/crates/{{name}}/{{version}}/unyank"),
            put(unyank),
        )
}

fn valid_name(n: &str) -> bool {
    n.len() <= 64
        && n.starts_with(|c: char| c.is_ascii_alphabetic())
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn valid_version(v: &str) -> bool {
    v.len() <= 64
        && v.starts_with(|c: char| c.is_ascii_digit())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
}

/// The directory of a crate's index file (name lowercase and valid, hence ASCII).
fn prefix(n: &str) -> String {
    match n.len() {
        1 => "1".into(),
        2 => "2".into(),
        3 => format!("3/{}", &n[..1]),
        _ => format!("{}/{}", &n[..2], &n[2..4]),
    }
}

/// Cargo shows `errors[].detail` of failed API calls.
fn cargo_error(e: ApiError) -> Response {
    let detail = e.body["message"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| e.body.to_string());
    (e.status, Json(json!({"errors": [{"detail": detail}]}))).into_response()
}

/// `GET P/packages/cargo/config.json`.
async fn config(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    client_ctx(&app, &auth, &id).await?;
    let api = app.url(&format!(
        "/api/v4/projects/{}/packages/cargo",
        id.replace('/', "%2F")
    ));
    Ok(Json(
        json!({"dl": format!("{api}/api/v1/crates"), "api": api, "auth-required": true}),
    ))
}

/// `GET P/packages/cargo/<prefix>/<name>`: one index line per version, oldest first.
async fn index(
    State(app): State<AppState>,
    auth: Auth,
    Path(p): Path<HashMap<String, String>>,
) -> ApiResult<Response> {
    let ctx = client_ctx(&app, &auth, &p["id"]).await?;
    let name = p["name"].to_ascii_lowercase();
    let dir = match p.get("b") {
        Some(b) => format!("{}/{b}", p["a"]),
        None => p["a"].clone(),
    };
    if !valid_name(&name) || prefix(&name) != dir {
        return Err(ApiError::not_found("Package"));
    }
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT metadata, status FROM packages WHERE project_id = ? AND package_type = 'cargo' AND name = ? COLLATE NOCASE ORDER BY id")
        .bind(ctx.id())
        .bind(&name)
        .fetch_all(&app.db)
        .await?;
    if rows.is_empty() {
        return Err(ApiError::not_found("Package"));
    }
    let mut body = String::new();
    for (meta, status) in rows {
        let mut line: Value = serde_json::from_str(&meta).unwrap_or_default();
        line["yanked"] = json!(status == "hidden");
        body.push_str(&line.to_string());
        body.push('\n');
    }
    Ok(([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], body).into_response())
}

/// The index line of a version, from the metadata `cargo publish` sends (registry web API).
fn index_line(meta: &Value, cksum: &str) -> Value {
    let or = |v: &Value, d: Value| if v.is_null() { d } else { v.clone() };
    let deps: Vec<Value> = meta["deps"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| {
            // A renamed dependency: `name` is the name in Cargo.toml, `package` the crate.
            let (name, package) = match d["explicit_name_in_toml"].as_str() {
                Some(alias) => (json!(alias), d["name"].clone()),
                None => (d["name"].clone(), Value::Null),
            };
            json!({
                "name": name, "req": d["version_req"], "features": or(&d["features"], json!([])), "optional": or(&d["optional"], json!(false)),
                "default_features": or(&d["default_features"], json!(true)), "target": d["target"], "kind": or(&d["kind"], json!("normal")),
                "registry": d["registry"], "package": package,
            })
        })
        .collect();
    // shortcut: `dep:`/`?` features stay in `features` (cargo >= 1.60 reads them there); split into `features2` + `v: 2` if older cargo matters.
    json!({
        "name": meta["name"], "vers": meta["vers"], "deps": deps, "cksum": cksum, "features": or(&meta["features"], json!({})),
        "yanked": false, "links": meta["links"], "rust_version": meta["rust_version"],
    })
}

/// `PUT P/packages/cargo/api/v1/crates/new` (Developer): u32 LE metadata length, metadata JSON,
/// u32 LE crate length, the `.crate`, which streams to disk.
async fn publish(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    async {
        let ctx = client_ctx(&app, &auth, &id).await?;
        require_publish(&app, &ctx).await?;
        let mut r = tokio_util::io::StreamReader::new(
            body.into_data_stream()
                .map(|c| c.map_err(std::io::Error::other)),
        );
        let n = r.read_u32_le().await.map_err(bad)?;
        if n > 8 << 20 {
            return Err(ApiError::too_large("The crate metadata is too large"));
        }
        let mut meta = vec![0; n as usize];
        r.read_exact(&mut meta).await.map_err(bad)?;
        let meta: Value = serde_json::from_slice(&meta)
            .map_err(|_| ApiError::bad_request("invalid crate metadata"))?;
        let (Some(name), Some(vers)) = (
            meta["name"].as_str().filter(|n| valid_name(n)),
            meta["vers"].as_str().filter(|v| valid_version(v)),
        ) else {
            return Err(ApiError::bad_request("invalid crate name or version"));
        };
        if super::package_id(&app, ctx.id(), "cargo", name, vers)
            .await?
            .is_some()
        {
            return Err(ApiError::conflict(format!(
                "crate version `{name}@{vers}` is already uploaded"
            )));
        }
        let len = r.read_u32_le().await.map_err(bad)? as u64;
        let mut up = Upload::new(&app).await?;
        up.read(tokio_util::io::ReaderStream::new((&mut r).take(len)).map(|c| c.map_err(bad)))
            .await?;
        if up.size != len {
            return Err(ApiError::bad_request("the crate is truncated"));
        }
        let line = index_line(&meta, &up.sha256());
        // Kept and sent with every request for the crate's index.
        if line.to_string().len() > super::MAX_MANIFEST {
            return Err(ApiError::too_large("The crate metadata is too large"));
        }
        save(
            &app,
            &ctx,
            "cargo",
            name,
            vers,
            &line,
            &format!("{name}-{vers}.crate"),
            up,
        )
        .await?;
        Ok(
            Json(
                json!({"warnings": {"invalid_categories": [], "invalid_badges": [], "other": []}}),
            )
            .into_response(),
        )
    }
    .await
    .unwrap_or_else(cargo_error)
}

/// `GET P/packages/cargo/api/v1/crates/:name/:version/download`.
async fn download(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, name, version)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let ctx = client_ctx(&app, &auth, &id).await?;
    let pkg = super::package_id(&app, ctx.id(), "cargo", &name, &version)
        .await?
        .ok_or_else(|| ApiError::not_found("Package"))?;
    let (fid, file) = super::latest_file(&app, pkg, None).await?;
    serve(&app, ctx.id(), fid, &file).await
}

async fn set_yanked(
    app: &AppState,
    auth: &Auth,
    id: &str,
    name: &str,
    version: &str,
    yanked: bool,
) -> Response {
    async {
        let ctx = client_ctx(app, auth, id).await?;
        require_publish(app, &ctx).await?;
        let r = sqlx::query("UPDATE packages SET status = ?, updated_at = ? WHERE project_id = ? AND package_type = 'cargo' AND name = ? COLLATE NOCASE AND version = ?")
            .bind(if yanked { "hidden" } else { "default" })
            .bind(crate::db::now())
            .bind(ctx.id())
            .bind(name)
            .bind(version)
            .execute(&app.db)
            .await?;
        if r.rows_affected() == 0 {
            return Err(ApiError::not_found("Package"));
        }
        Ok(Json(json!({"ok": true})).into_response())
    }
    .await
    .unwrap_or_else(cargo_error)
}

/// `DELETE P/packages/cargo/api/v1/crates/:name/:version/yank` (Developer).
async fn yank(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, name, version)): Path<(String, String, String)>,
) -> Response {
    set_yanked(&app, &auth, &id, &name, &version, true).await
}

/// `PUT P/packages/cargo/api/v1/crates/:name/:version/unyank` (Developer).
async fn unyank(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, name, version)): Path<(String, String, String)>,
) -> Response {
    set_yanked(&app, &auth, &id, &name, &version, false).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_paths_and_lines() {
        assert_eq!(
            [prefix("a"), prefix("ab"), prefix("abc"), prefix("serde")],
            ["1", "2", "3/a", "se/rd"]
        );
        assert!(
            valid_name("my-crate_2")
                && !valid_name("2x")
                && !valid_name("é")
                && !valid_name(&"a".repeat(65))
        );
        let meta = json!({"name": "foo", "vers": "0.1.0", "features": {"x": ["dep:rand"]}, "deps": [
            {"name": "rand", "version_req": "^0.8", "features": [], "optional": true, "default_features": true, "target": null, "kind": "normal", "registry": null, "explicit_name_in_toml": "rnd"},
            {"name": "serde", "version_req": "^1", "features": ["derive"], "optional": false, "default_features": false, "target": "cfg(unix)", "kind": "dev", "registry": "https://github.com/rust-lang/crates.io-index"}
        ]});
        let l = index_line(&meta, "abc");
        assert_eq!(
            l["deps"][0],
            json!({"name": "rnd", "req": "^0.8", "features": [], "optional": true, "default_features": true, "target": null, "kind": "normal", "registry": null, "package": "rand"})
        );
        assert_eq!(
            l["deps"][1]["registry"],
            "https://github.com/rust-lang/crates.io-index"
        );
        assert_eq!(
            (
                l["cksum"].as_str(),
                l["yanked"].as_bool(),
                l["vers"].as_str()
            ),
            (Some("abc"), Some(false), Some("0.1.0"))
        );
        assert_eq!(l["features"]["x"][0], "dep:rand");
    }
}
