//! Package registry tests (E6.4) against an in-process instance, with the headers real clients send.

use std::io::Write;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

use crate::api::tests::{Env, call, env, ok, project};
use crate::crypto;
use crate::models::{REPORTER, User};

async fn pat(e: &Env, u: &User, scopes: &str) -> String {
    let t = crypto::new_token("glpat-");
    sqlx::query("INSERT INTO personal_access_tokens (user_id, name, token_hash, scopes, created_at) VALUES (?, 't', ?, ?, ?)")
        .bind(u.id)
        .bind(crypto::hash_token(&t))
        .bind(scopes)
        .bind(crate::db::now())
        .execute(&e.app.db)
        .await
        .unwrap();
    t
}

/// One raw request: `auth` is a full header (`authorization: Basic …`, `x-nuget-apikey: …`).
async fn raw(
    e: &Env,
    method: Method,
    uri: &str,
    auth: Option<(&str, String)>,
    ctype: &str,
    body: Vec<u8>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", ctype);
    if let Some((k, v)) = auth {
        req = req.header(k, v);
    }
    let r = crate::server::router(e.app.clone())
        .oneshot(req.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let (s, h) = (r.status(), r.headers().clone());
    (
        s,
        h,
        axum::body::to_bytes(r.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
}

fn basic(user: &str, token: &str) -> Option<(&'static str, String)> {
    Some((
        "authorization",
        format!("Basic {}", STANDARD.encode(format!("{user}:{token}"))),
    ))
}

fn sha1(b: &[u8]) -> String {
    let mut h = gix::hash::hasher(gix::hash::Kind::Sha1);
    h.update(b);
    h.try_finalize().unwrap().to_string()
}

async fn member(e: &Env, pid: i64, u: &User, level: i64) {
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/members"),
        json!({"user_id": u.id, "access_level": level}),
    )
    .await;
}

#[tokio::test]
async fn generic_put_get_overwrite_and_permissions() {
    let mut e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    member(&e, pid, &e.bob, REPORTER).await;
    let (alice, bob) = (
        pat(&e, &e.alice, r#"["api"]"#).await,
        pat(&e, &e.bob, r#"["read_api"]"#).await,
    );
    let url = format!("/api/v4/projects/{pid}/packages/generic/tool/1.0.0/tool.bin");
    let (s, _, b) = raw(
        &e,
        Method::PUT,
        &url,
        Some(("private-token", alice.clone())),
        "application/octet-stream",
        b"one".to_vec(),
    )
    .await;
    assert_eq!(
        (s, serde_json::from_slice::<Value>(&b).unwrap()),
        (StatusCode::CREATED, json!({"message": "201 Created"}))
    );
    // A Reporter reads (Basic auth, `read_api`) but cannot publish; anonymous callers get a Basic challenge.
    let (s, _, b) = raw(&e, Method::GET, &url, basic("bob", &bob), "", vec![]).await;
    assert_eq!((s, b.as_slice()), (StatusCode::OK, &b"one"[..]));
    let (s, _, _) = raw(&e, Method::PUT, &url, basic("bob", &bob), "", b"x".to_vec()).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "read_api cannot write");
    let bob_api = pat(&e, &e.bob, r#"["api"]"#).await;
    let (s, _, _) = raw(
        &e,
        Method::PUT,
        &url,
        Some(("authorization", format!("Bearer {bob_api}"))),
        "",
        b"x".to_vec(),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "Reporters cannot publish");
    let (s, h, _) = raw(&e, Method::GET, &url, None, "", vec![]).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert!(
        h.get_all("www-authenticate")
            .iter()
            .any(|v| v.to_str().unwrap().starts_with("Basic"))
    );
    // Re-uploading a generic file adds a file; the latest wins.
    let (s, _, b) = raw(
        &e,
        Method::PUT,
        &format!("{url}?select=package_file&status=default"),
        Some(("private-token", alice.clone())),
        "",
        b"two".to_vec(),
    )
    .await;
    let f: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(
        (s, f["file_name"].as_str(), f["size"].as_i64()),
        (StatusCode::OK, Some("tool.bin"), Some(3))
    );
    assert_eq!(f["file_sha256"], hex::encode(Sha256::digest(b"two")));
    assert_eq!(f["file_sha1"], sha1(b"two"));
    let (_, _, b) = raw(
        &e,
        Method::GET,
        &url,
        Some(("private-token", alice.clone())),
        "",
        vec![],
    )
    .await;
    assert_eq!(b, b"two");
    let (s, _, _) = raw(
        &e,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/packages/generic/tool/1.0.0/..%2Fx"),
        Some(("private-token", alice.clone())),
        "",
        b"x".to_vec(),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // The packages API.
    let list = ok(
        &e.app,
        &e.bob,
        Method::GET,
        &format!("/api/v4/projects/{pid}/packages?package_type=generic"),
        Value::Null,
    )
    .await;
    assert_eq!(
        (
            list[0]["name"].as_str(),
            list[0]["version"].as_str(),
            list.as_array().unwrap().len()
        ),
        (Some("tool"), Some("1.0.0"), 1)
    );
    let pkg = list[0]["id"].as_i64().unwrap();
    let files = ok(
        &e.app,
        &e.bob,
        Method::GET,
        &format!("/api/v4/projects/{pid}/packages/{pkg}/package_files"),
        Value::Null,
    )
    .await;
    assert_eq!(files.as_array().unwrap().len(), 2);
    let r = call(
        &e.app,
        &e.bob,
        Method::DELETE,
        &format!("/api/v4/projects/{pid}/packages/{pkg}"),
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "deleting needs Maintainer");
    let fid = files[1]["id"].as_i64().unwrap();
    let r = call(
        &e.app,
        &e.alice,
        Method::DELETE,
        &format!("/api/v4/projects/{pid}/packages/{pkg}/package_files/{fid}"),
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert!(
        !e.app
            .cfg
            .data_dir
            .join(format!("packages/{pid}/{fid}"))
            .exists()
    );
    let (_, _, b) = raw(
        &e,
        Method::GET,
        &url,
        Some(("private-token", alice.clone())),
        "",
        vec![],
    )
    .await;
    assert_eq!(b, b"one", "the previous upload again");
    let r = call(
        &e.app,
        &e.alice,
        Method::DELETE,
        &format!("/api/v4/projects/{pid}/packages/{pkg}"),
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(
        std::fs::read_dir(e.app.cfg.data_dir.join(format!("packages/{pid}")))
            .unwrap()
            .count(),
        0
    );
    // Size limit and the registry switch.
    Arc::get_mut(&mut e.app).unwrap().cfg.max_package_size = 4;
    let (s, _, _) = raw(
        &e,
        Method::PUT,
        &url,
        Some(("private-token", alice.clone())),
        "",
        b"12345".to_vec(),
    )
    .await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        std::fs::read_dir(e.app.cfg.data_dir.join("packages/tmp"))
            .unwrap()
            .count(),
        0,
        "no temporary file left"
    );
    Arc::get_mut(&mut e.app).unwrap().cfg.packages_enabled = false;
    let (s, _, _) = raw(
        &e,
        Method::GET,
        &url,
        Some(("private-token", alice.clone())),
        "",
        vec![],
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::GET,
            &format!("/api/v4/projects/{pid}/packages"),
            Value::Null
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
}

fn npm_body(name: &str, version: &str, tarball: &[u8]) -> Vec<u8> {
    let file = format!("{name}-{version}.tgz");
    json!({
        "_id": name, "name": name, "dist-tags": {"latest": version},
        "versions": {version: {"name": name, "version": version, "dist": {"shasum": sha1(tarball), "tarball": "http://x/y.tgz"}}},
        "_attachments": {file: {"content_type": "application/octet-stream", "data": STANDARD.encode(tarball), "length": tarball.len()}},
    })
    .to_string()
    .into_bytes()
}

#[tokio::test]
async fn npm_publish_packument_tarball_tags_and_instance_level() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    member(&e, pid, &e.bob, REPORTER).await;
    let (alice, bob) = (
        pat(&e, &e.alice, r#"["api"]"#).await,
        pat(&e, &e.bob, r#"["api"]"#).await,
    );
    let bearer = |t: &str| Some(("authorization", format!("Bearer {t}")));
    let pkg = "@alice/lib";
    let base = format!("/api/v4/projects/{pid}/packages/npm");
    let put = format!("{base}/@alice%2flib");
    let tgz = b"tarball bytes".to_vec();
    let (s, _, _) = raw(
        &e,
        Method::PUT,
        &put,
        bearer(&bob),
        "application/json",
        npm_body(pkg, "1.0.0", &tgz),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "Reporters cannot publish");
    let (s, _, b) = raw(
        &e,
        Method::PUT,
        &put,
        bearer(&alice),
        "application/json",
        npm_body(pkg, "1.0.0", &tgz),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
    let (s, _, _) = raw(
        &e,
        Method::PUT,
        &put,
        bearer(&alice),
        "application/json",
        npm_body(pkg, "1.0.0", b"other"),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "a version is never overwritten");
    let mut tampered = npm_body(pkg, "1.0.1", &tgz);
    let at = tampered.windows(6).position(|w| w == b"shasum").unwrap() + 9;
    tampered[at] = if tampered[at] == b'0' { b'1' } else { b'0' };
    let (s, _, _) = raw(
        &e,
        Method::PUT,
        &put,
        bearer(&alice),
        "application/json",
        tampered,
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "the checksum is verified");
    raw(
        &e,
        Method::PUT,
        &put,
        bearer(&alice),
        "application/json",
        npm_body(pkg, "1.1.0", b"v1.1"),
    )
    .await;
    // The packument, readable by the Reporter.
    let (s, _, b) = raw(&e, Method::GET, &put, bearer(&bob), "", vec![]).await;
    let doc: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(
        (s, doc["dist-tags"]["latest"].as_str()),
        (StatusCode::OK, Some("1.1.0"))
    );
    let dist = &doc["versions"]["1.0.0"]["dist"];
    let tarball = format!(
        "https://git.example.test/api/v4/projects/{pid}/packages/npm/@alice%2flib/-/lib-1.0.0.tgz"
    );
    assert_eq!(dist["tarball"], tarball.as_str());
    assert_eq!(dist["shasum"], sha1(&tgz));
    assert_eq!(
        dist["integrity"],
        format!("sha512-{}", STANDARD.encode(sha2::Sha512::digest(&tgz)))
    );
    let (s, _, b) = raw(
        &e,
        Method::GET,
        tarball.trim_start_matches("https://git.example.test"),
        bearer(&bob),
        "",
        vec![],
    )
    .await;
    assert_eq!((s, b), (StatusCode::OK, tgz.clone()));
    // dist-tags.
    let tags = format!("{base}/-/package/@alice%2flib/dist-tags");
    let (s, _, _) = raw(
        &e,
        Method::PUT,
        &format!("{tags}/stable"),
        bearer(&alice),
        "application/json",
        b"\"1.0.0\"".to_vec(),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, _, b) = raw(&e, Method::GET, &tags, bearer(&bob), "", vec![]).await;
    assert_eq!(
        serde_json::from_slice::<Value>(&b).unwrap(),
        json!({"latest": "1.1.0", "stable": "1.0.0"})
    );
    let (s, _, _) = raw(
        &e,
        Method::DELETE,
        &format!("{tags}/stable"),
        bearer(&alice),
        "",
        vec![],
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    // Instance level: the scope is the root namespace; tarballs stay under the instance prefix.
    let (s, _, b) = raw(
        &e,
        Method::GET,
        "/api/v4/packages/npm/@alice%2flib",
        bearer(&bob),
        "",
        vec![],
    )
    .await;
    let doc: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(s, StatusCode::OK);
    let t = doc["versions"]["1.1.0"]["dist"]["tarball"]
        .as_str()
        .unwrap()
        .trim_start_matches("https://git.example.test")
        .to_string();
    assert_eq!(t, "/api/v4/packages/npm/@alice%2flib/-/lib-1.1.0.tgz");
    let (s, _, b) = raw(&e, Method::GET, &t, bearer(&bob), "", vec![]).await;
    assert_eq!((s, b.as_slice()), (StatusCode::OK, &b"v1.1"[..]));
    assert_eq!(
        raw(
            &e,
            Method::GET,
            "/api/v4/packages/npm/@alice%2flib",
            None,
            "",
            vec![]
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        raw(
            &e,
            Method::GET,
            "/api/v4/packages/npm/@bob%2flib",
            bearer(&bob),
            "",
            vec![]
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let list = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/packages?package_type=npm&order_by=version&sort=desc"),
        Value::Null,
    )
    .await;
    assert_eq!(list[0]["version"], "1.1.0");
    assert_eq!(list[0]["tags"][0]["name"], "latest");
    // A version whose file was deleted leaves the packument; the others stay installable.
    let files = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!(
            "/api/v4/projects/{pid}/packages/{}/package_files",
            list[1]["id"]
        ),
        Value::Null,
    )
    .await;
    let r = call(
        &e.app,
        &e.alice,
        Method::DELETE,
        &format!(
            "/api/v4/projects/{pid}/packages/{}/package_files/{}",
            list[1]["id"], files[0]["id"]
        ),
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let (s, _, b) = raw(&e, Method::GET, &put, bearer(&bob), "", vec![]).await;
    let doc: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(
        (
            s,
            doc["versions"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>()
        ),
        (StatusCode::OK, vec!["1.1.0"])
    );
}

/// `cargo publish`'s body.
fn crate_body(name: &str, vers: &str, krate: &[u8]) -> Vec<u8> {
    let meta =
        json!({"name": name, "vers": vers, "deps": [], "features": {}, "links": null}).to_string();
    let mut b = (meta.len() as u32).to_le_bytes().to_vec();
    b.extend(meta.as_bytes());
    b.extend((krate.len() as u32).to_le_bytes());
    b.extend(krate);
    b
}

#[tokio::test]
async fn cargo_publish_index_download_yank() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    member(&e, pid, &e.bob, REPORTER).await;
    let (alice, bob) = (
        pat(&e, &e.alice, r#"["api"]"#).await,
        pat(&e, &e.bob, r#"["read_api"]"#).await,
    );
    // Cargo sends the bare token.
    let tok = |t: &str| Some(("authorization", t.to_string()));
    let c = format!("/api/v4/projects/{pid}/packages/cargo");
    let (s, _, _) = raw(
        &e,
        Method::GET,
        &format!("{c}/config.json"),
        None,
        "",
        vec![],
    )
    .await;
    assert_eq!(
        s,
        StatusCode::UNAUTHORIZED,
        "cargo retries with the token after a 401"
    );
    let (_, _, b) = raw(
        &e,
        Method::GET,
        &format!("{c}/config.json"),
        tok(&bob),
        "",
        vec![],
    )
    .await;
    let cfg: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(
        cfg["dl"],
        format!("https://git.example.test{c}/api/v1/crates")
    );
    assert_eq!(cfg["auth-required"], true);
    let new = format!("{c}/api/v1/crates/new");
    let (s, _, b) = raw(
        &e,
        Method::PUT,
        &new,
        tok(&alice),
        "",
        crate_body("My_Crate", "0.1.0", b"crate"),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
    let (s, _, b) = raw(
        &e,
        Method::PUT,
        &new,
        tok(&alice),
        "",
        crate_body("my_crate", "0.1.0", b"other"),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "names are case-insensitive");
    assert!(
        serde_json::from_slice::<Value>(&b).unwrap()["errors"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("already uploaded")
    );
    assert_eq!(
        raw(
            &e,
            Method::PUT,
            &new,
            tok(&bob),
            "",
            crate_body("my_crate", "0.2.0", b"x")
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (s, _, b) = raw(
        &e,
        Method::GET,
        &format!("{c}/my/_c/my_crate"),
        tok(&bob),
        "",
        vec![],
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let line: Value = serde_json::from_slice(&b).unwrap();
    let cksum = hex::encode(Sha256::digest(b"crate"));
    assert_eq!(
        line,
        json!({"name": "My_Crate", "vers": "0.1.0", "deps": [], "cksum": cksum, "features": {}, "yanked": false, "links": null, "rust_version": null})
    );
    assert_eq!(
        raw(
            &e,
            Method::GET,
            &format!("{c}/index/my/_c/my_crate"),
            tok(&bob),
            "",
            vec![]
        )
        .await
        .2,
        b
    );
    assert_eq!(
        raw(
            &e,
            Method::GET,
            &format!("{c}/my/xx/my_crate"),
            tok(&bob),
            "",
            vec![]
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        raw(
            &e,
            Method::GET,
            &format!("{c}/ot/he/other"),
            tok(&bob),
            "",
            vec![]
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let (s, _, b) = raw(
        &e,
        Method::GET,
        &format!("{c}/api/v1/crates/my_crate/0.1.0/download"),
        tok(&bob),
        "",
        vec![],
    )
    .await;
    assert_eq!((s, b.as_slice()), (StatusCode::OK, &b"crate"[..]));
    assert_eq!(
        raw(
            &e,
            Method::DELETE,
            &format!("{c}/api/v1/crates/my_crate/0.1.0/yank"),
            tok(&alice),
            "",
            vec![]
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, _, b) = raw(
        &e,
        Method::GET,
        &format!("{c}/my/_c/my_crate"),
        tok(&bob),
        "",
        vec![],
    )
    .await;
    assert_eq!(serde_json::from_slice::<Value>(&b).unwrap()["yanked"], true);
    assert_eq!(
        ok(
            &e.app,
            &e.alice,
            Method::GET,
            &format!("/api/v4/projects/{pid}/packages"),
            Value::Null
        )
        .await,
        json!([]),
        "yanked crates are hidden"
    );
    assert_eq!(
        raw(
            &e,
            Method::PUT,
            &format!("{c}/api/v1/crates/my_crate/0.1.0/unyank"),
            tok(&alice),
            "",
            vec![]
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, _, b) = raw(
        &e,
        Method::GET,
        &format!("{c}/my/_c/my_crate"),
        tok(&bob),
        "",
        vec![],
    )
    .await;
    assert_eq!(
        serde_json::from_slice::<Value>(&b).unwrap()["yanked"],
        false
    );
}

fn nupkg(id: &str, version: &str) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    z.start_file(
        format!("{id}.nuspec"),
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    write!(
        z,
        r#"<?xml version="1.0"?><package xmlns="http://schemas.microsoft.com/packaging/2013/05/nuspec.xsd"><metadata><id>{id}</id><version>{version}</version><authors>alice</authors><description>d</description></metadata></package>"#
    )
    .unwrap();
    z.finish().unwrap().into_inner()
}

fn multipart(file: &[u8]) -> Vec<u8> {
    let mut b = b"--XX\r\nContent-Disposition: form-data; name=\"package\"; filename=\"package.nupkg\"\r\nContent-Type: application/octet-stream\r\n\r\n".to_vec();
    b.extend(file);
    b.extend(b"\r\n--XX--\r\n");
    b
}

#[tokio::test]
async fn nuget_push_registration_download_search() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    member(&e, pid, &e.bob, REPORTER).await;
    let (alice, bob) = (
        pat(&e, &e.alice, r#"["api"]"#).await,
        pat(&e, &e.bob, r#"["api"]"#).await,
    );
    let n = format!("/api/v4/projects/{pid}/packages/nuget");
    let (s, _, b) = raw(
        &e,
        Method::GET,
        &format!("{n}/index.json"),
        basic("bob", &bob),
        "",
        vec![],
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let index: Value = serde_json::from_slice(&b).unwrap();
    assert!(
        index["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["@type"] == "PackagePublish/2.0.0"
                && r["@id"] == format!("https://git.example.test{n}"))
    );
    let ctype = "multipart/form-data; boundary=XX";
    let key = |t: &str| Some(("x-nuget-apikey", t.to_string()));
    let (s, _, _) = raw(
        &e,
        Method::PUT,
        &format!("{n}/"),
        key(&bob),
        ctype,
        multipart(&nupkg("My.Pkg", "1.0")),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, b) = raw(
        &e,
        Method::PUT,
        &format!("{n}/"),
        key(&alice),
        ctype,
        multipart(&nupkg("My.Pkg", "1.0")),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{}", String::from_utf8_lossy(&b));
    let (s, _, _) = raw(
        &e,
        Method::PUT,
        &n,
        key(&alice),
        ctype,
        multipart(&nupkg("my.pkg", "1.0.0")),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "same id and normalized version");
    raw(
        &e,
        Method::PUT,
        &n,
        key(&alice),
        ctype,
        multipart(&nupkg("My.Pkg", "1.1.0-Beta")),
    )
    .await;
    assert_eq!(
        raw(
            &e,
            Method::PUT,
            &n,
            key(&alice),
            ctype,
            multipart(b"not a zip")
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (_, _, b) = raw(
        &e,
        Method::GET,
        &format!("{n}/download/my.pkg/index.json"),
        basic("bob", &bob),
        "",
        vec![],
    )
    .await;
    assert_eq!(
        serde_json::from_slice::<Value>(&b).unwrap(),
        json!({"versions": ["1.0.0", "1.1.0-beta"]})
    );
    let (s, _, b) = raw(
        &e,
        Method::GET,
        &format!("{n}/download/my.pkg/1.0.0/my.pkg.1.0.0.nupkg"),
        basic("bob", &bob),
        "",
        vec![],
    )
    .await;
    assert_eq!((s, b), (StatusCode::OK, nupkg("My.Pkg", "1.0")));
    let (_, _, b) = raw(
        &e,
        Method::GET,
        &format!("{n}/metadata/My.Pkg/index.json"),
        basic("bob", &bob),
        "",
        vec![],
    )
    .await;
    let reg: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(
        (
            reg["items"][0]["lower"].as_str(),
            reg["items"][0]["upper"].as_str()
        ),
        (Some("1.0.0"), Some("1.1.0-beta"))
    );
    let leaf = &reg["items"][0]["items"][0];
    assert_eq!(
        leaf["packageContent"],
        format!("https://git.example.test{n}/download/my.pkg/1.0.0/my.pkg.1.0.0.nupkg")
    );
    assert_eq!(
        (
            leaf["catalogEntry"]["id"].as_str(),
            leaf["catalogEntry"]["authors"].as_str()
        ),
        (Some("My.Pkg"), Some("alice"))
    );
    let (s, _, b) = raw(
        &e,
        Method::GET,
        &format!("{n}/metadata/my.pkg/1.1.0-beta.json"),
        basic("bob", &bob),
        "",
        vec![],
    )
    .await;
    assert_eq!(
        (
            s,
            serde_json::from_slice::<Value>(&b).unwrap()["catalogEntry"]["version"].as_str()
        ),
        (StatusCode::OK, Some("1.1.0-beta"))
    );
    let (_, _, b) = raw(
        &e,
        Method::GET,
        &format!("{n}/query?q=pkg"),
        basic("bob", &bob),
        "",
        vec![],
    )
    .await;
    let found: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(
        (
            found["totalHits"].as_i64(),
            found["data"][0]["version"].as_str()
        ),
        (Some(1), Some("1.0.0"))
    );
    let (_, _, b) = raw(
        &e,
        Method::GET,
        &format!("{n}/query?q=pkg&prerelease=true"),
        basic("bob", &bob),
        "",
        vec![],
    )
    .await;
    assert_eq!(
        serde_json::from_slice::<Value>(&b).unwrap()["data"][0]["versions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn public_projects_and_job_tokens() {
    let e = env().await;
    let pid = project(&e, &e.alice, "public", false).await;
    let alice = pat(&e, &e.alice, r#"["api"]"#).await;
    let url = format!("/api/v4/projects/{pid}/packages/generic/p/1/f");
    raw(
        &e,
        Method::PUT,
        &url,
        Some(("private-token", alice)),
        "",
        b"x".to_vec(),
    )
    .await;
    let (s, _, b) = raw(&e, Method::GET, &url, None, "", vec![]).await;
    assert_eq!(
        (s, b.as_slice()),
        (StatusCode::OK, &b"x"[..]),
        "anyone reads public packages"
    );
    assert_eq!(
        raw(&e, Method::PUT, &url, None, "", b"y".to_vec()).await.0,
        StatusCode::UNAUTHORIZED
    );
    // A running job publishes with its user's role, via `JOB-TOKEN` or Basic `gitlab-ci-token`.
    let job_token = crypto::new_token("glcbt-");
    let other = project(&e, &e.alice, "private", false).await;
    let now = crate::db::now();
    let pipeline: i64 = sqlx::query_scalar(
        "INSERT INTO pipelines (project_id, iid, ref, sha, source, status, user_id, created_at, updated_at) VALUES (?, 1, 'main', 'x', 'push', 'running', ?, ?, ?) RETURNING id",
    )
    .bind(other)
    .bind(e.alice.id)
    .bind(&now)
    .bind(&now)
    .fetch_one(&e.app.db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO jobs (project_id, pipeline_id, name, stage, stage_idx, status, when_, definition, timeout, user_id, token_hash, created_at, updated_at) \
         VALUES (?, ?, 'j', 'test', 0, 'running', 'on_success', '{}', 3600, ?, ?, ?, ?)",
    )
    .bind(other)
    .bind(pipeline)
    .bind(e.alice.id)
    .bind(crypto::hash_token(&job_token))
    .bind(&now)
    .bind(&now)
    .execute(&e.app.db)
    .await
    .unwrap();
    let own = format!("/api/v4/projects/{other}/packages/generic/p/1/f");
    assert_eq!(
        raw(
            &e,
            Method::PUT,
            &own,
            basic("gitlab-ci-token", &job_token),
            "",
            b"j".to_vec()
        )
        .await
        .0,
        StatusCode::CREATED
    );
    assert_eq!(
        raw(
            &e,
            Method::GET,
            &own,
            Some(("job-token", job_token.clone())),
            "",
            vec![]
        )
        .await
        .2,
        b"j"
    );
    let (s, _, _) = raw(
        &e,
        Method::PUT,
        &url,
        Some(("authorization", format!("Bearer {job_token}"))),
        "",
        b"j".to_vec(),
    )
    .await;
    assert_eq!(
        s,
        StatusCode::NOT_FOUND,
        "a job token reaches only its own project"
    );
}

#[tokio::test]
async fn an_npm_name_belongs_to_the_project_that_published_it() {
    let e = env().await;
    let first = project(&e, &e.alice, "public", false).await;
    let other = project(&e, &e.alice, "public", false).await;
    let t = pat(&e, &e.alice, r#"["api"]"#).await;
    let auth = || Some(("authorization", format!("Bearer {t}")));
    let put = async |pid: i64, name: &str, version: &str, data: &[u8]| {
        let uri = format!(
            "/api/v4/projects/{pid}/packages/npm/{}",
            name.replace('/', "%2f")
        );
        let body = npm_body(name, version, data);
        raw(&e, Method::PUT, &uri, auth(), "application/json", body)
            .await
            .0
    };
    assert_eq!(put(first, "@alice/lib", "1.0.0", b"good").await, 200);
    assert_eq!(put(other, "@alice/lib", "9.9.9", b"evil").await, 409);
    assert_eq!(put(first, "@alice/lib", "1.1.0", b"good").await, 200);
    assert_eq!(
        put(other, "unscoped", "1.0.0", b"x").await,
        200,
        "names outside the scope are per project"
    );
    // A shadow from before the rule is not served either.
    sqlx::query("UPDATE packages SET name = '@alice/lib' WHERE name = 'unscoped'")
        .execute(&e.app.db)
        .await
        .unwrap();
    let uri = "/api/v4/packages/npm/@alice%2flib";
    let (_, _, b) = raw(&e, Method::GET, uri, auth(), "", vec![]).await;
    let v: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(v["dist-tags"]["latest"], "1.1.0", "{v}");
    // Nor does a project bring its own in from outside.
    let g = crate::api::tests::ok(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/groups",
        serde_json::json!({"name": "acme", "path": "acme"}),
    )
    .await;
    let b = serde_json::json!({"name": "in", "namespace_id": g["id"]});
    let inside = crate::api::tests::ok(&e.app, &e.alice, Method::POST, "/api/v4/projects", b).await
        ["id"]
        .as_i64()
        .unwrap();
    let outside = project(&e, &e.alice, "public", false).await;
    assert_eq!(put(outside, "@acme/lib", "1.0.0", b"evil").await, 200);
    assert_eq!(put(inside, "@acme/lib", "1.0.0", b"good").await, 200);
    let r = crate::api::tests::call(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{outside}/transfer"),
        serde_json::json!({"namespace": "acme"}),
    )
    .await;
    assert_eq!(r.status, 400);
}

/// A request body that ends once `go` is notified.
fn held(data: Vec<u8>, go: std::sync::Arc<tokio::sync::Notify>) -> Body {
    let half = data.len() / 2;
    let (a, b) = (data[..half].to_vec(), data[half..].to_vec());
    Body::from_stream(futures_util::stream::unfold(
        (Some(a), Some(b), go),
        |(a, b, go)| async move {
            if let Some(a) = a {
                return Some((Ok::<_, std::io::Error>(a), (None, b, go)));
            }
            let b = b?;
            go.notified().await;
            Some((Ok(b), (None, None, go)))
        },
    ))
}

#[tokio::test]
async fn an_npm_name_is_claimed_when_the_package_is_stored() {
    let e = env().await;
    let first = project(&e, &e.alice, "public", false).await;
    let other = project(&e, &e.alice, "public", false).await;
    let t = pat(&e, &e.alice, r#"["api"]"#).await;
    let uri = |pid: i64| format!("/api/v4/projects/{pid}/packages/npm/@alice%2flib");
    let go = std::sync::Arc::new(tokio::sync::Notify::new());
    let early = Request::builder()
        .method(Method::PUT)
        .uri(uri(other))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {t}"))
        .body(held(npm_body("@alice/lib", "9.9.9", b"other"), go.clone()))
        .unwrap();
    let early = tokio::spawn(crate::server::router(e.app.clone()).oneshot(early));
    // It is past its first checks once its temporary file is there.
    let tmp = e.app.cfg.data_dir.join("packages/tmp");
    while std::fs::read_dir(&tmp).map_or(0, |d| d.count()) == 0 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let auth = Some(("authorization", format!("Bearer {t}")));
    let body = npm_body("@alice/lib", "1.0.0", b"first");
    let (s, _, _) = raw(&e, Method::PUT, &uri(first), auth, "application/json", body).await;
    assert_eq!(s, StatusCode::OK);
    go.notify_one();
    assert_eq!(early.await.unwrap().unwrap().status(), StatusCode::CONFLICT);
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM packages")
        .fetch_one(&e.app.db)
        .await
        .unwrap();
    assert_eq!(left, 1);
}

#[tokio::test]
async fn a_group_keeps_its_path_while_packages_carry_it() {
    let e = env().await;
    let b = json!({"name": "team", "path": "team"});
    let g = ok(&e.app, &e.alice, Method::POST, "/api/v4/groups", b).await;
    let b = json!({"name": "p", "namespace_id": g["id"]});
    let p = ok(&e.app, &e.alice, Method::POST, "/api/v4/projects", b).await;
    let t = pat(&e, &e.alice, r#"["api"]"#).await;
    let uri = format!("/api/v4/projects/{}/packages/npm/@team%2flib", p["id"]);
    let auth = Some(("authorization", format!("Bearer {t}")));
    let body = npm_body("@team/lib", "1.0.0", b"x");
    let (s, _, _) = raw(&e, Method::PUT, &uri, auth, "application/json", body).await;
    assert_eq!(s, StatusCode::OK);
    let one = format!("/api/v4/groups/{}", g["id"]);
    let rename = async |path: &str| {
        let b = json!({"path": path, "name": "new name"});
        call(&e.app, &e.alice, Method::PUT, &one, b).await.status
    };
    assert_eq!(rename("crew").await, StatusCode::BAD_REQUEST);
    assert_eq!(rename("team").await, StatusCode::OK, "the name only");
    sqlx::query("DELETE FROM packages")
        .execute(&e.app.db)
        .await
        .unwrap();
    assert_eq!(rename("crew").await, StatusCode::OK);
}

#[tokio::test]
async fn the_manifest_of_one_version_is_limited() {
    let e = env().await;
    let pid = project(&e, &e.alice, "public", false).await;
    let t = pat(&e, &e.alice, r#"["api"]"#).await;
    let uri = format!("/api/v4/projects/{pid}/packages/npm/lib");
    let put = async |version: &str, extra: Value| {
        let mut b: Value = serde_json::from_slice(&npm_body("lib", version, b"x")).unwrap();
        b["versions"][version]["extra"] = extra;
        let auth = Some(("authorization", format!("Bearer {t}")));
        raw(
            &e,
            Method::PUT,
            &uri,
            auth,
            "application/json",
            b.to_string().into_bytes(),
        )
        .await
        .0
    };
    let zeros = json!(vec![0; 600_000]);
    assert_eq!(put("1.0.0", zeros).await, StatusCode::PAYLOAD_TOO_LARGE);
    for v in ["1.0.0", "1.1.0", "1.2.0"] {
        assert_eq!(put(v, json!({"a": [1, "\"b\\"]})).await, StatusCode::OK);
    }
    let (s, h, b) = raw(&e, Method::GET, &uri, None, "", vec![]).await;
    assert_eq!(
        (s, &h["content-type"]),
        (StatusCode::OK, &"application/json".parse().unwrap())
    );
    let v: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(v["versions"].as_object().unwrap().len(), 3);
    let one = &v["versions"]["1.1.0"];
    assert_eq!(one["extra"], json!({"a": [1, "\"b\\"]}));
    let url =
        format!("https://git.example.test/api/v4/projects/{pid}/packages/npm/lib/-/lib-1.1.0.tgz");
    assert_eq!(one["dist"]["tarball"], url);
    assert!(one["dist"]["integrity"].is_string());
}
