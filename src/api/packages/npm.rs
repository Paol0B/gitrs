//! npm registry (E6.4): publish, packument, tarballs and dist-tags, at project level and at
//! instance level (`/packages/npm/@scope/name`), where the scope is the root namespace that holds
//! the project with the package.

use std::collections::{BTreeMap, HashMap};

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use futures_util::StreamExt;
use serde_json::value::RawValue;
use serde_json::{Value, json};
use sha2::{Digest, Sha512};

use super::{MAX_MANIFEST, Upload, bad, client_ctx, require_publish, save, serve};
use crate::auth::{Auth, Via};
use crate::error::{ApiError, ApiResult};
use crate::perm::ProjectCtx;
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    let mut r = Router::new();
    for base in ["/api/v4/projects/{id}/packages/npm", "/api/v4/packages/npm"] {
        r = r
            .route(&format!("{base}/{{name}}"), get(packument).put(publish))
            .route(&format!("{base}/{{name}}/-/{{file}}"), get(tarball))
            .route(&format!("{base}/-/package/{{name}}/dist-tags"), get(tags))
            .route(
                &format!("{base}/-/package/{{name}}/dist-tags/{{tag}}"),
                put(set_tag).delete(delete_tag),
            );
    }
    r
}

/// npm's rules for new package names: lowercase URL-safe characters, optional `@scope/`.
fn valid_name(n: &str) -> bool {
    let part = |s: &str| {
        !s.is_empty()
            && !s.starts_with('.')
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-._~".contains(&b))
    };
    n.len() <= 214
        && match n.strip_prefix('@') {
            Some(s) => s
                .split_once('/')
                .is_some_and(|(scope, pkg)| part(scope) && part(pkg)),
            None => part(n),
        }
}

fn valid_version(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 255
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-.+".contains(&b))
}

/// The projects of the scope's root namespace that have the package, the one that published it first
/// (and so owns the name) first.
async fn publishers(db: impl sqlx::SqliteExecutor<'_>, name: &str) -> ApiResult<Vec<i64>> {
    let root = name
        .strip_prefix('@')
        .and_then(|s| s.split_once('/'))
        .map(|(s, _)| s)
        .unwrap_or("");
    Ok(sqlx::query_scalar(
        "SELECT k.project_id FROM packages k JOIN projects p ON p.id = k.project_id JOIN namespaces n ON n.id = p.namespace_id \
         JOIN namespaces r ON r.parent_id IS NULL AND r.full_path = ? AND instr(n.traversal, '/' || r.id || '/') = 1 \
         WHERE k.package_type = 'npm' AND k.name = ? GROUP BY k.project_id ORDER BY MIN(k.id)",
    )
    .bind(root)
    .bind(name)
    .fetch_all(db)
    .await?)
}

/// At instance level `@root/name` means one package: no project of the root namespace may put its
/// own in place of another's. Checked before the upload, to refuse it early, and again in the
/// transaction that stores it.
pub(super) async fn check_owner(
    db: impl sqlx::SqliteExecutor<'_>,
    project: &crate::models::Project,
    name: &str,
) -> ApiResult<()> {
    if in_scope(project, name)
        && let Some(owner) = publishers(db, name).await?.first()
        && *owner != project.id
    {
        return Err(ApiError::conflict(format!(
            "{name} is already published by another project of this namespace"
        )));
    }
    Ok(())
}

/// The project of a request: `:id`, or at instance level the owner of the package's name.
async fn resolve(app: &App, auth: &Auth, p: &HashMap<String, String>) -> ApiResult<ProjectCtx> {
    if let Some(id) = p.get("id") {
        return client_ctx(app, auth, id).await;
    }
    for id in publishers(&app.db, &p["name"]).await? {
        if let Ok(c) = super::ctx(app, auth, &id.to_string()).await {
            return Ok(c);
        }
    }
    if !app.cfg.packages_enabled {
        return Err(ApiError::not_found("Package"));
    }
    Err(if matches!(auth.via, Via::Anonymous) {
        ApiError::unauthorized()
    } else {
        ApiError::not_found("Package")
    })
}

/// Where tarballs are served: under the prefix the packument was asked for, so that npm sends the
/// token configured for it.
fn tarball_url(app: &App, p: &HashMap<String, String>, name: &str, file: &str) -> String {
    let base = match p.get("id") {
        Some(id) => format!("/api/v4/projects/{}/packages/npm", id.replace('/', "%2F")),
        None => "/api/v4/packages/npm".into(),
    };
    app.url(&format!("{base}/{}/-/{file}", name.replacen('/', "%2f", 1)))
}

async fn dist_tags(app: &App, project_id: i64, name: &str) -> ApiResult<Value> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT t.tag, k.version FROM package_tags t JOIN packages k ON k.id = t.package_id WHERE t.project_id = ? AND t.package_type = 'npm' AND t.name = ? ORDER BY t.tag",
    )
    .bind(project_id)
    .bind(name)
    .fetch_all(&app.db)
    .await?;
    Ok(Value::Object(
        rows.into_iter().map(|(t, v)| (t, json!(v))).collect(),
    ))
}

/// A stored version manifest with its tarball URL. Only the members of the manifest and of `dist`
/// are told apart: their values are copied as text, whatever they hold.
fn with_tarball(meta: &str, url: &str) -> Option<String> {
    let mut m: BTreeMap<String, &RawValue> = serde_json::from_str(meta).ok()?;
    let mut dist: BTreeMap<String, &RawValue> = m
        .get("dist")
        .and_then(|d| serde_json::from_str(d.get()).ok())
        .unwrap_or_default();
    let url = serde_json::value::to_raw_value(url).ok()?;
    dist.insert("tarball".into(), &url);
    let dist = serde_json::value::to_raw_value(&dist).ok()?;
    m.insert("dist".into(), &dist);
    serde_json::to_string(&m).ok()
}

/// `GET …/npm/:name`: the packument, the stored version manifests with tarball URLs here. Read and
/// sent one version at a time: anyone who sees the project may ask for it.
async fn packument(
    State(app): State<AppState>,
    auth: Auth,
    Path(p): Path<HashMap<String, String>>,
) -> ApiResult<Response> {
    let ctx = resolve(&app, &auth, &p).await?;
    let name = p["name"].clone();
    // A version whose file a Maintainer deleted cannot be installed: left out.
    let versions: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT * FROM (SELECT k.id, k.version, (SELECT file_name FROM package_files f WHERE f.package_id = k.id ORDER BY f.id DESC LIMIT 1) AS file \
         FROM packages k WHERE k.project_id = ? AND k.package_type = 'npm' AND k.name = ?) WHERE file IS NOT NULL ORDER BY id",
    )
    .bind(ctx.id())
    .bind(&name)
    .fetch_all(&app.db)
    .await?;
    if versions.is_empty() {
        return Err(ApiError::not_found("Package"));
    }
    let head = format!(r#"{{"name":{},"versions":{{"#, json!(name));
    let tail = format!(
        r#"}},"dist-tags":{}}}"#,
        dist_tags(&app, ctx.id(), &name).await?
    );
    let parts = futures_util::stream::iter(versions.into_iter().enumerate()).then(
        move |(n, (id, version, file))| {
            let (app, url) = (app.clone(), tarball_url(&app, &p, &name, &file));
            async move {
                let meta: Option<String> =
                    sqlx::query_scalar("SELECT metadata FROM packages WHERE id = ?")
                        .bind(id)
                        .fetch_optional(&app.db)
                        .await
                        .map_err(std::io::Error::other)?;
                let manifest = with_tarball(meta.as_deref().unwrap_or("{}"), &url)
                    .unwrap_or_else(|| json!({"dist": {"tarball": url}}).to_string());
                let comma = if n == 0 { "" } else { "," };
                Ok::<_, std::io::Error>(format!("{comma}{}:{manifest}", json!(version)))
            }
        },
    );
    let one = |s: String| futures_util::stream::once(async move { Ok(s) });
    Ok((
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        Body::from_stream(one(head).chain(parts).chain(one(tail))),
    )
        .into_response())
}

/// `GET …/npm/:name/-/:file`.
async fn tarball(
    State(app): State<AppState>,
    auth: Auth,
    Path(p): Path<HashMap<String, String>>,
) -> ApiResult<Response> {
    let ctx = resolve(&app, &auth, &p).await?;
    let fid: i64 = sqlx::query_scalar(
        "SELECT f.id FROM package_files f JOIN packages k ON k.id = f.package_id WHERE k.project_id = ? AND k.package_type = 'npm' AND k.name = ? AND f.file_name = ? ORDER BY f.id DESC LIMIT 1",
    )
    .bind(ctx.id())
    .bind(&p["name"])
    .bind(&p["file"])
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found("Package file"))?;
    serve(&app, ctx.id(), fid, &p["file"]).await
}

/// `PUT P/packages/npm/:name` (Developer): `npm publish`'s document, one version with its
/// tarball in `_attachments`, decoded to disk as it streams. A published version is final (409).
async fn publish(
    State(app): State<AppState>,
    auth: Auth,
    Path(p): Path<HashMap<String, String>>,
    body: Body,
) -> ApiResult<Response> {
    let Some(id) = p.get("id") else {
        return Err(ApiError::not_found("Project"));
    };
    let name = &p["name"];
    let ctx = client_ctx(&app, &auth, id).await?;
    require_publish(&app, &ctx).await?;
    if !valid_name(name) {
        return Err(ApiError::bad_request("invalid package name"));
    }
    check_owner(&app.db, &ctx.project, name).await?;
    let mut split = Splitter::default();
    let mut sha512 = Sha512::new();
    let mut up = Upload::new(&app).await?;
    up.read(body.into_data_stream().map(|r| {
        let data = split.feed(&r.map_err(bad)?)?;
        sha512.update(&data);
        Ok(Bytes::from(data))
    }))
    .await?;
    let doc = split.finish()?;
    if doc["name"].as_str() != Some(name.as_str()) {
        return Err(ApiError::bad_request(
            "the package name does not match the URL",
        ));
    }
    let Some((version, manifest)) = doc["versions"]
        .as_object()
        .filter(|v| v.len() == 1)
        .and_then(|v| v.iter().next())
    else {
        return Err(ApiError::bad_request("exactly one version is required"));
    };
    if !valid_version(version)
        || !manifest.is_object()
        || !(manifest["dist"].is_object() || manifest["dist"].is_null())
    {
        return Err(ApiError::bad_request("invalid version"));
    }
    if let Some(length) = doc["_attachments"]
        .as_object()
        .and_then(|a| a.values().next())
        .and_then(|a| a["length"].as_u64())
        && length != up.size
    {
        return Err(ApiError::bad_request(
            "the attachment length does not match",
        ));
    }
    let integrity = format!("sha512-{}", STANDARD.encode(sha512.finalize()));
    let shasum = up.sha1();
    let mut manifest = manifest.clone();
    let dist = &mut manifest["dist"];
    if dist["integrity"]
        .as_str()
        .is_some_and(|i| i.starts_with("sha512-") && i != integrity)
        || (dist["shasum"].is_string() && dist["shasum"].as_str() != shasum.as_deref())
    {
        return Err(ApiError::bad_request(
            "the tarball does not match its integrity",
        ));
    }
    dist["integrity"] = json!(integrity);
    dist["shasum"] = json!(shasum);
    if manifest.to_string().len() > MAX_MANIFEST {
        return Err(ApiError::too_large("The package manifest is too large"));
    }
    let file = format!("{}-{version}.tgz", name.rsplit('/').next().unwrap_or(name));
    let (package_id, _) = save(&app, &ctx, "npm", name, version, &manifest, &file, up).await?;
    for (tag, v) in doc["dist-tags"].as_object().into_iter().flatten() {
        if v.as_str() == Some(version) {
            tag_version(&app, ctx.id(), name, tag, package_id).await?;
        }
    }
    Ok(Json(json!({"ok": true})).into_response())
}

/// Is the package scoped to the project's root namespace (`@root/name`)?
fn in_scope(p: &crate::models::Project, name: &str) -> bool {
    let path = p.full_path();
    let root = path.split('/').next().unwrap_or_default();
    name.strip_prefix('@')
        .and_then(|s| s.split_once('/'))
        .is_some_and(|(scope, _)| scope.eq_ignore_ascii_case(root))
}

/// A package of the project that another project of `root` has too, where instance-level installs
/// could take one for the other (see `publish`).
pub(in crate::api) async fn name_clash(
    app: &App,
    project_id: i64,
    root: &str,
) -> ApiResult<Option<String>> {
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT name FROM packages WHERE project_id = ? AND package_type = 'npm' AND instr(lower(name), '@' || lower(?) || '/') = 1",
    )
    .bind(project_id)
    .bind(root)
    .fetch_all(&app.db)
    .await?;
    for name in names {
        if publishers(&app.db, &name)
            .await?
            .iter()
            .any(|p| *p != project_id)
        {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

async fn tag_version(
    app: &App,
    project_id: i64,
    name: &str,
    tag: &str,
    package_id: i64,
) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO package_tags (project_id, package_type, name, tag, package_id) VALUES (?, 'npm', ?, ?, ?) \
         ON CONFLICT (project_id, package_type, name, tag) DO UPDATE SET package_id = excluded.package_id",
    )
    .bind(project_id)
    .bind(name)
    .bind(tag)
    .bind(package_id)
    .execute(&app.db)
    .await?;
    Ok(())
}

/// `GET …/npm/-/package/:name/dist-tags`.
async fn tags(
    State(app): State<AppState>,
    auth: Auth,
    Path(p): Path<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve(&app, &auth, &p).await?;
    Ok(Json(dist_tags(&app, ctx.id(), &p["name"]).await?))
}

/// `PUT …/dist-tags/:tag` (Developer), body: the version as a JSON string.
async fn set_tag(
    State(app): State<AppState>,
    auth: Auth,
    Path(p): Path<HashMap<String, String>>,
    body: Body,
) -> ApiResult<Response> {
    let ctx = resolve(&app, &auth, &p).await?;
    require_publish(&app, &ctx).await?;
    let raw = axum::body::to_bytes(body, 1024).await.map_err(bad)?;
    let version = serde_json::from_slice::<String>(&raw)
        .unwrap_or_else(|_| String::from_utf8_lossy(&raw).trim().to_string());
    let pkg = super::package_id(&app, ctx.id(), "npm", &p["name"], &version)
        .await?
        .ok_or_else(|| ApiError::not_found("Package"))?;
    tag_version(&app, ctx.id(), &p["name"], &p["tag"], pkg).await?;
    Ok(super::super::no_content())
}

/// `DELETE …/dist-tags/:tag` (Developer).
async fn delete_tag(
    State(app): State<AppState>,
    auth: Auth,
    Path(p): Path<HashMap<String, String>>,
) -> ApiResult<Response> {
    let ctx = resolve(&app, &auth, &p).await?;
    require_publish(&app, &ctx).await?;
    let r = sqlx::query("DELETE FROM package_tags WHERE project_id = ? AND package_type = 'npm' AND name = ? AND tag = ?")
        .bind(ctx.id())
        .bind(&p["name"])
        .bind(&p["tag"])
        .execute(&app.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(ApiError::not_found("Tag"));
    }
    Ok(super::super::no_content())
}

/// Splits an `npm publish` body as it streams: the base64 `_attachments.<file>.data` string is
/// decoded and handed out, the rest of the JSON is kept (with `"data": ""`) for serde_json.
#[derive(Default)]
struct Splitter {
    json: Vec<u8>,
    /// Open containers: objects with the name of the member being read, arrays as None.
    stack: Vec<Option<Vec<u8>>>,
    /// The next string in the innermost object is a member name.
    want_key: bool,
    string: Option<Str>,
    escaped: bool,
    b64: Vec<u8>,
    attachments: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Str {
    Key,
    Value,
    Data,
}

/// The JSON besides the tarball (manifest, readme).
const MAX_JSON: usize = 8 << 20;
/// Nesting serde_json accepts.
const MAX_DEPTH: usize = 128;

impl Splitter {
    fn keep(&mut self, c: u8) -> ApiResult<()> {
        if self.json.len() >= MAX_JSON {
            return Err(ApiError::too_large("The package metadata is too large"));
        }
        self.json.push(c);
        Ok(())
    }

    fn feed(&mut self, chunk: &[u8]) -> ApiResult<Vec<u8>> {
        let mut out = vec![];
        let mut i = 0;
        while i < chunk.len() {
            let c = chunk[i];
            i += 1;
            match self.string {
                Some(Str::Data) if self.escaped => {
                    // JSON may escape '/'; no other escape belongs in base64.
                    if c != b'/' {
                        return Err(ApiError::bad_request("invalid attachment data"));
                    }
                    self.escaped = false;
                    self.b64.push(c);
                    self.decode(&mut out, false)?;
                }
                Some(Str::Data) => match c {
                    b'\\' => self.escaped = true,
                    b'"' => {
                        self.string = None;
                        self.json.extend_from_slice(b"\"\"");
                        self.decode(&mut out, true)?;
                        self.attachments += 1;
                    }
                    _ => {
                        let end = chunk[i..]
                            .iter()
                            .position(|&b| b == b'"' || b == b'\\')
                            .map_or(chunk.len(), |n| i + n);
                        self.b64.push(c);
                        self.b64.extend_from_slice(&chunk[i..end]);
                        i = end;
                        self.decode(&mut out, false)?;
                    }
                },
                Some(kind) => {
                    self.keep(c)?;
                    if self.escaped {
                        self.escaped = false;
                    } else if c == b'\\' {
                        self.escaped = true;
                    } else if c == b'"' {
                        self.string = None;
                        self.want_key &= kind != Str::Key;
                    } else if kind == Str::Key
                        && let Some(Some(k)) = self.stack.last_mut()
                        && k.len() < 64
                    {
                        k.push(c);
                    }
                }
                None => {
                    if matches!(c, b'{' | b'[') && self.stack.len() >= MAX_DEPTH {
                        return Err(ApiError::bad_request("invalid JSON body"));
                    }
                    match c {
                        b'"' if self.want_key => {
                            if let Some(Some(k)) = self.stack.last_mut() {
                                k.clear();
                            }
                            self.string = Some(Str::Key);
                        }
                        b'"' if matches!(self.stack.as_slice(), [Some(root), Some(_), Some(key)] if root == b"_attachments" && key == b"data") =>
                        {
                            self.string = Some(Str::Data);
                            continue;
                        }
                        b'"' => self.string = Some(Str::Value),
                        b'{' => {
                            self.stack.push(Some(vec![]));
                            self.want_key = true;
                        }
                        b'[' => {
                            self.stack.push(None);
                            self.want_key = false;
                        }
                        b'}' | b']' => {
                            self.stack.pop();
                            self.want_key = false;
                        }
                        b',' => self.want_key = matches!(self.stack.last(), Some(Some(_))),
                        _ => {}
                    }
                    self.keep(c)?;
                }
            }
        }
        Ok(out)
    }

    /// Decodes the complete base64 quadruplets read so far, in batches (all of them at the end).
    fn decode(&mut self, out: &mut Vec<u8>, end: bool) -> ApiResult<()> {
        let n = if end {
            self.b64.len()
        } else {
            self.b64.len() / 4 * 4
        };
        if n == 0 || (!end && n < 1 << 16) {
            return Ok(());
        }
        STANDARD
            .decode_vec(&self.b64[..n], out)
            .map_err(|_| ApiError::bad_request("invalid attachment data"))?;
        self.b64.drain(..n);
        Ok(())
    }

    fn finish(self) -> ApiResult<Value> {
        if self.string.is_some() || !self.stack.is_empty() {
            return Err(ApiError::bad_request("invalid JSON body"));
        }
        if self.attachments != 1 {
            return Err(ApiError::bad_request("exactly one attachment is required"));
        }
        serde_json::from_slice(&self.json).map_err(|_| ApiError::bad_request("invalid JSON body"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitter_decodes_the_attachment_across_any_chunking() {
        let tarball: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let b64 = STANDARD.encode(&tarball).replace('/', "\\/");
        let body = format!(
            r#"{{"_id":"@a/b","name":"@a/b","versions":{{"1.0.0":{{"name":"@a/b","data":"keep \"me\"","dist":{{}}}}}},"list":["data",{{"x":"y"}}],"_attachments":{{"@a/b-1.0.0.tgz":{{"content_type":"application/octet-stream","data":"{b64}","length":{}}}}}}}"#,
            tarball.len()
        );
        for size in [1, 3, 4096, body.len()] {
            let mut s = Splitter::default();
            let mut got = vec![];
            for c in body.as_bytes().chunks(size) {
                got.extend(s.feed(c).unwrap());
            }
            assert_eq!(got, tarball, "chunks of {size}");
            let doc = s.finish().unwrap();
            assert_eq!(doc["versions"]["1.0.0"]["data"], "keep \"me\"");
            assert_eq!(doc["_attachments"]["@a/b-1.0.0.tgz"]["data"], "");
            assert_eq!(doc["list"][0], "data");
        }
        let mut s = Splitter::default();
        s.feed(br#"{"name":"x","_attachments":{}}"#).unwrap();
        assert!(s.finish().is_err(), "no attachment");
        // The limits hold inside strings and for nesting too.
        let mut s = Splitter::default();
        s.feed(br#"{"readme":""#).unwrap();
        let chunk = vec![b'a'; 1 << 20];
        assert!((0..9).any(|_| s.feed(&chunk).is_err()));
        assert!(s.json.len() <= MAX_JSON);
        assert!(Splitter::default().feed(&vec![b'['; 1000]).is_err());
        // Escaped data is handed out like any other.
        let mut s = Splitter::default();
        s.feed(br#"{"_attachments":{"x":{"data":""#).unwrap();
        let got = s.feed(&br"\/".repeat(1 << 20)).unwrap();
        assert!(got.len() > 700_000 && s.b64.len() < 1 << 17);
    }

    #[test]
    fn names() {
        assert!(valid_name("@scope/pkg.js") && valid_name("left-pad"));
        assert!(
            !valid_name("@scope")
                && !valid_name("Upper")
                && !valid_name("@a/b/c")
                && !valid_name(".x")
        );
    }
}
