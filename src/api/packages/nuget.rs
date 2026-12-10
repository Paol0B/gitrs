//! NuGet v3 (E6.4): service index, push, registration metadata, flat container download and
//! search. Ids are case-insensitive and versions normalized and lowercased, as the protocol wants.

use std::collections::{BTreeMap, HashMap};

use axum::extract::{Multipart, Path, Query, State};
use axum::response::Response;
use axum::routing::{get, put};
use axum::{Json, Router};
use futures_util::StreamExt;
use quick_xml::events::Event;
use serde_json::{Value, json};

use super::{Upload, bad, client_ctx, require_publish, save, serve};
use crate::auth::Auth;
use crate::error::{ApiError, ApiResult};
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v4/projects/{id}/packages/nuget/index.json",
            get(index),
        )
        .route("/api/v4/projects/{id}/packages/nuget", put(push))
        .route("/api/v4/projects/{id}/packages/nuget/", put(push))
        .route("/api/v4/projects/{id}/packages/nuget/query", get(search))
        .route(
            "/api/v4/projects/{id}/packages/nuget/metadata/{name}/{file}",
            get(metadata),
        )
        .route(
            "/api/v4/projects/{id}/packages/nuget/download/{name}/index.json",
            get(versions),
        )
        .route(
            "/api/v4/projects/{id}/packages/nuget/download/{name}/{version}/{file}",
            get(download),
        )
}

fn base(app: &App, id: &str) -> String {
    app.url(&format!(
        "/api/v4/projects/{}/packages/nuget",
        id.replace('/', "%2F")
    ))
}

/// NuGet's normalized version, lowercased: `1.0` → `1.0.0`, `1.0.0.0` → `1.0.0`,
/// `01.2.3-Beta+git` → `1.2.3-beta`.
fn normalize(v: &str) -> Option<String> {
    let v = v.trim().split('+').next()?;
    let (nums, pre) = v.split_once('-').map_or((v, None), |(n, p)| (n, Some(p)));
    let mut parts: Vec<u64> = nums
        .split('.')
        .map(|x| x.parse().ok())
        .collect::<Option<_>>()?;
    if parts.len() > 4 {
        return None;
    }
    while parts.len() < 3 {
        parts.push(0);
    }
    if parts.len() == 4 && parts[3] == 0 {
        parts.pop();
    }
    let mut s = parts
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(".");
    if let Some(p) = pre {
        if p.is_empty()
            || !p
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        {
            return None;
        }
        s = format!("{s}-{p}");
    }
    Some(s.to_lowercase())
}

/// Sort key of a normalized version (a prerelease sorts before its release).
fn version_key(v: &str) -> (Vec<u64>, bool, String) {
    let (n, p) = v.split_once('-').map_or((v, None), |(n, p)| (n, Some(p)));
    (
        n.split('.').filter_map(|x| x.parse().ok()).collect(),
        p.is_none(),
        p.unwrap_or("").to_string(),
    )
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 100
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// `GET P/packages/nuget/index.json`: the service index.
async fn index(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    client_ctx(&app, &auth, &id).await?;
    let b = base(&app, &id);
    let r = |path: &str, kind: &str| json!({"@id": format!("{b}{path}"), "@type": kind});
    Ok(Json(json!({"version": "3.0.0", "resources": [
        r("/query", "SearchQueryService"),
        r("/query", "SearchQueryService/3.0.0-beta"),
        r("/query", "SearchQueryService/3.0.0-rc"),
        r("/metadata", "RegistrationsBaseUrl"),
        r("/metadata", "RegistrationsBaseUrl/3.0.0-beta"),
        r("/metadata", "RegistrationsBaseUrl/3.0.0-rc"),
        r("/download", "PackageBaseAddress/3.0.0"),
        r("", "PackagePublish/2.0.0"),
    ]})))
}

/// `PUT P/packages/nuget/` (Developer): multipart, the `.nupkg` in the `package` field.
async fn push(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    mut mp: Multipart,
) -> ApiResult<Response> {
    let ctx = client_ctx(&app, &auth, &id).await?;
    require_publish(&app, &ctx).await?;
    let mut up = None;
    while let Some(field) = mp.next_field().await.map_err(bad)? {
        if field.name() == Some("package") {
            let mut u = Upload::new(&app).await?;
            u.read(field.map(|r| r.map_err(bad))).await?;
            up = Some(u);
            break;
        }
    }
    let up = up.ok_or_else(|| ApiError::param("package is missing"))?;
    let path = up.tmp.clone();
    let meta = tokio::task::spawn_blocking(move || read_nuspec(&path))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::bad_request)?;
    let name = meta["id"]
        .as_str()
        .filter(|n| valid_id(n))
        .ok_or_else(|| ApiError::bad_request("invalid package id"))?;
    let version = meta["version"]
        .as_str()
        .and_then(normalize)
        .ok_or_else(|| ApiError::bad_request("invalid package version"))?;
    let file = format!("{}.{version}.nupkg", name.to_lowercase());
    save(&app, &ctx, "nuget", name, &version, &meta, &file, up).await?;
    Ok(super::super::created(json!({"message": "201 Created"})))
}

/// The `.nuspec` of a `.nupkg` (a zip archive), parsed.
fn read_nuspec(path: &std::path::Path) -> Result<Value, String> {
    use std::io::Read;
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut z =
        zip::ZipArchive::new(f).map_err(|_| "the package is not a valid .nupkg".to_string())?;
    for i in 0..z.len() {
        let e = z.by_index(i).map_err(|e| e.to_string())?;
        let name = e.name().map_err(|e| e.to_string())?.to_ascii_lowercase();
        if !name.contains('/') && name.ends_with(".nuspec") {
            let mut xml = vec![];
            e.take(1 << 20)
                .read_to_end(&mut xml)
                .map_err(|e| e.to_string())?;
            return parse_nuspec(&xml);
        }
    }
    Err("the package has no .nuspec".into())
}

/// The nuspec metadata the protocol serves, with `dependencyGroups` as registration wants them.
fn parse_nuspec(xml: &[u8]) -> Result<Value, String> {
    const FIELDS: &[&str] = &[
        "id",
        "version",
        "title",
        "authors",
        "description",
        "summary",
        "tags",
        "projectUrl",
        "licenseUrl",
        "iconUrl",
    ];
    let mut r = quick_xml::Reader::from_reader(xml);
    let mut buf = vec![];
    let mut path: Vec<String> = vec![];
    let mut text = String::new();
    let mut meta = serde_json::Map::new();
    let mut groups: Vec<Value> = vec![];
    let mut flat: Vec<Value> = vec![];
    let attr = |e: &quick_xml::events::BytesStart, k: &str| -> Option<String> {
        e.attributes()
            .flatten()
            .find(|a| a.key.as_ref() == k)
            .and_then(|a| {
                a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                    .ok()
                    .map(|v| v.to_string())
            })
    };
    loop {
        let ev = r
            .read_event_into(&mut buf)
            .map_err(|e| format!("invalid .nuspec: {e}"))?;
        match &ev {
            Event::Start(e) | Event::Empty(e) => {
                let tag = e.local_name().as_ref().to_string();
                let parent = path.last().map(String::as_str);
                if tag == "group" && parent == Some("dependencies") {
                    groups.push(json!({"@type": "PackageDependencyGroup", "targetFramework": attr(e, "targetFramework"), "dependencies": []}));
                } else if tag == "dependency" {
                    let dep = json!({"@type": "PackageDependency", "id": attr(e, "id"), "range": attr(e, "version")});
                    match (parent, groups.last_mut()) {
                        (Some("group"), Some(g)) => {
                            g["dependencies"].as_array_mut().expect("array").push(dep)
                        }
                        (Some("dependencies"), _) => flat.push(dep),
                        _ => {}
                    }
                }
                if matches!(ev, Event::Start(_)) {
                    path.push(tag);
                    text.clear();
                }
            }
            Event::Text(t) => text.push_str(t),
            Event::CData(t) => text.push_str(t),
            Event::GeneralRef(e) => text.push_str(
                &quick_xml::escape::unescape(&format!("&{};", &**e))
                    .map_err(|e| format!("invalid .nuspec: {e}"))?,
            ),
            Event::End(_) => {
                if path.len() == 3 && path[1] == "metadata" && FIELDS.contains(&path[2].as_str()) {
                    meta.insert(path[2].clone(), json!(text.trim()));
                }
                path.pop();
                text.clear();
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    if !flat.is_empty() {
        groups.push(json!({"@type": "PackageDependencyGroup", "dependencies": flat}));
    }
    meta.insert("dependencyGroups".into(), json!(groups));
    Ok(Value::Object(meta))
}

/// The versions of a package: (normalized version, nuspec metadata, published), in version order.
async fn versions_of(
    app: &App,
    project_id: i64,
    name: &str,
) -> ApiResult<Vec<(String, Value, String)>> {
    let rows: Vec<(String, String, String)> =
        sqlx::query_as("SELECT version, metadata, created_at FROM packages WHERE project_id = ? AND package_type = 'nuget' AND name = ? COLLATE NOCASE")
            .bind(project_id)
            .bind(name)
            .fetch_all(&app.db)
            .await?;
    let mut v: Vec<_> = rows
        .into_iter()
        .map(|(v, m, t)| (v, serde_json::from_str(&m).unwrap_or_default(), t))
        .collect();
    v.sort_by_key(|(v, _, _)| version_key(v));
    Ok(v)
}

/// A registration leaf: the version's catalog entry and where its package is.
fn leaf(b: &str, version: &str, m: &Value, published: &str) -> Value {
    let id = m["id"].as_str().unwrap_or("");
    let lid = id.to_lowercase();
    let url = format!("{b}/metadata/{lid}/{version}.json");
    let content = format!("{b}/download/{lid}/{version}/{lid}.{version}.nupkg");
    let s = |k: &str| json!(m[k].as_str().unwrap_or(""));
    json!({"@id": url, "packageContent": content, "catalogEntry": {
        "@id": url, "id": id, "version": version, "authors": s("authors"), "description": s("description"), "summary": s("summary"),
        "title": s("title"), "tags": s("tags"), "projectUrl": s("projectUrl"), "licenseUrl": s("licenseUrl"), "iconUrl": s("iconUrl"),
        "dependencyGroups": m["dependencyGroups"], "packageContent": content, "published": published, "listed": true,
    }})
}

/// `GET …/nuget/metadata/:name/index.json` (registration index, every version inline) and
/// `…/metadata/:name/:version.json` (one leaf).
async fn metadata(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, name, file)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = client_ctx(&app, &auth, &id).await?;
    let b = base(&app, &id);
    let stem = file
        .strip_suffix(".json")
        .ok_or_else(|| ApiError::not_found("Package"))?;
    let rows = versions_of(&app, ctx.id(), &name).await?;
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
        return Err(ApiError::not_found("Package"));
    };
    if stem == "index" {
        let items: Vec<Value> = rows.iter().map(|(v, m, t)| leaf(&b, v, m, t)).collect();
        return Ok(Json(json!({"count": 1, "items": [{
            "@id": format!("{b}/metadata/{}/index.json", name.to_lowercase()),
            "count": items.len(), "lower": first.0, "upper": last.0, "items": items,
        }]})));
    }
    let v = normalize(stem).ok_or_else(|| ApiError::not_found("Package"))?;
    let (v, m, t) = rows
        .iter()
        .find(|r| r.0 == v)
        .ok_or_else(|| ApiError::not_found("Package"))?;
    Ok(Json(leaf(&b, v, m, t)))
}

/// `GET …/nuget/download/:name/index.json`: the flat container's version list.
async fn versions(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = client_ctx(&app, &auth, &id).await?;
    let rows = versions_of(&app, ctx.id(), &name).await?;
    if rows.is_empty() {
        return Err(ApiError::not_found("Package"));
    }
    Ok(Json(
        json!({"versions": rows.into_iter().map(|r| r.0).collect::<Vec<_>>()}),
    ))
}

/// `GET …/nuget/download/:name/:version/:name.:version.nupkg`.
async fn download(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, name, version, file)): Path<(String, String, String, String)>,
) -> ApiResult<Response> {
    let ctx = client_ctx(&app, &auth, &id).await?;
    let version = normalize(&version).ok_or_else(|| ApiError::not_found("Package"))?;
    if !file.ends_with(".nupkg") {
        return Err(ApiError::not_found("Package file"));
    }
    let pkg = super::package_id(&app, ctx.id(), "nuget", &name, &version)
        .await?
        .ok_or_else(|| ApiError::not_found("Package"))?;
    let (fid, file_name) = super::latest_file(&app, pkg, None).await?;
    serve(&app, ctx.id(), fid, &file_name).await
}

/// `GET …/nuget/query?q=&skip=&take=&prerelease=`.
async fn search(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let ctx = client_ctx(&app, &auth, &id).await?;
    let b = base(&app, &id);
    let num = |k: &str, d: usize| q.get(k).and_then(|s| s.parse().ok()).unwrap_or(d);
    let prerelease = q.get("prerelease").is_some_and(|v| v == "true");
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT name, version, metadata, created_at FROM packages WHERE project_id = ? AND package_type = 'nuget' AND name LIKE ? ESCAPE '\\'",
    )
    .bind(ctx.id())
    .bind(crate::db::like_pattern(q.get("q").map_or("", |s| s.trim())))
    .fetch_all(&app.db)
    .await?;
    let mut found: BTreeMap<String, Vec<(String, Value, String)>> = BTreeMap::new();
    for (name, v, m, t) in rows {
        if prerelease || !v.contains('-') {
            found.entry(name.to_lowercase()).or_default().push((
                v,
                serde_json::from_str(&m).unwrap_or_default(),
                t,
            ));
        }
    }
    let total = found.len();
    let data: Vec<Value> = found
        .into_iter()
        .skip(num("skip", 0))
        .take(num("take", 20).min(100))
        .map(|(lid, mut vs)| {
            vs.sort_by_key(|(v, _, _)| version_key(v));
            let (latest, m, _) = vs.last().expect("one version");
            let s = |k: &str| json!(m[k].as_str().unwrap_or(""));
            json!({
                "@type": "Package", "id": m["id"], "version": latest, "title": s("title"), "description": s("description"),
                "summary": s("summary"), "authors": s("authors"), "tags": s("tags"), "iconUrl": s("iconUrl"), "projectUrl": s("projectUrl"),
                "licenseUrl": s("licenseUrl"), "registration": format!("{b}/metadata/{lid}/index.json"), "totalDownloads": 0, "verified": false,
                "versions": vs.iter().map(|(v, _, _)| json!({"@id": format!("{b}/metadata/{lid}/{v}.json"), "version": v, "downloads": 0})).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(Json(json!({"totalHits": total, "data": data})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_normalize() {
        assert_eq!(normalize("1.0").as_deref(), Some("1.0.0"));
        assert_eq!(normalize("1.0.0.0").as_deref(), Some("1.0.0"));
        assert_eq!(normalize("1.2.3.4").as_deref(), Some("1.2.3.4"));
        assert_eq!(
            normalize("01.2.3-Beta.1+git.abc").as_deref(),
            Some("1.2.3-beta.1")
        );
        assert!(
            normalize("x").is_none()
                && normalize("1.2.3-").is_none()
                && normalize("1.2.3.4.5").is_none()
        );
        let mut v = vec!["1.10.0", "1.2.0", "1.2.0-rc"];
        v.sort_by_key(|v| version_key(v));
        assert_eq!(v, ["1.2.0-rc", "1.2.0", "1.10.0"]);
    }

    #[test]
    fn nuspec_fields_and_dependencies() {
        let xml = br#"<?xml version="1.0"?><package xmlns="http://schemas.microsoft.com/packaging/2013/05/nuspec.xsd"><metadata>
            <id>My.Pkg</id><version>1.0</version><authors>A &amp; B</authors><description><![CDATA[Desc]]></description>
            <dependencies><group targetFramework="net8.0"><dependency id="Dep" version="[1.0, )" /></group></dependencies>
            </metadata></package>"#;
        let m = parse_nuspec(xml).unwrap();
        assert_eq!(
            (
                m["id"].as_str(),
                m["version"].as_str(),
                m["authors"].as_str(),
                m["description"].as_str()
            ),
            (Some("My.Pkg"), Some("1.0"), Some("A & B"), Some("Desc"))
        );
        assert_eq!(m["dependencyGroups"][0]["targetFramework"], "net8.0");
        assert_eq!(
            m["dependencyGroups"][0]["dependencies"][0]["range"],
            "[1.0, )"
        );
    }
}
