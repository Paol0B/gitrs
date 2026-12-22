//! End-to-end checks of SPEC-MCP §17 against an in-process instance (temp data dir).

use std::path::PathBuf;

use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::auth::{Auth, Via};
use crate::crypto;
use crate::models::User;
use crate::state::AppState;

struct Env {
    app: AppState,
    dir: PathBuf,
    alice: User,
    bob: User,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn env(mcp: &str) -> Env {
    let dir = std::env::temp_dir().join(format!("gitrs-mcp-{}", crypto::random_alnum(12)));
    std::fs::create_dir_all(&dir).unwrap();
    let toml = format!(
        "external_url = 'https://git.example.test'\ndata_dir = '{}'\n[mcp]\n{mcp}\n",
        dir.display()
    );
    let cfg = crate::config::Config::from_table(&toml.parse().unwrap()).unwrap();
    let app = crate::server::open_app(cfg).await.unwrap();
    let alice = crate::auth::routes::insert_user(&app, "alice", "Alice", false, "active")
        .await
        .unwrap();
    let bob = crate::auth::routes::insert_user(&app, "bob", "Bob", true, "active")
        .await
        .unwrap();
    Env {
        app,
        dir,
        alice,
        bob,
    }
}

async fn send(app: &AppState, req: Request<Body>) -> (StatusCode, HeaderMap, Value) {
    let r = crate::server::router(app.clone())
        .oneshot(req)
        .await
        .unwrap();
    let status = r.status();
    let headers = r.headers().clone();
    let bytes = axum::body::to_bytes(r.into_body(), usize::MAX)
        .await
        .unwrap();
    let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, v)
}

/// A web-UI request as `user` (the Auth extension stands in for the session).
async fn as_user(app: &AppState, user: &User, method: Method, uri: &str, body: Value) -> Value {
    let mut req = Request::builder()
        .method(method.clone())
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    req.extensions_mut().insert(Auth {
        user: Some(user.clone()),
        via: Via::Session,
    });
    let (s, _, v) = send(app, req).await;
    assert!(s.is_success(), "{method} {uri}: {s} {v}");
    v
}

async fn token(
    app: &AppState,
    user: &User,
    level: i64,
    toolsets: &[&str],
    projects: Option<&[i64]>,
) -> String {
    let secret = crypto::new_token("gmcp-");
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO mcp_tokens (user_id, name, token_hash, level, toolsets, all_projects, branch_patterns, expires_at, created_at) \
         VALUES (?, 'test', ?, ?, ?, ?, '[\"llm/*\"]', '2999-01-01', ?) RETURNING id",
    )
    .bind(user.id)
    .bind(crypto::hash_token(&secret))
    .bind(level)
    .bind(json!(toolsets).to_string())
    .bind(projects.is_none())
    .bind(crate::db::now())
    .fetch_one(&app.db)
    .await
    .unwrap();
    for p in projects.unwrap_or_default() {
        sqlx::query("INSERT INTO mcp_token_projects VALUES (?, ?)")
            .bind(id)
            .bind(p)
            .execute(&app.db)
            .await
            .unwrap();
    }
    secret
}

const ALL: &[&str] = &["repo", "issues", "mrs", "ci", "admin"];

async fn rpc(
    app: &AppState,
    tok: &str,
    headers: &[(&str, &str)],
    body: Value,
) -> (StatusCode, Value) {
    let mut b = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {tok}"));
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    let (s, _, v) = send(app, b.body(Body::from(body.to_string())).unwrap()).await;
    (s, v)
}

struct Res {
    error: bool,
    json: Value,
    raw: Option<String>,
}

impl Res {
    fn code(&self) -> &str {
        self.json["error"]["code"].as_str().unwrap_or("")
    }
}

async fn call(app: &AppState, tok: &str, tool: &str, args: Value) -> Res {
    let (s, v) = rpc(
        app,
        tok,
        &[],
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{tool}: {v}");
    let r = &v["result"];
    assert!(r.is_object(), "{tool}: {v}");
    Res {
        error: r["isError"] == true,
        json: serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap(),
        raw: r["content"][1]["text"].as_str().map(str::to_string),
    }
}

async fn ok(app: &AppState, tok: &str, tool: &str, args: Value) -> Value {
    let r = call(app, tok, tool, args.clone()).await;
    assert!(!r.error, "{tool} {args}: {}", r.json);
    r.json
}

async fn calls_count(app: &AppState) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM mcp_calls")
        .fetch_one(&app.db)
        .await
        .unwrap()
}

/// Every table, every row, as text (mcp_calls and the token's last use excluded).
async fn snapshot(app: &AppState) -> Vec<String> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT IN ('_sqlx_migrations', 'mcp_calls') ORDER BY name",
    )
    .fetch_all(&app.db)
    .await
    .unwrap();
    let mut out = vec![];
    for t in tables {
        let cols: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT name FROM pragma_table_info('{t}')"
        )))
        .fetch_all(&app.db)
        .await
        .unwrap();
        let cols: Vec<String> = cols
            .into_iter()
            .filter(|c| !(t == "mcp_tokens" && (c == "last_used_at" || c == "last_client")))
            .map(|c| format!("quote(\"{c}\")"))
            .collect();
        let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT {} FROM \"{t}\" ORDER BY 1",
            cols.join(" || '|' || ")
        )))
        .fetch_all(&app.db)
        .await
        .unwrap();
        out.extend(rows.into_iter().map(|r| format!("{t}: {r}")));
    }
    out
}

/// A project with code, a branch, an MR, an issue, labels, a milestone and a pipeline.
async fn project(e: &Env) -> (i64, i64, i64) {
    let app = &e.app;
    let a = &e.alice;
    let p = as_user(
        app,
        a,
        Method::POST,
        "/api/v4/projects",
        json!({"name": "demo", "path": "demo", "visibility": "private", "initialize_with_readme": true}),
    )
    .await;
    let pid = p["id"].as_i64().unwrap();
    let big: String = (1..=2500).map(|i| format!("line {i}\n")).collect();
    let api = format!("/api/v4/projects/{pid}");
    as_user(
        app,
        a,
        Method::POST,
        &format!("{api}/repository/commits"),
        json!({"branch": "main", "commit_message": "files", "actions": [
            {"action": "create", "file_path": "src/lib.rs", "content": "pub fn answer() -> u32 {\n    42\n}\n"},
            {"action": "create", "file_path": "big.txt", "content": big},
            {"action": "create", "file_path": "logo.bin", "content": "AAECAwQFBgc=", "encoding": "base64"},
            {"action": "create", "file_path": ".gitlab-ci.yml", "content": "build:\n  script: echo hi\n"},
        ]}),
    )
    .await;
    as_user(
        app,
        a,
        Method::POST,
        &format!("{api}/repository/commits"),
        json!({"branch": "feature", "start_branch": "main", "commit_message": "Change answer", "actions": [
            {"action": "update", "file_path": "src/lib.rs", "content": "pub fn answer() -> u32 {\n    43\n}\n"},
        ]}),
    )
    .await;
    as_user(
        app,
        a,
        Method::POST,
        &format!("{api}/labels"),
        json!({"name": "bug", "color": "#ff0000"}),
    )
    .await;
    as_user(
        app,
        a,
        Method::POST,
        &format!("{api}/milestones"),
        json!({"title": "v1"}),
    )
    .await;
    let issue = as_user(
        app,
        a,
        Method::POST,
        &format!("{api}/issues"),
        json!({"title": "Broken", "description": "It breaks", "labels": "bug"}),
    )
    .await;
    as_user(
        app,
        a,
        Method::POST,
        &format!("{api}/issues/1/notes"),
        json!({"body": "Indeed"}),
    )
    .await;
    let mr = as_user(
        app,
        a,
        Method::POST,
        &format!("{api}/merge_requests"),
        json!({"source_branch": "feature", "target_branch": "main", "title": "Bump"}),
    )
    .await;
    assert_eq!(issue["iid"], 1);
    assert_eq!(mr["iid"], 1);
    let pl = as_user(
        app,
        a,
        Method::POST,
        &format!("{api}/pipeline"),
        json!({"ref": "main"}),
    )
    .await;
    let plid = pl["id"].as_i64().unwrap();
    let jobs = as_user(
        app,
        a,
        Method::GET,
        &format!("{api}/pipelines/{plid}/jobs"),
        json!({}),
    )
    .await;
    let jid = jobs[0]["id"].as_i64().unwrap();
    let log_dir = app.cfg.data_dir.join("job-logs").join(pid.to_string());
    std::fs::create_dir_all(&log_dir).unwrap();
    let mut log = String::from("section_start:1:prepare\r\x1b[0K\x1b[32;1mPreparing\x1b[0m\n");
    for i in 1..=300 {
        log.push_str(&format!("output {i}\n"));
    }
    log.push_str("section_end:2:prepare\r\x1b[0K\n");
    std::fs::write(log_dir.join(format!("{jid}.log")), log).unwrap();
    (pid, plid, jid)
}

#[tokio::test]
async fn disabled_means_absent() {
    let e = env("enabled = false").await;
    let tok = token(&e.app, &e.alice, 0, ALL, None).await;
    let (s, _) = rpc(
        &e.app,
        &tok,
        &[],
        json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _, _) = send(&e.app, Request::get("/mcp").body(Body::empty()).unwrap()).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let mut req = Request::get("/-/profile/mcp/tokens")
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(Auth {
        user: Some(e.alice.clone()),
        via: Via::Session,
    });
    assert_eq!(send(&e.app, req).await.0, StatusCode::NOT_FOUND);
    let put = Request::put("/mcp").body(Body::empty()).unwrap();
    assert_eq!(send(&e.app, put).await.0, StatusCode::NOT_FOUND);
    let (_, _, v) = send(
        &e.app,
        Request::get("/-/session").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(v["mcp_enabled"], false);
}

#[tokio::test]
async fn transport_eras_and_auth() {
    let e = env("enabled = true").await;
    let app = &e.app;
    let tok = token(app, &e.alice, 0, &["repo"], None).await;
    // Historic era: initialize, initialized notification, list, call.
    let (s, v) = rpc(app, &tok, &[], json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "clientInfo": {"name": "cli", "version": "1"}, "capabilities": {}}})).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(v["result"]["serverInfo"]["name"], "gitrs");
    assert!(v["result"].get("resultType").is_none());
    let (s, _) = rpc(
        app,
        &tok,
        &[],
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
    .await;
    assert_eq!(s, StatusCode::ACCEPTED);
    let (_, v) = rpc(
        app,
        &tok,
        &[("mcp-protocol-version", "2025-11-25")],
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    )
    .await;
    assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 14);
    let (s, _) = rpc(
        app,
        &tok,
        &[("mcp-protocol-version", "2024-01-01")],
        json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (_, v) = rpc(
        app,
        &tok,
        &[],
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {"cursor": "x"}}),
    )
    .await;
    assert_eq!(v["error"]["code"], -32602);
    let (_, v) = rpc(
        app,
        &tok,
        &[],
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "nope"}}),
    )
    .await;
    assert_eq!(v["error"]["code"], -32602);
    assert_eq!(v["error"]["message"], "Unknown tool: nope");
    let (_, v) = rpc(
        app,
        &tok,
        &[],
        json!({"jsonrpc": "2.0", "id": 3, "method": "resources/list"}),
    )
    .await;
    assert_eq!(v["error"]["code"], -32601);
    let last: Option<String> = sqlx::query_scalar("SELECT last_client FROM mcp_tokens")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(last.as_deref(), Some("cli 1"));

    // Modern era: per-request _meta and mirrored headers.
    let meta = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientInfo": {"name": "new", "version": "2"}});
    let h = [
        ("mcp-protocol-version", "2026-07-28"),
        ("mcp-method", "server/discover"),
    ];
    let (s, v) = rpc(
        app,
        &tok,
        &h,
        json!({"jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": {"_meta": meta}}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let r = &v["result"];
    assert_eq!(
        r["supportedVersions"],
        json!(["2026-07-28", "2025-11-25", "2025-06-18"])
    );
    assert_eq!(
        (
            r["ttlMs"].as_i64(),
            r["cacheScope"].as_str(),
            r["resultType"].as_str()
        ),
        (Some(60000), Some("private"), Some("complete"))
    );
    assert_eq!(
        r["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "gitrs"
    );
    let h = [
        ("mcp-protocol-version", "2026-07-28"),
        ("mcp-method", "tools/list"),
    ];
    let (_, v) = rpc(
        app,
        &tok,
        &h,
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {"_meta": meta}}),
    )
    .await;
    assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 14);
    assert_eq!(v["result"]["ttlMs"], 60000);
    let h = [
        ("mcp-protocol-version", "2026-07-28"),
        ("mcp-method", "tools/call"),
        ("mcp-name", "whoami"),
    ];
    let (_, v) = rpc(app, &tok, &h, json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"_meta": meta, "name": "whoami", "arguments": {}}})).await;
    assert_eq!(v["result"]["resultType"], "complete", "{v}");
    let who: Value =
        serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(who["user"], "alice");
    // Missing or mismatching headers: -32020. Unknown version: -32022.
    for h in [
        vec![("mcp-protocol-version", "2026-07-28")],
        vec![
            ("mcp-protocol-version", "2026-07-28"),
            ("mcp-method", "tools/call"),
        ],
        vec![
            ("mcp-protocol-version", "2026-07-28"),
            ("mcp-method", "tools/call"),
            ("mcp-name", "get_file"),
        ],
    ] {
        let (s, v) = rpc(app, &tok, &h, json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"_meta": meta, "name": "whoami"}})).await;
        assert_eq!(
            (s, v["error"]["code"].as_i64()),
            (StatusCode::BAD_REQUEST, Some(-32020))
        );
    }
    let bad = json!({"io.modelcontextprotocol/protocolVersion": "2030-01-01"});
    let (s, v) = rpc(
        app,
        &tok,
        &[],
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {"_meta": bad}}),
    )
    .await;
    assert_eq!(
        (s, v["error"]["code"].as_i64()),
        (StatusCode::BAD_REQUEST, Some(-32022))
    );
    assert_eq!(v["error"]["data"]["requested"], "2030-01-01");
    let last: Option<String> = sqlx::query_scalar("SELECT last_client FROM mcp_tokens")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(last.as_deref(), Some("new 2"));

    // JSON-RPC framing.
    let (s, v) = rpc(
        app,
        &tok,
        &[],
        json!([{"jsonrpc": "2.0", "id": 1, "method": "ping"}]),
    )
    .await;
    assert_eq!(
        (s, v["error"]["code"].as_i64()),
        (StatusCode::BAD_REQUEST, Some(-32600))
    );
    let req = Request::post("/mcp")
        .header("authorization", format!("Bearer {tok}"))
        .body(Body::from("{nope"))
        .unwrap();
    let (s, _, v) = send(app, req).await;
    assert_eq!(
        (s, v["error"]["code"].as_i64()),
        (StatusCode::BAD_REQUEST, Some(-32700))
    );
    let req = Request::post("/mcp")
        .header("authorization", format!("Bearer {tok}"))
        .body(Body::from(vec![b' '; (1 << 20) + 1]))
        .unwrap();
    assert_eq!(send(app, req).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        send(app, Request::get("/mcp").body(Body::empty()).unwrap())
            .await
            .0,
        StatusCode::METHOD_NOT_ALLOWED
    );
    assert_eq!(
        send(app, Request::delete("/mcp").body(Body::empty()).unwrap())
            .await
            .0,
        StatusCode::METHOD_NOT_ALLOWED
    );

    // Criterion 17: Origin.
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    assert_eq!(
        rpc(
            app,
            &tok,
            &[("origin", "https://evil.example")],
            ping.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        rpc(
            app,
            &tok,
            &[("origin", "https://git.example.test")],
            ping.clone()
        )
        .await
        .0,
        StatusCode::OK
    );

    // Criterion 3: an MCP token is nothing to the API and git; PATs and sessions are nothing to /mcp.
    let req = Request::get("/api/v4/user")
        .header("authorization", format!("Bearer {tok}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(app, req).await.0, StatusCode::UNAUTHORIZED);
    let mut h = HeaderMap::new();
    use base64::Engine;
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("alice:{tok}"));
    h.insert("authorization", format!("Basic {basic}").parse().unwrap());
    assert!(
        crate::auth::git_basic_auth(app, &h, "10.0.0.1".parse().unwrap())
            .await
            .unwrap()
            .is_none()
    );
    let pat = crypto::new_token("glpat-");
    sqlx::query("INSERT INTO personal_access_tokens (user_id, name, token_hash, scopes, created_at) VALUES (?, 'p', ?, '[\"api\"]', ?)")
        .bind(e.alice.id).bind(crypto::hash_token(&pat)).bind(crate::db::now()).execute(&app.db).await.unwrap();
    let (s, _) = rpc(app, &pat, &[], ping.clone()).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let sess =
        crate::auth::create_session(app, e.alice.id, "full", "127.0.0.1".parse().unwrap(), None)
            .await
            .unwrap();
    let req = Request::post("/mcp")
        .header("cookie", format!("_gitrs_session={sess}"))
        .body(Body::from(ping.to_string()))
        .unwrap();
    let (s, h, _) = send(app, req).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(h["www-authenticate"], "Bearer");

    // Criterion 13: pause → 403 on the next request; a new level shows on the next list.
    sqlx::query("UPDATE mcp_tokens SET paused = 1")
        .execute(&app.db)
        .await
        .unwrap();
    let (s, v) = rpc(app, &tok, &[], ping.clone()).await;
    assert_eq!(
        (s, v["message"].as_str()),
        (StatusCode::FORBIDDEN, Some("MCP token paused by its owner"))
    );
    sqlx::query("UPDATE mcp_tokens SET paused = 0, level = 1")
        .execute(&app.db)
        .await
        .unwrap();
    let (_, v) = rpc(
        app,
        &tok,
        &[],
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    )
    .await;
    assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 18);
    sqlx::query("UPDATE mcp_tokens SET revoked = 1")
        .execute(&app.db)
        .await
        .unwrap();
    assert_eq!(rpc(app, &tok, &[], ping).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn tools_end_to_end() {
    let e = env("enabled = true").await;
    let app = &e.app;
    let (pid, plid, jid) = project(&e).await;
    let p = "alice/demo";
    let rd = token(app, &e.alice, 0, ALL, None).await;

    // Criterion 4: the default token sees exactly the 26 read tools of four toolsets.
    let def = token(app, &e.alice, 0, &["repo", "issues", "mrs", "ci"], None).await;
    let (_, v) = rpc(
        app,
        &def,
        &[],
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    )
    .await;
    let tools = v["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 26);
    assert!(
        tools
            .iter()
            .all(|t| t["annotations"]["readOnlyHint"] == true)
    );

    let file = ok(
        app,
        &rd,
        "get_file",
        json!({"project": p, "path": "src/lib.rs"}),
    )
    .await;
    let main_sha = file["commit"].as_str().unwrap().to_string();
    let tags_before = ok(app, &rd, "list_tags", json!({"project": p})).await;
    assert_eq!(tags_before["total"], 0);

    // Criterion 10: no read tool changes the database (a cold MR mergeability cache included).
    sqlx::query("UPDATE merge_requests SET merge_status_key = NULL")
        .execute(&app.db)
        .await
        .unwrap();
    let before = snapshot(app).await;
    let reads: Vec<(&str, Value)> = vec![
        ("whoami", json!({})),
        ("list_projects", json!({"search": "dem"})),
        ("get_project", json!({"project": p})),
        ("list_tree", json!({"project": p, "recursive": true})),
        (
            "get_file",
            json!({"project": p, "path": "big.txt", "start_line": 10, "end_line": 12}),
        ),
        ("search_code", json!({"project": p, "query": "ANSWER"})),
        (
            "list_commits",
            json!({"project": p, "path": "src/lib.rs", "author": "alice"}),
        ),
        ("get_commit", json!({"project": p, "sha": "feature"})),
        ("get_commit_diff", json!({"project": p, "sha": "feature"})),
        (
            "compare_refs",
            json!({"project": p, "base": "main", "head": "feature"}),
        ),
        (
            "blame_file",
            json!({"project": p, "path": "src/lib.rs", "ref": "feature"}),
        ),
        ("list_branches", json!({"project": p})),
        ("list_tags", json!({"project": p})),
        ("list_releases", json!({"project": p})),
        (
            "list_issues",
            json!({"project": p, "labels": ["bug"], "author": "alice"}),
        ),
        ("get_issue", json!({"project": p, "iid": 1})),
        ("list_issue_comments", json!({"project": p, "iid": 1})),
        ("list_labels", json!({"project": p})),
        ("list_milestones", json!({"project": p, "state": "active"})),
        (
            "list_mrs",
            json!({"project": p, "state": "all", "source_branch": "feature"}),
        ),
        ("get_mr", json!({"project": p, "iid": 1})),
        ("get_mr_diff", json!({"project": p, "iid": 1})),
        (
            "list_mr_discussions",
            json!({"project": p, "iid": 1, "unresolved_only": true}),
        ),
        ("list_pipelines", json!({"project": p, "ref": "main"})),
        ("get_pipeline", json!({"project": p, "pipeline_id": plid})),
        ("get_job_log", json!({"project": p, "job_id": jid})),
        ("list_members", json!({"project": p})),
        ("list_variables", json!({"project": p})),
        ("list_protected_branches", json!({"project": p})),
    ];
    let mut outs = std::collections::HashMap::new();
    for (tool, args) in &reads {
        outs.insert(*tool, ok(app, &rd, tool, args.clone()).await);
    }
    assert_eq!(reads.len(), 29);
    assert_eq!(
        snapshot(app).await,
        before,
        "a read tool wrote to the database"
    );

    let mr = &outs["get_mr"];
    // Spot checks of the read outputs.
    assert_eq!(outs["whoami"]["level"], "read");
    assert_eq!(outs["get_project"]["role"], "owner");
    assert_eq!(outs["search_code"]["items"][0]["path"], "src/lib.rs");
    assert_eq!(outs["search_code"]["items"][0]["line"], 1);
    assert_eq!(outs["get_commit"]["files"][0]["additions"], 1);
    assert_eq!(outs["compare_refs"]["commits_count"], 1);
    assert_eq!(outs["blame_file"]["ranges"].as_array().unwrap().len(), 3);
    assert_eq!(outs["list_issues"]["items"][0]["labels"], json!(["bug"]));
    assert!(outs["list_issues"]["items"][0].get("description").is_none());
    assert_eq!(outs["get_issue"]["description"], "It breaks");
    assert_eq!(
        outs["list_issue_comments"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|n| n["body"] == "Indeed")
            .count(),
        1
    );
    assert_eq!(outs["get_mr"]["sha"].as_str().unwrap().len(), 40);
    assert!(outs["get_pipeline"]["jobs"][0]["name"] == "build");
    assert_eq!(
        outs["list_branches"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["name"] == "feature")
            .unwrap()["writable"],
        false
    );
    let d = call(
        app,
        &rd,
        "get_commit_diff",
        json!({"project": p, "sha": "feature"}),
    )
    .await;
    assert!(d.raw.unwrap().contains("-    42\n+    43"));
    let bin = ok(
        app,
        &rd,
        "get_file",
        json!({"project": p, "path": "logo.bin"}),
    )
    .await;
    assert_eq!(bin["binary"], true);

    // Criterion 11: big file, long log.
    let big = call(
        app,
        &rd,
        "get_file",
        json!({"project": p, "path": "big.txt"}),
    )
    .await;
    assert_eq!(
        (
            big.json["total_lines"].as_i64(),
            big.json["end_line"].as_i64(),
            big.json["truncated"].as_bool(),
            big.json["next_start_line"].as_i64()
        ),
        (Some(2500), Some(2000), Some(true), Some(2001))
    );
    assert_eq!(big.raw.unwrap().lines().count(), 2000);
    let log = call(
        app,
        &rd,
        "get_job_log",
        json!({"project": p, "job_id": jid}),
    )
    .await;
    assert_eq!(
        (
            log.json["total_lines"].as_i64(),
            log.json["start_line"].as_i64(),
            log.json["truncated"].as_bool()
        ),
        (Some(301), Some(102), Some(true))
    );
    assert!(log.raw.as_deref().unwrap().ends_with("output 300\n"));
    let head = call(
        app,
        &rd,
        "get_job_log",
        json!({"project": p, "job_id": jid, "start_line": 1, "end_line": 2}),
    )
    .await;
    assert_eq!(head.raw.as_deref(), Some("Preparing\noutput 1\n"));

    // Criterion 6: forbidden tool; outside the project list = nonexistent.
    let r = call(
        app,
        &rd,
        "create_branch",
        json!({"project": p, "name": "llm/x", "from": "main"}),
    )
    .await;
    assert_eq!(r.code(), "forbidden_tool");
    let other = token(app, &e.alice, 2, ALL, Some(&[])).await;
    let outside = call(app, &other, "get_project", json!({"project": p})).await;
    let missing = call(
        app,
        &other,
        "get_project",
        json!({"project": "alice/nothing"}),
    )
    .await;
    assert_eq!(outside.json, missing.json);
    assert_eq!(outside.code(), "not_found");
    let listed = ok(app, &other, "list_projects", json!({})).await;
    assert_eq!(listed["total"], 0);
    let outside_b = call(app, &other, "commit_files", json!({"project": p, "branch": "main", "message": "m", "actions": [{"action": "create", "path": "z"}]})).await;
    assert_eq!(outside_b.json, missing.json);

    // Writes.
    let wr = token(app, &e.alice, 2, ALL, Some(&[pid])).await;
    let r = call(app, &wr, "commit_files", json!({"project": p, "branch": "main", "message": "m", "actions": [{"action": "create", "path": "z", "content": "z"}]})).await;
    assert_eq!(r.code(), "branch_not_allowed");
    let r = call(app, &wr, "commit_files", json!({"project": p, "branch": "llm/x", "message": "m", "actions": [{"action": "create", "path": "z", "content": "z"}]})).await;
    assert_eq!(
        (r.code(), r.json["error"]["field"].as_str()),
        ("invalid_arguments", Some("start_branch"))
    );
    let r = call(app, &wr, "commit_files", json!({"project": p, "branch": "llm/x", "message": "m", "actions": [{"action": "update", "path": "src/lib.rs", "content": "x"}]})).await;
    assert_eq!(r.json["error"]["field"], "actions[0].last_commit_id");
    let c1 = ok(
        app,
        &wr,
        "commit_files",
        json!({"project": p, "branch": "llm/x", "start_branch": "main", "message": "Add z\n\nbody",
        "actions": [{"action": "create", "path": "z.txt", "content": "one\n"}]}),
    )
    .await;
    assert_eq!(c1["created_branch"], true);
    let f = ok(
        app,
        &wr,
        "get_file",
        json!({"project": p, "path": "z.txt", "ref": "llm/x"}),
    )
    .await;
    let stale = f["last_commit_id"].as_str().unwrap().to_string();
    let c2 = ok(app, &wr, "commit_files", json!({"project": p, "branch": "llm/x", "message": "Two",
        "actions": [{"action": "update", "path": "z.txt", "content": "two\n", "last_commit_id": stale}]})).await;
    let commit = ok(
        app,
        &wr,
        "get_commit",
        json!({"project": p, "sha": c2["sha"]}),
    )
    .await;
    assert_eq!(commit["message"], "Two");
    assert_eq!(commit["author"], "Alice");
    // Criterion 8: stale ids conflict and change nothing.
    let r = call(app, &wr, "commit_files", json!({"project": p, "branch": "llm/x", "message": "Three",
        "actions": [{"action": "update", "path": "z.txt", "content": "three\n", "last_commit_id": stale}]})).await;
    assert_eq!(r.code(), "conflict", "{}", r.json);
    let tip = ok(
        app,
        &wr,
        "list_branches",
        json!({"project": p, "search": "llm/x"}),
    )
    .await;
    assert_eq!(tip["items"][0]["sha"], c2["sha"]);
    assert_eq!(tip["items"][0]["writable"], true);
    let r = call(
        app,
        &wr,
        "delete_branch",
        json!({"project": p, "name": "llm/x", "expected_sha": c1["sha"]}),
    )
    .await;
    assert_eq!(r.code(), "conflict");
    assert!(
        ok(
            app,
            &wr,
            "list_branches",
            json!({"project": p, "search": "llm/x"})
        )
        .await["total"]
            == 1
    );

    // Criterion 7: merging into main is outside `llm/*` even at destructive.
    let r = call(
        app,
        &wr,
        "merge_mr",
        json!({"project": p, "iid": 1, "expected_sha": mr["sha"]}),
    )
    .await;
    assert_eq!(r.code(), "branch_not_allowed");

    // The rest of the write and destructive tools.
    ok(
        app,
        &wr,
        "create_branch",
        json!({"project": p, "name": "llm/y", "from": "main"}),
    )
    .await;
    let r = call(
        app,
        &wr,
        "create_branch",
        json!({"project": p, "name": "llm/y", "from": "main"}),
    )
    .await;
    assert_eq!(r.code(), "conflict");
    let mr2 = ok(app, &wr, "create_mr", json!({"project": p, "source_branch": "llm/x", "target_branch": "llm/y", "title": "LLM work",
        "labels": ["bug"], "assignees": ["alice"], "reviewers": ["bob"], "draft": false})).await;
    let iid2 = mr2["iid"].as_i64().unwrap();
    let r = call(app, &wr, "create_mr", json!({"project": p, "source_branch": "llm/x", "target_branch": "llm/y", "title": "x", "labels": ["nope"]})).await;
    assert_eq!(
        (r.code(), r.json["error"]["field"].as_str()),
        ("invalid_arguments", Some("labels"))
    );
    ok(
        app,
        &wr,
        "update_mr",
        json!({"project": p, "iid": iid2, "add_labels": ["bug"], "title": "LLM work 2"}),
    )
    .await;
    let r = call(
        app,
        &wr,
        "update_mr",
        json!({"project": p, "iid": iid2, "labels": ["bug"], "add_labels": ["bug"]}),
    )
    .await;
    assert_eq!(r.code(), "invalid_arguments");
    let disc = ok(app, &wr, "add_mr_comment", json!({"project": p, "iid": iid2, "body": "Line note", "position": {"path": "z.txt", "line": 1}})).await;
    let did = disc["discussion_id"].as_str().unwrap().to_string();
    ok(
        app,
        &wr,
        "add_mr_comment",
        json!({"project": p, "iid": iid2, "body": "Reply", "discussion_id": did}),
    )
    .await;
    ok(
        app,
        &wr,
        "add_mr_comment",
        json!({"project": p, "iid": iid2, "body": "General"}),
    )
    .await;
    let ds = ok(
        app,
        &wr,
        "list_mr_discussions",
        json!({"project": p, "iid": iid2}),
    )
    .await;
    let mine = ds["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == did.as_str())
        .unwrap();
    assert_eq!(
        mine["notes"][0]["position"],
        json!({"path": "z.txt", "line": 1, "side": "new"})
    );
    assert_eq!(mine["notes"].as_array().unwrap().len(), 2);
    ok(
        app,
        &wr,
        "resolve_mr_discussion",
        json!({"project": p, "iid": iid2, "discussion_id": did, "resolved": true}),
    )
    .await;
    let ds = ok(
        app,
        &wr,
        "list_mr_discussions",
        json!({"project": p, "iid": iid2, "unresolved_only": true}),
    )
    .await;
    assert!(
        ds["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["id"] != did.as_str())
    );
    // The MR's author approves: allowed only with merge_requests_author_approval (1.3).
    sqlx::query("UPDATE projects SET merge_requests_author_approval = 1")
        .execute(&app.db)
        .await
        .unwrap();
    ok(
        app,
        &wr,
        "set_mr_approval",
        json!({"project": p, "iid": iid2, "approved": true}),
    )
    .await;
    ok(
        app,
        &wr,
        "set_mr_approval",
        json!({"project": p, "iid": iid2, "approved": false}),
    )
    .await;
    let head2 = ok(app, &wr, "get_mr", json!({"project": p, "iid": iid2})).await;
    let r = call(
        app,
        &wr,
        "merge_mr",
        json!({"project": p, "iid": iid2, "expected_sha": main_sha}),
    )
    .await;
    assert_eq!(r.code(), "conflict");
    let merged = ok(app, &wr, "merge_mr", json!({"project": p, "iid": iid2, "expected_sha": head2["sha"], "delete_source_branch": true})).await;
    assert_eq!(merged["state"], "merged");
    let iss = ok(app, &wr, "create_issue", json!({"project": p, "title": "New", "labels": ["bug"], "assignees": ["alice"], "milestone": "v1"})).await;
    let iid = iss["iid"].as_i64().unwrap();
    let r = call(
        app,
        &wr,
        "create_issue",
        json!({"project": p, "title": "New", "assignees": ["ghost"]}),
    )
    .await;
    assert_eq!(r.json["error"]["field"], "assignees");
    ok(
        app,
        &wr,
        "update_issue",
        json!({"project": p, "iid": iid, "state": "closed", "milestone": ""}),
    )
    .await;
    let got = ok(app, &wr, "get_issue", json!({"project": p, "iid": iid})).await;
    assert_eq!(got["state"], "closed");
    assert!(got.get("milestone").is_none());
    ok(
        app,
        &wr,
        "add_issue_comment",
        json!({"project": p, "iid": iid, "body": "Done"}),
    )
    .await;
    ok(app, &wr, "delete_issue", json!({"project": p, "iid": iid})).await;
    let t = ok(
        app,
        &wr,
        "create_tag",
        json!({"project": p, "name": "v1.0", "ref": "main", "message": "First"}),
    )
    .await;
    let r = call(
        app,
        &wr,
        "create_release",
        json!({"project": p, "tag": "v9"}),
    )
    .await;
    assert_eq!(r.json["error"]["field"], "tag");
    ok(
        app,
        &wr,
        "create_release",
        json!({"project": p, "tag": "v1.0", "name": "One"}),
    )
    .await;
    ok(
        app,
        &wr,
        "delete_release",
        json!({"project": p, "tag": "v1.0"}),
    )
    .await;
    let r = call(
        app,
        &wr,
        "delete_tag",
        json!({"project": p, "name": "v1.0", "expected_sha": main_sha}),
    )
    .await;
    assert_eq!(r.code(), "conflict");
    ok(
        app,
        &wr,
        "delete_tag",
        json!({"project": p, "name": "v1.0", "expected_sha": t["target"]}),
    )
    .await;
    let y = ok(
        app,
        &wr,
        "list_branches",
        json!({"project": p, "search": "llm/y"}),
    )
    .await;
    ok(
        app,
        &wr,
        "delete_branch",
        json!({"project": p, "name": "llm/y", "expected_sha": y["items"][0]["sha"]}),
    )
    .await;
    let np = ok(
        app,
        &wr,
        "create_pipeline",
        json!({"project": p, "ref": "main", "variables": [{"key": "A", "value": "1"}]}),
    )
    .await;
    let npid = np["id"].as_i64().unwrap();
    ok(
        app,
        &wr,
        "cancel_pipeline",
        json!({"project": p, "pipeline_id": npid}),
    )
    .await;
    ok(
        app,
        &wr,
        "retry_pipeline",
        json!({"project": p, "pipeline_id": npid}),
    )
    .await;
    ok(app, &wr, "cancel_job", json!({"project": p, "job_id": jid})).await;
    let rj = ok(app, &wr, "retry_job", json!({"project": p, "job_id": jid})).await;
    assert_eq!(rj["from_job_id"], jid);
    let r = call(app, &wr, "play_job", json!({"project": p, "job_id": jid})).await;
    assert_eq!(r.code(), "invalid_arguments", "{}", r.json);

    // Admin, criterion 9: variable values never come back nor reach the log.
    ok(
        app,
        &wr,
        "set_member",
        json!({"project": p, "username": "bob", "access_level": "developer"}),
    )
    .await;
    ok(
        app,
        &wr,
        "set_member",
        json!({"project": p, "username": "bob", "access_level": "reporter"}),
    )
    .await;
    let m = ok(app, &wr, "list_members", json!({"project": p})).await;
    assert!(
        m["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["username"] == "bob" && x["access_level"] == "reporter")
    );
    ok(
        app,
        &wr,
        "remove_member",
        json!({"project": p, "username": "bob"}),
    )
    .await;
    let set = ok(
        app,
        &wr,
        "set_variable",
        json!({"project": p, "key": "TOKEN", "value": "s3cr3t-value", "masked": false}),
    )
    .await;
    let set2 = ok(
        app,
        &wr,
        "set_variable",
        json!({"project": p, "key": "TOKEN", "value": "s3cr3t-value2", "protected": true}),
    )
    .await;
    let vars = ok(app, &wr, "list_variables", json!({"project": p})).await;
    for v in [&set, &set2, &vars] {
        assert!(!v.to_string().contains("s3cr3t"), "{v}");
    }
    assert_eq!(
        vars["items"][0],
        json!({"key": "TOKEN", "protected": true, "masked": false})
    );
    let logged: Vec<String> = sqlx::query_scalar(
        "SELECT args || coalesce(result, '') FROM mcp_calls WHERE tool = 'set_variable'",
    )
    .fetch_all(&app.db)
    .await
    .unwrap();
    assert_eq!(logged.len(), 2);
    assert!(
        logged
            .iter()
            .all(|l| !l.contains("s3cr3t") && l.contains("[redacted]"))
    );
    ok(
        app,
        &wr,
        "delete_variable",
        json!({"project": p, "key": "TOKEN"}),
    )
    .await;
    let pb = ok(
        app,
        &wr,
        "protect_branch",
        json!({"project": p, "name": "rel/*", "push_level": "no_access"}),
    )
    .await;
    assert_eq!(
        pb,
        json!({"name": "rel/*", "push_level": "no_access", "merge_level": "maintainer", "allow_force_push": false})
    );
    ok(
        app,
        &wr,
        "unprotect_branch",
        json!({"project": p, "name": "rel/*"}),
    )
    .await;
    let up = ok(
        app,
        &wr,
        "update_project",
        json!({"project": p, "description": "Demo project"}),
    )
    .await;
    assert_eq!(up["description"], "Demo project");

    // Criterion 11: a diff over 256 KiB lists what does not fit.
    let chunk: String = (0..1000).map(|i| format!("{i:0>99}\n")).collect();
    let acts: Vec<Value> = (0..3)
        .map(|i| json!({"action": "create", "path": format!("d{i}.txt"), "content": chunk}))
        .collect();
    let big = ok(app, &wr, "commit_files", json!({"project": p, "branch": "llm/big", "start_branch": "main", "message": "big", "actions": acts})).await;
    let d = call(
        app,
        &wr,
        "get_commit_diff",
        json!({"project": p, "sha": big["sha"]}),
    )
    .await;
    assert_eq!(d.json["truncated"], true);
    let inc: Vec<bool> = d.json["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["included"] == true)
        .collect();
    assert_eq!(inc, vec![true, true, false]);
    assert!(d.raw.unwrap().len() <= 256 << 10);
    let one = call(
        app,
        &wr,
        "get_commit_diff",
        json!({"project": p, "sha": big["sha"], "path": "d2.txt"}),
    )
    .await;
    assert_eq!(one.json["files"][0]["included"], true);
}

#[tokio::test]
async fn log_rows_isolation_and_rate_limit() {
    let e = env("enabled = true\nmax_calls_per_minute = 7").await;
    let app = &e.app;
    let tok = token(app, &e.alice, 0, &["repo"], None).await;
    let secret = as_user(
        app,
        &e.bob,
        Method::POST,
        "/api/v4/projects",
        json!({"name": "hidden", "path": "hidden", "visibility": "private"}),
    )
    .await;
    // Criterion 12: ok, error and denied calls all leave a row, logged with the exact answer size.
    let n0 = calls_count(app).await;
    let req = Request::post("/mcp")
        .header("authorization", format!("Bearer {tok}"))
        .body(Body::from(
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "whoami"}}).to_string(),
        ))
        .unwrap();
    let r = crate::server::router(app.clone())
        .oneshot(req)
        .await
        .unwrap();
    let len = axum::body::to_bytes(r.into_body(), usize::MAX)
        .await
        .unwrap()
        .len() as i64;
    let logged: i64 =
        sqlx::query_scalar("SELECT response_bytes FROM mcp_calls ORDER BY id DESC LIMIT 1")
            .fetch_one(&app.db)
            .await
            .unwrap();
    assert_eq!(logged, len);
    assert_eq!(
        call(app, &tok, "get_project", json!({"project": "x/y"}))
            .await
            .code(),
        "not_found"
    );
    assert_eq!(
        call(app, &tok, "list_members", json!({"project": "x/y"}))
            .await
            .code(),
        "forbidden_tool"
    );
    assert_eq!(
        call(app, &tok, "whoami", json!({"x": 1})).await.code(),
        "invalid_arguments"
    );
    // An unknown tool is a JSON-RPC error, and still a row.
    let (_, v) = rpc(app, &tok, &[], json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": "drop_tables"}})).await;
    assert_eq!(v["error"]["code"], -32602);
    // A project the user cannot see: not_found, and its id stays out of the log.
    let id = secret["id"].as_i64().unwrap().to_string();
    let hidden = call(app, &tok, "get_project", json!({"project": id})).await;
    let absent = call(app, &tok, "get_project", json!({"project": "999999"})).await;
    assert_eq!(hidden.json, absent.json);
    let rows: Vec<(String, String, i64, Option<i64>)> =
        sqlx::query_as("SELECT tool, outcome, level, project_id FROM mcp_calls ORDER BY id")
            .fetch_all(&app.db)
            .await
            .unwrap();
    assert_eq!(calls_count(app).await, n0 + 7);
    let outcomes: Vec<&str> = rows.iter().map(|r| r.1.as_str()).collect();
    assert_eq!(
        outcomes,
        vec!["ok", "error", "denied", "error", "error", "error", "error"]
    );
    assert_eq!((rows[4].0.as_str(), rows[4].2), ("drop_tables", -1));
    assert_eq!(rows[5].3, None);
    // Criterion 16: over the limit → rate_limited, no new row, counter on the token.
    let r = call(app, &tok, "whoami", json!({})).await;
    assert_eq!(r.code(), "rate_limited");
    assert!(r.json["error"]["retry_after_s"].as_u64().unwrap() >= 1);
    let (_, v) = rpc(app, &tok, &[], json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": "drop_tables"}})).await;
    assert!(v["result"]["isError"] == true, "{v}");
    assert_eq!(calls_count(app).await, n0 + 7);
    let throttled: i64 = sqlx::query_scalar("SELECT throttled_count FROM mcp_tokens")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(throttled, 2);

    // Criterion 15 and the page endpoints: real session + CSRF for writes.
    let sess =
        crate::auth::create_session(app, e.alice.id, "full", "127.0.0.1".parse().unwrap(), None)
            .await
            .unwrap();
    let csrf = crate::auth::csrf_for(app, &sess);
    let page = |m: &str, uri: &str, body: Value| {
        Request::builder()
            .method(m)
            .uri(uri)
            .header("cookie", format!("_gitrs_session={sess}"))
            .header("x-csrf-token", csrf.clone())
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let (s, _, created) = send(
        app,
        page(
            "POST",
            "/-/profile/mcp/tokens",
            json!({"name": "agent", "level": "write"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{created}");
    assert!(created["token"].as_str().unwrap().starts_with("gmcp-"));
    assert_eq!(created["branch_patterns"], json!(["llm/*"]));
    assert_eq!(created["toolsets"], json!(["repo", "issues", "mrs", "ci"]));
    let id = created["id"].as_i64().unwrap();
    let (s, _, v) = send(
        app,
        page(
            "POST",
            "/-/profile/mcp/tokens",
            json!({"name": "x", "expires_at": "2999-01-01"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    let (s, _, v) = send(
        app,
        page(
            "PUT",
            &format!("/-/profile/mcp/tokens/{id}"),
            json!({"paused": true, "level": "destructive"}),
        ),
    )
    .await;
    assert_eq!(
        (s, v["state"].as_str(), v["level"].as_str()),
        (StatusCode::OK, Some("paused"), Some("destructive"))
    );
    let (s, _, v) = send(app, page("POST", "/-/profile/mcp/pause_all", json!({}))).await;
    assert_eq!((s, v["paused"].as_i64()), (StatusCode::OK, Some(1)));
    let (s, _, _) = send(
        app,
        page("DELETE", &format!("/-/profile/mcp/tokens/{id}"), json!({})),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let mut no_csrf = page("POST", "/-/profile/mcp/pause_all", json!({}));
    no_csrf.headers_mut().remove("x-csrf-token");
    assert_eq!(send(app, no_csrf).await.0, StatusCode::FORBIDDEN);
    let (_, _, calls) = send(
        app,
        page(
            "GET",
            "/-/profile/mcp/calls?outcome=error&limit=1",
            json!({}),
        ),
    )
    .await;
    assert_eq!(calls["items"].as_array().unwrap().len(), 1);
    assert!(calls["next_before"].is_i64());
    let newest = calls["items"][0]["id"].as_i64().unwrap();
    let (_, _, live) = send(
        app,
        page(
            "GET",
            &format!("/-/profile/mcp/calls?after={newest}"),
            json!({}),
        ),
    )
    .await;
    assert!(
        live["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["id"].as_i64().unwrap() > newest)
    );
    let (_, _, tools) = send(app, page("GET", "/-/profile/mcp/tools", json!({}))).await;
    assert_eq!(tools.as_array().unwrap().len(), 59);
    // Bob is an administrator and still sees none of it.
    let get_as_bob = |uri: &str| {
        let mut r = Request::get(uri).body(Body::empty()).unwrap();
        r.extensions_mut().insert(Auth {
            user: Some(e.bob.clone()),
            via: Via::Session,
        });
        r
    };
    let (_, _, t) = send(app, get_as_bob("/-/profile/mcp/tokens")).await;
    assert_eq!(t, json!([]));
    let (_, _, c) = send(app, get_as_bob("/-/profile/mcp/calls")).await;
    assert_eq!(c["items"], json!([]));
    let bob_page = |m: &str, uri: &str| {
        let mut r = Request::builder()
            .method(m)
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        r.extensions_mut().insert(Auth {
            user: Some(e.bob.clone()),
            via: Via::Session,
        });
        r
    };
    assert_ne!(
        send(
            app,
            bob_page("DELETE", &format!("/-/profile/mcp/tokens/{id}"))
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    // A token cannot be used outside its own user's rights either.
    let bob_tok = token(app, &e.bob, 0, &["repo"], None).await;
    let r = ok(app, &bob_tok, "whoami", json!({})).await;
    assert_eq!(r["user"], "bob");
}

#[tokio::test]
async fn write_tokens_do_not_merge_through_text_and_secrets_stay_out_of_the_log() {
    let e = env("enabled = true").await;
    let app = &e.app;
    let p = project(&e).await.0.to_string();
    let write = token(app, &e.alice, 1, ALL, None).await;
    let mr = ok(app, &write, "list_mrs", json!({"project": p})).await["items"][0]["iid"].clone();
    for (tool, args) in [
        (
            "add_mr_comment",
            json!({"project": p, "iid": mr, "body": "nice\n/merge"}),
        ),
        (
            "update_mr",
            json!({"project": p, "iid": mr, "description": "/rebase"}),
        ),
        (
            "create_mr",
            json!({"project": p, "source_branch": "llm/x", "target_branch": "main", "title": "t", "description": "/target_branch x"}),
        ),
    ] {
        let r = call(app, &write, tool, args).await;
        assert!(
            r.error && r.code() == "invalid_arguments",
            "{tool}: {}",
            r.json
        );
    }
    // Other quick actions, quoted ones and text about them still work.
    ok(
        app,
        &write,
        "add_mr_comment",
        json!({"project": p, "iid": mr, "body": "use `/merge`:\n```\n/merge\n```"}),
    )
    .await;
    call(
        app,
        &write,
        "create_pipeline",
        json!({"project": p, "ref": "main", "variables": [{"key": "TOKEN", "value": "hunter2"}]}),
    )
    .await;
    let args: String = sqlx::query_scalar(
        "SELECT args FROM mcp_calls WHERE tool = 'create_pipeline' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&app.db)
    .await
    .unwrap();
    assert!(
        args.contains("TOKEN") && !args.contains("hunter2"),
        "{args}"
    );
}

async fn new_project(app: &AppState, u: &User, name: &str) -> i64 {
    let b = json!({"name": name, "visibility": "private", "initialize_with_readme": true});
    let p = as_user(app, u, Method::POST, "/api/v4/projects", b).await;
    p["id"].as_i64().unwrap()
}

async fn commit(app: &AppState, u: &User, pid: i64, path: &str, text: &str) {
    let b = json!({"branch": "main", "commit_message": "m",
        "actions": [{"action": "create", "file_path": path, "content": text}]});
    let uri = format!("/api/v4/projects/{pid}/repository/commits");
    as_user(app, u, Method::POST, &uri, b).await;
}

#[tokio::test]
async fn pipelines_reach_no_further_than_the_token_behind_them() {
    let e = env("enabled = true").await;
    let a = new_project(&e.app, &e.alice, "a").await;
    let b = new_project(&e.app, &e.alice, "b").await;
    commit(
        &e.app,
        &e.alice,
        b,
        ".gitlab-ci.yml",
        "hidden: { script: x }\n",
    )
    .await;
    let count = async |pid: i64| -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM pipelines WHERE project_id = ?")
            .bind(pid)
            .fetch_one(&e.app.db)
            .await
            .unwrap()
    };
    let before = count(b).await;
    let limited = token(&e.app, &e.alice, 1, ALL, Some(&[a])).await;
    let full = token(&e.app, &e.alice, 1, ALL, None).await;
    let include = "include: [ { project: alice/b, file: [ .gitlab-ci.yml ] } ]\n";
    let trigger = "t:\n  trigger: { project: alice/b }\n";
    for (n, (tok, reaches)) in [(&limited, false), (&full, true)].into_iter().enumerate() {
        for (k, text) in [("i", include), ("t", trigger)] {
            let branch = format!("llm/{k}{n}");
            let args = json!({"project": "alice/a", "name": branch, "from": "main"});
            ok(&e.app, tok, "create_branch", args).await;
            let args = json!({"project": "alice/a", "branch": branch, "message": "m",
                "actions": [{"action": "create", "path": ".gitlab-ci.yml", "content": text}]});
            ok(&e.app, tok, "commit_files", args).await;
        }
        crate::queue::drain(&e.app).await;
        let hidden: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM jobs WHERE project_id = ? AND name = 'hidden'",
        )
        .bind(a)
        .fetch_one(&e.app.db)
        .await
        .unwrap();
        let errors: Option<String> =
            sqlx::query_scalar("SELECT group_concat(yaml_errors) FROM pipelines")
                .fetch_one(&e.app.db)
                .await
                .unwrap();
        assert_eq!(
            (hidden > 0, count(b).await > before),
            (reaches, reaches),
            "{errors:?}"
        );
    }
}

#[tokio::test]
async fn a_call_is_logged_when_its_client_goes_away() {
    let e = env("enabled = true").await;
    new_project(&e.app, &e.alice, "a").await;
    let tok = token(&e.app, &e.alice, 1, ALL, None).await;
    for i in 0..50u64 {
        let args = json!({"project": "alice/a", "name": format!("llm/{i}"), "from": "main"});
        // Dropped at some point of its way.
        let c = call(&e.app, &tok, "create_branch", args);
        let _ = tokio::time::timeout(std::time::Duration::from_millis(i * 4), c).await;
    }
    // Calls whose client left are still on their way for a moment.
    let mut seen = (0, 0);
    for _ in 0..200 {
        let v = as_user(
            &e.app,
            &e.alice,
            Method::GET,
            "/api/v4/projects/alice%2Fa/repository/branches?per_page=100",
            json!({}),
        )
        .await;
        let made = v.as_array().unwrap().len() as i64 - 1;
        let now = (made, calls_count(&e.app).await);
        if now == seen && now.0 == now.1 && now.0 > 0 {
            break;
        }
        seen = now;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(seen.0, seen.1);
    assert!(seen.0 > 0);
}

#[tokio::test]
async fn blank_arguments_stand_for_nothing() {
    let e = env("enabled = true").await;
    let pid = new_project(&e.app, &e.alice, "a").await;
    let tok = token(&e.app, &e.alice, 2, ALL, None).await;
    for (tool, args) in [
        (
            "set_member",
            json!({"project": "alice/a", "username": "", "access_level": "maintainer"}),
        ),
        (
            "set_member",
            json!({"project": "alice/a", "username": " ", "access_level": "maintainer"}),
        ),
        (
            "remove_member",
            json!({"project": "alice/a", "username": ""}),
        ),
        (
            "delete_branch",
            json!({"project": "alice/a", "name": "llm/x", "expected_sha": ""}),
        ),
        (
            "create_issue",
            json!({"project": "alice/a", "title": "t", "assignees": [""]}),
        ),
    ] {
        assert_eq!(
            call(&e.app, &tok, tool, args).await.code(),
            "invalid_arguments",
            "{tool}"
        );
    }
    let members: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM project_members WHERE project_id = ?")
            .bind(pid)
            .fetch_one(&e.app.db)
            .await
            .unwrap();
    assert_eq!(members, 0);
    let args = json!({"project": "alice/a", "key": "K", "value": ""});
    ok(&e.app, &tok, "set_variable", args).await;
}

#[tokio::test]
async fn a_token_names_only_projects_its_user_still_sees() {
    let e = env("enabled = true").await;
    let carol = crate::auth::routes::insert_user(&e.app, "carol", "Carol", false, "active")
        .await
        .unwrap();
    let pid = new_project(&e.app, &e.alice, "a").await;
    let members = format!("/api/v4/projects/{pid}/members");
    let b = json!({"user_id": carol.id, "access_level": 30});
    as_user(&e.app, &e.alice, Method::POST, &members, b).await;
    let tok = token(&e.app, &carol, 0, ALL, Some(&[pid])).await;
    assert_eq!(
        ok(&e.app, &tok, "whoami", json!({})).await["projects"],
        json!(["alice/a"])
    );
    ok(&e.app, &tok, "get_project", json!({"project": "alice/a"})).await;
    sqlx::query("DELETE FROM project_members")
        .execute(&e.app.db)
        .await
        .unwrap();
    assert_eq!(
        ok(&e.app, &tok, "whoami", json!({})).await["projects"],
        json!([])
    );
    let v = as_user(
        &e.app,
        &carol,
        Method::GET,
        "/-/profile/mcp/tokens",
        json!({}),
    )
    .await;
    assert_eq!(
        v[0]["projects"],
        json!([{"id": pid, "path": null, "visibility": null}])
    );
    let v = as_user(
        &e.app,
        &carol,
        Method::GET,
        "/-/profile/mcp/calls",
        json!({}),
    )
    .await;
    assert!(
        !v.to_string().contains("\"project_path\":\"alice/a\""),
        "{v}"
    );
}
