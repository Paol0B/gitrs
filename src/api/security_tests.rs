//! Regression tests for the security audit of 2.0: one per group of findings.

use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::tests::*;
use crate::auth::{Auth, Via};
use crate::crypto;
use crate::models::User;
use crate::state::AppState;

const CI: &str = ".gitlab-ci.yml";

async fn get(e: &Env, u: &User, uri: &str) -> Value {
    ok(&e.app, u, Method::GET, uri, Value::Null).await
}

async fn status(e: &Env, u: &User, method: Method, uri: &str, body: Value) -> u16 {
    call(&e.app, u, method, uri, body).await.status.as_u16()
}

/// A request with its own headers only (no `Auth` extension).
pub(super) async fn raw(
    app: &AppState,
    method: Method,
    uri: &str,
    headers: &[(&str, String)],
    body: Value,
) -> (u16, HeaderMap, Value) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");
    for (k, v) in headers {
        b = b.header(*k, v);
    }
    let body = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let r = crate::server::router(app.clone())
        .oneshot(b.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let (s, h) = (r.status().as_u16(), r.headers().clone());
    let bytes = axum::body::to_bytes(r.into_body(), usize::MAX)
        .await
        .unwrap();
    (s, h, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn sql(e: &Env, q: &'static str, ids: &[i64]) {
    let mut q = sqlx::query(q);
    for i in ids {
        q = q.bind(*i);
    }
    q.execute(&e.app.db).await.unwrap();
}

async fn count(e: &Env, q: &'static str, id: i64) -> i64 {
    sqlx::query_scalar(q)
        .bind(id)
        .fetch_one(&e.app.db)
        .await
        .unwrap()
}

async fn path_of(e: &Env, u: &User, pid: i64) -> String {
    get(e, u, &format!("/api/v4/projects/{pid}")).await["path_with_namespace"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn branch(e: &Env, u: &User, pid: i64, name: &str) {
    let uri = format!("/api/v4/projects/{pid}/repository/branches?branch={name}&ref=main");
    ok(&e.app, u, Method::POST, &uri, Value::Null).await;
}

/// A running job of `user`, with its token.
pub(super) async fn running_job(e: &Env, pid: i64, user: &User) -> (i64, String) {
    let t = crypto::new_token("glcbt-");
    let now = crate::db::now();
    let iid = count(
        e,
        "SELECT COUNT(*) + 1000 FROM pipelines WHERE project_id = ?",
        pid,
    )
    .await;
    let pl: i64 = sqlx::query_scalar("INSERT INTO pipelines (project_id, iid, ref, sha, source, status, user_id, created_at, updated_at) VALUES (?, ?, 'main', 'x', 'push', 'running', ?, ?, ?) RETURNING id")
        .bind(pid).bind(iid).bind(user.id).bind(&now).bind(&now)
        .fetch_one(&e.app.db).await.unwrap();
    let id = sqlx::query_scalar("INSERT INTO jobs (project_id, pipeline_id, name, stage, stage_idx, status, when_, definition, timeout, user_id, token_hash, started_at, created_at, updated_at) VALUES (?, ?, 'j', 'test', 0, 'running', 'on_success', '{}', 3600, ?, ?, ?, ?, ?) RETURNING id")
        .bind(pid).bind(pl).bind(user.id).bind(crypto::hash_token(&t)).bind(&now).bind(&now).bind(&now)
        .fetch_one(&e.app.db).await.unwrap();
    (id, t)
}

// ---- Who sees what ----

#[tokio::test]
async fn links_respect_both_projects() {
    let e = env().await;
    let open = project(&e, &e.alice, "public", false).await;
    let secret = project(&e, &e.alice, "private", false).await;
    let a = issue(&e, &e.alice, open, json!({"title": "a"})).await;
    let b = issue(
        &e,
        &e.alice,
        secret,
        json!({"title": "b", "description": "secret"}),
    )
    .await;
    let links = format!("/api/v4/projects/{open}/issues/{}/links", a["iid"]);
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &links,
        json!({"target_project_id": secret, "target_issue_iid": b["iid"]}),
    )
    .await;
    let lid = count(&e, "SELECT id FROM issue_links WHERE id > ?", 0).await;
    let one = format!("{links}/{lid}");
    assert_eq!(
        status(&e, &e.alice, Method::GET, &one, Value::Null).await,
        200
    );
    assert_eq!(
        status(&e, &e.bob, Method::GET, &one, Value::Null).await,
        404
    );
    assert_eq!(get(&e, &e.bob, &links).await, json!([]));
    // A stranger may not hang links on somebody's public project.
    let own = project(&e, &e.bob, "private", false).await;
    let c = issue(&e, &e.bob, own, json!({"title": "c"})).await;
    let mine = format!("/api/v4/projects/{own}/issues/{}/links", c["iid"]);
    let body =
        json!({"target_project_id": open, "target_issue_iid": a["iid"], "link_type": "blocks"});
    assert_eq!(
        status(&e, &e.bob, Method::POST, &mine, body.clone()).await,
        403
    );
    // `/duplicate` of it does not close the issue either.
    let notes = format!("/api/v4/projects/{own}/issues/{}/notes", c["iid"]);
    let path = path_of(&e, &e.bob, open).await;
    let dup = json!({"body": format!("/duplicate {path}#{}", a["iid"])});
    ok(&e.app, &e.bob, Method::POST, &notes, dup).await;
    let now = get(
        &e,
        &e.bob,
        &format!("/api/v4/projects/{own}/issues/{}", c["iid"]),
    )
    .await;
    assert_eq!(now["state"], "opened");
    member(&e, &e.alice, open, &e.bob, 10).await;
    assert_eq!(status(&e, &e.bob, Method::POST, &mine, body).await, 201);
}

#[tokio::test]
async fn expired_memberships_end_in_lists_too() {
    let e = env().await;
    let g = group(&e, &e.alice, "acme", None, "private").await;
    let pid = ok(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/projects",
        json!({"name": "p", "namespace_id": g["id"], "initialize_with_readme": true}),
    )
    .await["id"]
        .as_i64()
        .unwrap();
    issue(&e, &e.alice, pid, json!({"title": "secret"})).await;
    branch(&e, &e.alice, pid, "s").await;
    put_file(&e, &e.alice, pid, "s", "x", "1", None).await;
    mr(&e, &e.alice, pid, "s").await;
    member(&e, &e.alice, pid, &e.bob, 30).await;
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/groups/{}/members", g["id"]),
        json!({"user_id": e.carol.id, "access_level": 30}),
    )
    .await;
    let lists = [
        "/api/v4/issues?scope=all",
        "/api/v4/merge_requests?scope=all",
        "/api/v4/projects?membership=true",
        "/api/v4/projects?min_access_level=20",
        "/api/v4/groups?all_available=true",
    ];
    for l in lists {
        for u in [&e.bob, &e.carol] {
            assert_ne!(get(&e, u, l).await, json!([]), "{l} as {}", u.username);
        }
    }
    sql(
        &e,
        "UPDATE project_members SET expires_at = '2020-01-01' WHERE user_id != ?",
        &[0],
    )
    .await;
    sql(
        &e,
        "UPDATE group_members SET expires_at = '2020-01-01' WHERE user_id = ?",
        &[e.carol.id],
    )
    .await;
    for l in lists {
        for u in [&e.bob, &e.carol] {
            assert_eq!(get(&e, u, l).await, json!([]), "{l} as {}", u.username);
        }
    }
    let ns = get(&e, &e.carol, "/api/v4/namespaces").await;
    assert!(
        ns.as_array().unwrap().iter().all(|n| n["kind"] == "user"),
        "{ns}"
    );
    assert_eq!(
        status(
            &e,
            &e.bob,
            Method::GET,
            &format!("/api/v4/groups/{}", g["id"]),
            Value::Null
        )
        .await,
        404
    );
}

#[tokio::test]
async fn guests_of_a_private_project_do_not_see_merge_requests() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, pid, &e.bob, 10).await;
    member(&e, &e.alice, pid, &e.carol, 20).await;
    branch(&e, &e.alice, pid, "s").await;
    for (dir, name) in [("issue", "Bug"), ("merge_request", "Fix")] {
        let f = format!(".gitlab/{dir}_templates/{name}.md");
        put_file(&e, &e.alice, pid, "main", &f, "text", None).await;
    }
    put_file(&e, &e.alice, pid, "s", "x", "1", None).await;
    let m = mr(&e, &e.alice, pid, "s").await;
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/merge_requests/{}/notes", m["iid"]),
        json!({"body": "hello @bob and @carol"}),
    )
    .await;
    // A todo from before the fix.
    super::add_todos(
        &e.app,
        pid,
        e.alice.id,
        "MergeRequest",
        m["id"].as_i64().unwrap(),
        "mentioned",
        &[e.bob.id],
        "secret",
        None,
    )
    .await
    .unwrap();
    for (u, n) in [(&e.bob, 0), (&e.carol, 1)] {
        let l = get(&e, u, "/api/v4/merge_requests?scope=all").await;
        assert_eq!(l.as_array().unwrap().len(), n, "{}", u.username);
        let r = call(&e.app, u, Method::GET, "/api/v4/todos", Value::Null).await;
        assert_eq!(r.total, Some(n as i64), "{}", r.json);
        assert_eq!(r.json.as_array().unwrap().len(), n);
    }
    let t = format!("/api/v4/projects/{pid}/templates");
    assert_eq!(
        get(&e, &e.bob, &format!("{t}/issues/Bug")).await["content"],
        "text"
    );
    for uri in [
        format!("{t}/merge_requests"),
        format!("{t}/merge_requests/Fix"),
    ] {
        assert_eq!(
            status(&e, &e.bob, Method::GET, &uri, Value::Null).await,
            403
        );
        assert_eq!(
            status(&e, &e.carol, Method::GET, &uri, Value::Null).await,
            200
        );
    }
}

#[tokio::test]
async fn label_counts_cover_what_the_caller_sees() {
    let e = env().await;
    let g = group(&e, &e.alice, "acme", None, "public").await;
    let gid = &g["id"];
    let mut ids = vec![];
    for (n, v) in [("open", "public"), ("secret", "private")] {
        let p = ok(
            &e.app,
            &e.alice,
            Method::POST,
            "/api/v4/projects",
            json!({"name": n, "namespace_id": gid, "visibility": v}),
        )
        .await;
        ids.push(p["id"].as_i64().unwrap());
    }
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/groups/{gid}/labels"),
        json!({"name": "bug", "color": "#ff0000"}),
    )
    .await;
    for p in &ids {
        issue(&e, &e.alice, *p, json!({"title": "i", "labels": "bug"})).await;
    }
    let of_group = format!("/api/v4/groups/{gid}/labels/bug");
    assert_eq!(get(&e, &e.alice, &of_group).await["open_issues_count"], 2);
    assert_eq!(get(&e, &e.bob, &of_group).await["open_issues_count"], 1);
    let of_project = format!("/api/v4/projects/{}/labels/bug", ids[0]);
    assert_eq!(get(&e, &e.bob, &of_project).await["open_issues_count"], 1);
}

#[tokio::test]
async fn private_groups_stay_private_in_approval_rules_and_code_owners() {
    let e = env().await;
    let g = group(&e, &e.alice, "hidden", None, "private").await;
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/groups/{}/members", g["id"]),
        json!({"user_id": e.carol.id, "access_level": 30}),
    )
    .await;
    let pid = project(&e, &e.bob, "public", true).await;
    let rules = format!("/api/v4/projects/{pid}/approval_rules");
    let body = json!({"name": "r", "approvals_required": 1, "group_ids": [g["id"]]});
    assert_eq!(
        status(&e, &e.bob, Method::POST, &rules, body.clone()).await,
        404
    );
    // A rule that has the group already (from a Maintainer who sees it) keeps it, hidden.
    member(&e, &e.bob, pid, &e.alice, 40).await;
    let r = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &rules,
        json!({"name": "s", "approvals_required": 1, "group_ids": [g["id"]]}),
    )
    .await;
    assert_eq!(r["eligible_approvers"].as_array().unwrap().len(), 2);
    let one = format!("{rules}/{}", r["id"]);
    let seen = ok(&e.app, &e.bob, Method::PUT, &one, body).await;
    assert_eq!(
        (
            &seen["groups"],
            &seen["eligible_approvers"],
            &seen["contains_hidden_groups"]
        ),
        (&json!([]), &json!([]), &json!(true))
    );
    put_file(
        &e,
        &e.bob,
        pid,
        "main",
        "CODEOWNERS",
        "*.md @hidden\n*.rs @bob\n",
        None,
    )
    .await;
    let owners = format!("/-/projects/{pid}/code_owners?path=");
    let md = format!("{owners}a.md");
    assert_eq!(
        get(&e, &e.bob, &md).await["sections"][0]["users"],
        json!([])
    );
    assert_eq!(
        get(&e, &e.alice, &md).await["sections"][0]["users"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        get(&e, &e.bob, &format!("{owners}a.rs")).await["sections"][0]["users"][0]["username"],
        "bob"
    );
    // The rule ends with the group, and its id is not used again.
    ok(
        &e.app,
        &e.alice,
        Method::DELETE,
        &format!("/api/v4/groups/{}", g["id"]),
        Value::Null,
    )
    .await;
    assert_eq!(
        count(
            &e,
            "SELECT COUNT(*) FROM approval_rule_groups WHERE group_id != ?",
            0
        )
        .await,
        0
    );
    let next = group(&e, &e.bob, "next", None, "private").await;
    assert!(next["id"].as_i64() > g["id"].as_i64());
}

#[tokio::test]
async fn project_snippets_stay_with_the_project() {
    let e = env().await;
    let pid = project(&e, &e.alice, "public", false).await;
    member(&e, &e.alice, pid, &e.bob, 20).await;
    let base = format!("/api/v4/projects/{pid}/snippets");
    let s = ok(
        &e.app,
        &e.bob,
        Method::POST,
        &base,
        json!({"title": "t", "visibility": "private", "files": [{"file_path": "a", "content": "x"}]}),
    )
    .await;
    let one = format!("{base}/{}", s["id"]);
    let edit = json!({"title": "u"});
    assert_eq!(
        status(&e, &e.bob, Method::PUT, &one, edit.clone()).await,
        200
    );
    ok(
        &e.app,
        &e.alice,
        Method::DELETE,
        &format!("/api/v4/projects/{pid}/members/{}", e.bob.id),
        Value::Null,
    )
    .await;
    assert_eq!(
        status(&e, &e.bob, Method::GET, &one, Value::Null).await,
        404
    );
    assert_eq!(get(&e, &e.bob, &base).await, json!([]));
    sql(
        &e,
        "UPDATE snippets SET visibility = 'public' WHERE id > ?",
        &[0],
    )
    .await;
    assert_eq!(
        status(&e, &e.bob, Method::GET, &one, Value::Null).await,
        200
    );
    assert_eq!(status(&e, &e.bob, Method::PUT, &one, edit).await, 403);
    assert_eq!(
        status(&e, &e.bob, Method::DELETE, &one, Value::Null).await,
        403
    );
}

#[tokio::test]
async fn paths_and_visibility_follow_the_group() {
    let e = env().await;
    let g = group(&e, &e.alice, "acme", None, "private").await;
    let sub = group(&e, &e.alice, "sub", g["id"].as_i64(), "private").await;
    let p = ok(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/projects",
        json!({"name": "app", "namespace_id": g["id"]}),
    )
    .await;
    let (pu, gu) = (
        format!("/api/v4/projects/{}", p["id"]),
        format!("/api/v4/groups/{}", sub["id"]),
    );
    for (uri, body) in [
        (&gu, json!({"path": "App"})),
        (&pu, json!({"path": "SUB"})),
        (&pu, json!({"visibility": "public"})),
    ] {
        assert_eq!(
            status(&e, &e.alice, Method::PUT, uri, body.clone()).await,
            400,
            "{uri} {body}"
        );
    }
    ok(&e.app, &e.alice, Method::PUT, &gu, json!({"path": "lib"})).await;
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &pu,
        json!({"path": "sub", "visibility": "private"}),
    )
    .await;
}

// ---- Protected branches and CI ----

#[tokio::test]
async fn protected_branch_jobs_need_the_branch_rights() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, pid, &e.bob, 30).await;
    put_file(&e, &e.alice, pid, "main", CI, "build:\n  script: x\ndeploy:\n  script: x\n  environment: { name: prod, on_stop: stop }\nstop:\n  script: x\n  when: manual\n  environment: { name: prod, action: stop }\n", None).await;
    sql(&e, "UPDATE protected_branches SET push_access_level = 0, merge_access_level = 40 WHERE project_id = ?", &[pid]).await;
    let base = format!("/api/v4/projects/{pid}");
    let new = format!("{base}/pipeline");
    assert_eq!(
        status(&e, &e.bob, Method::POST, &new, json!({"ref": "main"})).await,
        403,
        "'No one' is not 'anyone'"
    );
    let pl = pipelines(&e, pid).await[0]["id"].as_i64().unwrap();
    finish(&e, pl, "build", "failed").await;
    let jobs = ci_jobs(&e, pl).await;
    let id = |n: &str| jobs.iter().find(|j| j.name == n).unwrap().id;
    let schedule = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("{base}/pipeline_schedules"),
        json!({"description": "s", "ref": "main", "cron": "0 4 * * *"}),
    )
    .await;
    sql(
        &e,
        "UPDATE deployments SET status = 'success' WHERE project_id = ?",
        &[pid],
    )
    .await;
    sql(
        &e,
        "UPDATE environments SET state = 'available' WHERE project_id = ?",
        &[pid],
    )
    .await;
    let env_id = count(&e, "SELECT id FROM environments WHERE project_id = ?", pid).await;
    let starts = [
        format!("{base}/jobs/{}/play", id("stop")),
        format!("{base}/jobs/{}/retry", id("build")),
        format!("{base}/pipelines/{pl}/retry"),
        format!("{base}/environments/{env_id}/stop"),
        format!("{base}/pipeline_schedules/{}/play", schedule["id"]),
    ];
    for s in &starts {
        assert_eq!(
            status(&e, &e.bob, Method::POST, s, Value::Null).await,
            403,
            "{s}"
        );
    }
    // With the right to merge there, the same Developer may.
    sql(
        &e,
        "UPDATE protected_branches SET merge_access_level = 30 WHERE project_id = ?",
        &[pid],
    )
    .await;
    for s in [&starts[4], &starts[3], &starts[1]] {
        ok(&e.app, &e.bob, Method::POST, s, Value::Null).await;
    }
    crate::queue::drain(&e.app).await;
    let last = get(
        &e,
        &e.alice,
        &format!("{base}/pipelines/{}", pipelines(&e, pid).await[0]["id"]),
    )
    .await;
    assert_eq!(
        (&last["source"], &last["user"]["username"]),
        (&json!("schedule"), &json!("bob")),
        "a played schedule runs as who played it"
    );
}

#[tokio::test]
async fn jobs_end_with_the_access_of_their_user() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, pid, &e.bob, 30).await;
    branch(&e, &e.bob, pid, "b").await;
    let ci = "a:\n  script: x\n  cache: { key: k, paths: [c], fallback_keys: [f] }\n  environment: { name: rev, on_stop: stop, auto_stop_in: 1 day }\nstop:\n  script: x\n  when: manual\n  environment: { name: rev, action: stop }\n";
    put_file(&e, &e.bob, pid, "b", CI, ci, None).await;
    let pl = pipelines(&e, pid).await[0]["id"].as_i64().unwrap();
    let runner = ok(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/user/runners",
        json!({"runner_type": "project_type", "project_id": pid}),
    )
    .await;
    let request = || async {
        raw(
            &e.app,
            Method::POST,
            "/api/v4/jobs/request",
            &[],
            json!({"token": runner["token"]}),
        )
        .await
    };
    let (s, _, job) = request().await;
    assert_eq!(s, 201);
    assert_eq!(
        (
            &job["cache"][0]["key"],
            &job["cache"][0]["fallback_keys"][0]
        ),
        (&json!("k-non_protected"), &json!("f-non_protected"))
    );
    let token = vec![("job-token", job["token"].as_str().unwrap().to_string())];
    let own = format!("/api/v4/projects/{pid}/repository/tree");
    let read = || async { raw(&e.app, Method::GET, &own, &token, Value::Null).await.0 };
    assert_eq!(read().await, 200);
    finish(&e, pl, "a", "success").await;
    let (_, t) = running_job(&e, pid, &e.bob).await;
    put_file(&e, &e.bob, pid, "b", "y", "1", None).await;
    let queued = pipelines(&e, pid).await[0]["id"].as_i64().unwrap();
    // Bob is removed: the token stops at once, the queued job is not handed out, the running one is
    // canceled, and his stop job does not run for the environment he left.
    ok(
        &e.app,
        &e.alice,
        Method::DELETE,
        &format!("/api/v4/projects/{pid}/members/{}", e.bob.id),
        Value::Null,
    )
    .await;
    let (s, _, _) = raw(
        &e.app,
        Method::GET,
        &own,
        &[("job-token", t.clone())],
        Value::Null,
    )
    .await;
    assert_eq!(s, 401);
    let artifacts = format!("/api/v4/jobs/{}/artifacts", job["id"]);
    let (s, _, _) = raw(
        &e.app,
        Method::GET,
        &artifacts,
        &[("job-token", t)],
        Value::Null,
    )
    .await;
    assert_eq!(s, 401);
    assert_eq!(request().await.0, 204);
    let a = ci_jobs(&e, queued).await.remove(0);
    assert_eq!(a.status, "canceled");
    crate::ci::pipeline::cancel_revoked_jobs(&e.app)
        .await
        .unwrap();
    assert_eq!(
        count(
            &e,
            "SELECT COUNT(*) FROM jobs WHERE project_id = ? AND status = 'running'",
            pid
        )
        .await,
        0
    );
    sql(&e, "UPDATE environments SET state = 'available', auto_stop_at = '2020-01-01' WHERE project_id = ?", &[pid]).await;
    crate::ci::deploy::auto_stop(&e.app).await.unwrap();
    let env = get(
        &e,
        &e.alice,
        &format!("/api/v4/projects/{pid}/environments"),
    )
    .await;
    assert_eq!(env[0]["state"], "stopped");
    assert_eq!(
        count(
            &e,
            "SELECT COUNT(*) FROM jobs WHERE project_id = ? AND name = 'stop' AND status IN ('pending','running')",
            pid
        )
        .await,
        0
    );
    // A job whose user is deleted keeps no token either, while its runner ends it.
    let (id, t) = running_job(&e, pid, &e.alice).await;
    let token = [("job-token", t)];
    assert_eq!(
        raw(&e.app, Method::GET, &own, &token, Value::Null).await.0,
        200
    );
    sql(
        &e,
        "UPDATE jobs SET user_id = NULL, status = 'canceling' WHERE id = ?",
        &[id],
    )
    .await;
    assert_eq!(
        raw(&e.app, Method::GET, &own, &token, Value::Null).await.0,
        401
    );
    // A running job does not outlive its timeout by keeping itself updated.
    let (id, _) = running_job(&e, pid, &e.alice).await;
    sql(
        &e,
        "UPDATE jobs SET started_at = '2020-01-01T00:00:00.000Z' WHERE id = ?",
        &[id],
    )
    .await;
    crate::ci::pipeline::fail_stuck_jobs(&e.app).await.unwrap();
    let j = crate::ci::pipeline::job(&e.app, id).await.unwrap().unwrap();
    assert_eq!(j.status, "failed");
}

#[tokio::test]
async fn job_tokens_reach_nothing_personal() {
    let e = env().await;
    let root = admin(&e, &e.alice).await;
    let pid = project(&e, &root, "private", true).await;
    let i = issue(&e, &root, pid, json!({"title": "t"})).await;
    let note = ok(
        &e.app,
        &root,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues/{}/notes", i["iid"]),
        json!({"body": "mine"}),
    )
    .await;
    pat(&e, &e.bob).await;
    let tid = count(
        &e,
        "SELECT id FROM personal_access_tokens WHERE user_id = ?",
        e.bob.id,
    )
    .await;
    let (_, t) = running_job(&e, pid, &root).await;
    let h = [("job-token", t)];
    let note = format!(
        "/api/v4/projects/{pid}/issues/{}/notes/{}",
        i["iid"], note["id"]
    );
    for (m, uri) in [
        (Method::GET, "/api/v4/personal_access_tokens".to_string()),
        (
            Method::DELETE,
            format!("/api/v4/personal_access_tokens/{tid}"),
        ),
        (Method::GET, "/api/v4/projects".into()),
        (Method::GET, "/api/v4/todos".into()),
        (Method::GET, "/api/v4/runners/all".into()),
        (Method::POST, "/api/v4/projects".into()),
        (Method::PUT, note.clone()),
        (Method::DELETE, note),
        (Method::POST, format!("/api/v4/projects/{pid}/issues")),
    ] {
        let (s, _, _) = raw(&e.app, m.clone(), &uri, &h, json!({"body": "x"})).await;
        assert_eq!(s, 403, "{m} {uri}");
    }
    for uri in [
        format!("/api/v4/projects/{pid}"),
        format!("/api/v4/projects/{pid}/repository/tree"),
    ] {
        assert_eq!(
            raw(&e.app, Method::GET, &uri, &h, Value::Null).await.0,
            200,
            "{uri}"
        );
    }
}

#[tokio::test]
async fn runners_stop_with_the_role_of_whoever_answers_for_them() {
    let e = env().await;
    let g = group(&e, &e.alice, "acme", None, "private").await;
    let members = format!("/api/v4/groups/{}/members", g["id"]);
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &members,
        json!({"user_id": e.bob.id, "access_level": 50}),
    )
    .await;
    let pid = ok(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/projects",
        json!({"name": "p", "namespace_id": g["id"], "initialize_with_readme": true}),
    )
    .await["id"]
        .as_i64()
        .unwrap();
    let r = ok(
        &e.app,
        &e.bob,
        Method::POST,
        "/api/v4/user/runners",
        json!({"runner_type": "group_type", "group_id": g["id"]}),
    )
    .await;
    put_file(
        &e,
        &e.alice,
        pid,
        "main",
        CI,
        "a: { script: x }\nb: { script: x }\n",
        None,
    )
    .await;
    let request = |t: Value| {
        let app = e.app.clone();
        async move {
            raw(
                &app,
                Method::POST,
                "/api/v4/jobs/request",
                &[],
                json!({"token": t}),
            )
            .await
            .0
        }
    };
    assert_eq!(request(r["token"].clone()).await, 201);
    ok(
        &e.app,
        &e.alice,
        Method::DELETE,
        &format!("{members}/{}", e.bob.id),
        Value::Null,
    )
    .await;
    assert_eq!(request(r["token"].clone()).await, 204, "bob is gone");
    let one = format!("/api/v4/runners/{}", r["id"]);
    for u in [&e.bob, &e.carol] {
        assert_eq!(
            status(&e, u, Method::PUT, &one, json!({"paused": true})).await,
            403
        );
        assert_eq!(status(&e, u, Method::DELETE, &one, Value::Null).await, 403);
    }
    // An Owner takes the runner over with a new token, pauses it, deletes it.
    let reset = format!("{one}/reset_authentication_token");
    let t = ok(&e.app, &e.alice, Method::POST, &reset, Value::Null).await;
    assert_eq!(request(r["token"].clone()).await, 403, "the old token");
    assert_eq!(request(t["token"].clone()).await, 201);
    ok(&e.app, &e.alice, Method::PUT, &one, json!({"paused": true})).await;
    ok(&e.app, &e.alice, Method::DELETE, &one, Value::Null).await;
}

#[tokio::test]
async fn a_project_runner_stops_with_whoever_holds_its_token() {
    let e = env().await;
    let first = project(&e, &e.alice, "private", true).await;
    let second = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, first, &e.bob, 40).await;
    let r = ok(
        &e.app,
        &e.bob,
        Method::POST,
        "/api/v4/user/runners",
        json!({"runner_type": "project_type", "project_id": first}),
    )
    .await;
    let enable = format!("/api/v4/projects/{second}/runners");
    let b = json!({"runner_id": r["id"]});
    ok(&e.app, &e.alice, Method::POST, &enable, b).await;
    let ci = "a: { script: x }\nb: { script: x }\n";
    put_file(&e, &e.alice, second, "main", CI, ci, None).await;
    let request = async |t: &Value| {
        let b = json!({"token": t});
        raw(&e.app, Method::POST, "/api/v4/jobs/request", &[], b)
            .await
            .0
    };
    assert_eq!(request(&r["token"]).await, 201);
    let uri = format!("/api/v4/projects/{first}/members/{}", e.bob.id);
    ok(&e.app, &e.alice, Method::DELETE, &uri, Value::Null).await;
    assert_eq!(
        request(&r["token"]).await,
        204,
        "alice enabled it, bob has it"
    );
    let uri = format!("/api/v4/runners/{}/reset_authentication_token", r["id"]);
    let t = ok(&e.app, &e.alice, Method::POST, &uri, Value::Null).await;
    assert_eq!(request(&t["token"]).await, 201);
}

#[tokio::test]
async fn a_fork_branch_moved_from_its_merge_request_runs_as_the_author() {
    let e = env().await;
    let pid = project(&e, &e.alice, "public", true).await;
    let uri = format!("/api/v4/projects/{pid}/fork");
    let b = json!({"name": "f", "path": "f"});
    let fork = ok(&e.app, &e.bob, Method::POST, &uri, b).await["id"]
        .as_i64()
        .unwrap();
    crate::queue::drain(&e.app).await;
    let ci = "a: { script: x }\nb:\n  script: x\n  rules: [ { if: $CI_PIPELINE_SOURCE == \"merge_request_event\" } ]\n";
    put_file(&e, &e.bob, fork, "s", CI, ci, Some("main")).await;
    let uri = format!("/api/v4/projects/{fork}/merge_requests");
    let b = json!({"source_branch": "s", "target_branch": "main", "target_project_id": pid, "title": "t", "allow_collaboration": true});
    let m = ok(&e.app, &e.bob, Method::POST, &uri, b).await;
    put_file(&e, &e.alice, pid, "main", "new", "1", None).await;
    let before = pipelines(&e, fork).await.len();
    let one = format!("/api/v4/projects/{pid}/merge_requests/{}", m["iid"]);
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("{one}/rebase"),
        Value::Null,
    )
    .await;
    crate::queue::drain(&e.app).await;
    assert_ne!(get(&e, &e.alice, &one).await["sha"], m["sha"], "rebased");
    assert_eq!(pipelines(&e, fork).await.len(), before + 2);
    // An administrator's rights would be everybody's.
    assert_eq!(
        count(
            &e,
            "SELECT COUNT(*) FROM jobs WHERE project_id = ?1 AND (user_id IS NULL OR user_id != (SELECT author_id FROM merge_requests LIMIT 1))",
            fork
        )
        .await,
        0
    );
}

#[tokio::test]
async fn fork_pipelines_run_as_the_author() {
    let e = env().await;
    let pid = project(&e, &e.alice, "public", true).await;
    let fork = ok(
        &e.app,
        &e.bob,
        Method::POST,
        &format!("/api/v4/projects/{pid}/fork"),
        json!({"name": "f", "path": "f"}),
    )
    .await["id"]
        .as_i64()
        .unwrap();
    crate::queue::drain(&e.app).await;
    let ci =
        "a:\n  script: x\n  rules: [ { if: $CI_PIPELINE_SOURCE == \"merge_request_event\" } ]\n";
    put_file(&e, &e.bob, fork, "s", CI, ci, Some("main")).await;
    let m = ok(
        &e.app,
        &e.bob,
        Method::POST,
        &format!("/api/v4/projects/{fork}/merge_requests"),
        json!({"source_branch": "s", "target_branch": "main", "target_project_id": pid, "title": "t"}),
    )
    .await;
    let uri = format!(
        "/api/v4/projects/{pid}/merge_requests/{}/pipelines",
        m["iid"]
    );
    let pl = ok(&e.app, &e.alice, Method::POST, &uri, Value::Null).await;
    let who = |id: Value| {
        count(
            &e,
            "SELECT user_id FROM jobs WHERE pipeline_id = ?",
            id.as_i64().unwrap(),
        )
    };
    assert_eq!(who(pl["id"].clone()).await, e.bob.id);
    sql(
        &e,
        "UPDATE users SET state = 'blocked' WHERE id = ?",
        &[e.bob.id],
    )
    .await;
    assert_eq!(
        status(&e, &e.alice, Method::POST, &uri, Value::Null).await,
        403
    );
}

#[tokio::test]
async fn a_tag_does_not_stand_in_for_a_branch() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, pid, &e.bob, 30).await;
    put_file(
        &e,
        &e.alice,
        pid,
        "main",
        CI,
        "build: { script: x }\n",
        None,
    )
    .await;
    let mut ids = vec![];
    for r in ["branch", "tag"] {
        if r == "tag" {
            let uri = format!("/api/v4/projects/{pid}/repository/tags?tag_name=main&ref=main");
            ok(&e.app, &e.bob, Method::POST, &uri, Value::Null).await;
        }
        let pl = pipelines(&e, pid).await[0]["id"].as_i64().unwrap();
        let j = ci_jobs(&e, pl).await.remove(0);
        let file = crate::ci::pipeline::artifact_path(&e.app, pid, j.id);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, r).unwrap();
        sqlx::query("INSERT INTO job_artifacts (job_id, project_id, file_type, file_format, filename, size, created_at) VALUES (?, ?, 'archive', 'zip', ?, ?, '')")
            .bind(j.id).bind(pid).bind(format!("{r}.zip")).bind(r.len() as i64)
            .execute(&e.app.db).await.unwrap();
        finish(&e, pl, "build", "success").await;
        ids.push(pl);
    }
    assert_ne!(ids[0], ids[1]);
    let r = call(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/jobs/artifacts/main/download?job=build"),
        Value::Null,
    )
    .await;
    let name = r.headers["content-disposition"].to_str().unwrap();
    assert!(name.contains("branch.zip"), "{name}");
    let uri = format!("/api/v4/projects/{pid}/pipelines/latest?ref=main");
    assert_eq!(get(&e, &e.alice, &uri).await["id"], ids[0]);
}

// ---- Merge requests ----

#[tokio::test]
async fn approvals_and_auto_merge_do_not_outlive_what_was_agreed() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    for u in [&e.bob, &e.carol] {
        member(&e, &e.alice, pid, u, 30).await;
    }
    let base = format!("/api/v4/projects/{pid}");
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &base,
        json!({"approvals_before_merge": 1, "merge_requests_author_approval": true}),
    )
    .await;
    branch(&e, &e.bob, pid, "s").await;
    branch(&e, &e.bob, pid, "other").await;
    put_file(&e, &e.bob, pid, "s", "x", "1", None).await;
    let m = mr(&e, &e.bob, pid, "s").await;
    let one = format!("{base}/merge_requests/{}", m["iid"]);
    let approve = format!("{one}/approve");
    let approved =
        || async { get(&e, &e.alice, &format!("{one}/approvals")).await["approved"].clone() };
    // The author's own approval ends with the setting that allowed it.
    ok(&e.app, &e.bob, Method::POST, &approve, Value::Null).await;
    assert_eq!(approved().await, true);
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &base,
        json!({"merge_requests_author_approval": false}),
    )
    .await;
    assert_eq!(approved().await, false);
    // Another's ends when they lose their role...
    ok(&e.app, &e.carol, Method::POST, &approve, Value::Null).await;
    assert_eq!(approved().await, true);
    let role = format!("{base}/members/{}", e.carol.id);
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &role,
        json!({"access_level": 20}),
    )
    .await;
    assert_eq!(approved().await, false);
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &role,
        json!({"access_level": 30}),
    )
    .await;
    assert_eq!(approved().await, true);
    // ...and when the head moves while the merge request is closed.
    let state = |s: &'static str| ok(&e.app, &e.bob, Method::PUT, &one, json!({"state_event": s}));
    state("close").await;
    state("reopen").await;
    assert_eq!(approved().await, true, "nothing was pushed");
    state("close").await;
    put_file(&e, &e.bob, pid, "s", "x", "2", None).await;
    state("reopen").await;
    assert_eq!(approved().await, false);
    // ...or is found moved by the merge itself, before the push is processed.
    ok(&e.app, &e.carol, Method::POST, &approve, Value::Null).await;
    sql(
        &e,
        "UPDATE merge_requests SET head_sha = '0000000000000000000000000000000000000001' WHERE project_id = ?",
        &[pid],
    )
    .await;
    let merge = format!("{one}/merge");
    assert_eq!(
        status(&e, &e.alice, Method::PUT, &merge, json!({})).await,
        405
    );
    assert_eq!(approved().await, false);
    // An auto-merge is for the target it was set on.
    put_file(&e, &e.bob, pid, "s", CI, "a: { script: x }\n", None).await;
    ok(&e.app, &e.carol, Method::POST, &approve, Value::Null).await;
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &merge,
        json!({"auto_merge": true}),
    )
    .await;
    let waiting =
        || async { get(&e, &e.alice, &one).await["merge_when_pipeline_succeeds"].clone() };
    assert_eq!(waiting().await, true);
    ok(
        &e.app,
        &e.bob,
        Method::PUT,
        &one,
        json!({"target_branch": "other"}),
    )
    .await;
    assert_eq!(waiting().await, false);
    assert_eq!(
        status(
            &e,
            &e.alice,
            Method::PUT,
            &merge,
            json!({"__target_branch": "main"})
        )
        .await,
        409
    );
}

#[tokio::test]
async fn conflict_commands_quote_branch_names() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let name = "a$(id)'b";
    put_file(&e, &e.alice, pid, "main", "x", "1", None).await;
    put_file(&e, &e.alice, pid, name, "x", "2", Some("main")).await;
    put_file(&e, &e.alice, pid, "main", "x", "3", None).await;
    let m = mr(&e, &e.alice, pid, name).await;
    let c = get(
        &e,
        &e.alice,
        &format!("/-/projects/{pid}/merge_requests/{}/conflicts", m["iid"]),
    )
    .await;
    let c = c["commands"].as_str().unwrap();
    assert!(c.contains(r"git checkout 'a$(id)'\''b'"), "{c}");
    assert!(c.ends_with(r"git push origin 'a$(id)'\''b'"), "{c}");
}

// ---- Mirrors, webhooks, packages, LFS ----

#[tokio::test]
async fn mirrors_stop_when_disabled_or_orphaned() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, pid, &e.bob, 40).await;
    let now = crate::db::now();
    let mid: i64 = sqlx::query_scalar("INSERT INTO remote_mirrors (project_id, url, enabled, created_at, created_by_id) VALUES (?, 'https://127.0.0.1/x.git', 0, ?, ?) RETURNING id")
        .bind(pid).bind(&now).bind(e.bob.id)
        .fetch_one(&e.app.db).await.unwrap();
    let uri = format!("/api/v4/projects/{pid}/remote_mirrors/{mid}");
    let run = |manual: bool| {
        let app = e.app.clone();
        async move {
            let p = json!({"mirror_id": mid, "manual": manual});
            super::mirrors::push_job(&app, &p).await.unwrap()
        }
    };
    run(false).await;
    assert_eq!(get(&e, &e.alice, &uri).await["update_status"], "none");
    run(true).await;
    let m = get(&e, &e.alice, &uri).await;
    assert_eq!(m["update_status"], "failed");
    assert!(
        m["last_error"].as_str().unwrap().contains("loopback"),
        "{m}"
    );
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &uri,
        json!({"enabled": true}),
    )
    .await;
    sql(
        &e,
        "UPDATE remote_mirrors SET created_by_id = ?",
        &[e.bob.id],
    )
    .await;
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/members/{}", e.bob.id),
        json!({"access_level": 30}),
    )
    .await;
    run(false).await;
    let m = get(&e, &e.alice, &uri).await;
    assert_eq!(m["enabled"], false);
    assert!(
        m["last_error"]
            .as_str()
            .unwrap()
            .contains("save the mirror again"),
        "{m}"
    );
    // The pull side: off means off, and who set it up must still be a Maintainer.
    let pull = format!("/api/v4/projects/{pid}/mirror/pull");
    sqlx::query("UPDATE projects SET pull_mirror_url = 'https://127.0.0.1/x.git', pull_mirror_user_id = ? WHERE id = ?")
        .bind(e.bob.id).bind(pid).execute(&e.app.db).await.unwrap();
    let job = json!({"project_id": pid});
    super::mirrors::pull_job(&e.app, &job).await.unwrap();
    assert_eq!(get(&e, &e.alice, &pull).await["update_status"], "none");
    sql(
        &e,
        "UPDATE projects SET pull_mirror_enabled = 1 WHERE id = ?",
        &[pid],
    )
    .await;
    super::mirrors::pull_job(&e.app, &job).await.unwrap();
    let m = get(&e, &e.alice, &pull).await;
    assert_eq!(
        (&m["enabled"], &m["update_status"]),
        (&json!(false), &json!("failed"))
    );
}

#[tokio::test]
async fn a_webhook_secret_does_not_follow_a_new_url() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    let base = format!("/api/v4/projects/{pid}/hooks");
    let h = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &base,
        json!({"url": "https://a.example/x", "token": "s3cret"}),
    )
    .await;
    let one = format!("{base}/{}", h["id"]);
    let has = || {
        count(
            &e,
            "SELECT token_enc IS NOT NULL FROM webhooks WHERE project_id = ?",
            pid,
        )
    };
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &one,
        json!({"url": "https://a.example/x", "push_events": false}),
    )
    .await;
    assert_eq!(has().await, 1);
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &one,
        json!({"url": "https://evil.example/x"}),
    )
    .await;
    assert_eq!(has().await, 0);
}

#[tokio::test]
async fn lfs_objects_are_linked_only_for_readers() {
    let e = env().await;
    let secret = project(&e, &e.alice, "private", true).await;
    let own = project(&e, &e.bob, "private", true).await;
    let (sp, op) = (
        path_of(&e, &e.alice, secret).await,
        path_of(&e, &e.bob, own).await,
    );
    let (at, bt) = (pat(&e, &e.alice).await, pat(&e, &e.bob).await);
    let data = b"top secret".to_vec();
    let oid = crypto::sha256_hex(&data);
    let put = format!("/{sp}.git/gitlab-lfs/objects/{oid}/{}", data.len());
    let (s, _) = basic(&e, "alice", &at, Method::PUT, &put, data.clone(), "x/y").await;
    assert_eq!(s, 200);
    let batch = |op: &str| {
        json!({"operation": op, "objects": [{"oid": oid, "size": data.len()}]})
            .to_string()
            .into_bytes()
    };
    let up = format!("/{op}.git/info/lfs/objects/batch");
    let ask = || {
        basic(
            &e,
            "bob",
            &bt,
            Method::POST,
            &up,
            batch("upload"),
            "application/json",
        )
    };
    let v: Value = serde_json::from_slice(&ask().await.1).unwrap();
    assert!(
        v["objects"][0]["actions"]["upload"].is_object(),
        "the content must be sent: {v}"
    );
    let download = format!("/{op}.git/gitlab-lfs/objects/{oid}");
    let (s, _) = basic(&e, "bob", &bt, Method::GET, &download, vec![], "").await;
    assert_eq!(s, 404);
    // A Guest reads the wiki, not the project's objects through it.
    member(&e, &e.alice, secret, &e.bob, 10).await;
    let wiki = format!("/{sp}.wiki.git/gitlab-lfs/objects/{oid}");
    let (s, _) = basic(&e, "bob", &bt, Method::GET, &wiki, vec![], "").await;
    assert_eq!(s, 403);
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{secret}/members/{}", e.bob.id),
        json!({"access_level": 20}),
    )
    .await;
    let v: Value = serde_json::from_slice(&ask().await.1).unwrap();
    assert!(v["objects"][0]["actions"].is_null(), "shared: {v}");
    let (s, got) = basic(&e, "bob", &bt, Method::GET, &download, vec![], "").await;
    assert_eq!((s, got), (StatusCode::OK, data));
}

// ---- Accounts ----

pub(super) mod opaque {
    use opaque_ke::{
        ClientLogin, ClientLoginFinishParameters, ClientRegistration,
        ClientRegistrationFinishParameters, CredentialResponse, RegistrationResponse,
    };
    use rand::rngs::OsRng;

    use crate::auth::opaque::Suite;
    use crate::crypto::{b64url, b64url_decode};
    use crate::state::AppState;

    /// The password record of `user_id` for `password`.
    pub fn record(app: &AppState, user_id: i64, password: &str) -> Vec<u8> {
        let c = ClientRegistration::<Suite>::start(&mut OsRng, password.as_bytes()).unwrap();
        let r = app
            .opaque
            .register_start(&user_id.to_string(), &b64url(&c.message.serialize()))
            .unwrap();
        let r = RegistrationResponse::deserialize(&b64url_decode(&r).unwrap()).unwrap();
        let f = c
            .state
            .finish(
                &mut OsRng,
                password.as_bytes(),
                r,
                ClientRegistrationFinishParameters::default(),
            )
            .unwrap();
        app.opaque
            .register_finish(&b64url(&f.message.serialize()))
            .unwrap()
    }

    pub struct Login(ClientLogin<Suite>, String);

    pub fn start(password: &str) -> (Login, String) {
        let c = ClientLogin::<Suite>::start(&mut OsRng, password.as_bytes()).unwrap();
        (
            Login(c.state, password.into()),
            b64url(&c.message.serialize()),
        )
    }

    /// None when the password is wrong (the client notices first).
    pub fn finish(l: Login, response: &str) -> Option<String> {
        let r = CredentialResponse::deserialize(&b64url_decode(response)?).ok()?;
        let f =
            l.0.finish(
                &mut OsRng,
                l.1.as_bytes(),
                r,
                ClientLoginFinishParameters::default(),
            )
            .ok()?;
        Some(b64url(&f.message.serialize()))
    }
}

pub(super) async fn set_password(e: &Env, u: &User, password: &str) {
    sqlx::query(
        "INSERT OR REPLACE INTO opaque_records (user_id, record, created_at) VALUES (?, ?, '')",
    )
    .bind(u.id)
    .bind(opaque::record(&e.app, u.id, password))
    .execute(&e.app.db)
    .await
    .unwrap();
}

/// The first step of a sign-in: (login id, finish message).
pub(super) async fn login_start(e: &Env, u: &User, password: &str) -> (Value, String) {
    let (l, m) = opaque::start(password);
    let (s, _, v) = raw(
        &e.app,
        Method::POST,
        "/-/auth/opaque/login/start",
        &[],
        json!({"username": u.username, "startLoginRequest": m}),
    )
    .await;
    assert_eq!(s, 200);
    let f = opaque::finish(l, v["loginResponse"].as_str().unwrap()).expect("the right password");
    (v["login_id"].clone(), f)
}

/// Cookie and CSRF headers of a new session of `u`.
pub(super) async fn session(e: &Env, u: &User, stage: &str) -> Vec<(&'static str, String)> {
    let t = crate::auth::create_session(&e.app, u.id, stage, [127, 0, 0, 1].into(), None)
        .await
        .unwrap();
    vec![
        ("cookie", format!("{}={t}", crate::auth::SESSION_COOKIE)),
        ("x-csrf-token", crate::auth::csrf_for(&e.app, &t)),
    ]
}

#[tokio::test]
async fn a_reset_takes_back_everything() {
    let e = env().await;
    set_password(&e, &e.alice, "old").await;
    let (id, f) = login_start(&e, &e.alice, "old").await;
    let (id2, f2) = login_start(&e, &e.alice, "old").await;
    let finish = |id: Value, f: String| {
        let app = e.app.clone();
        async move {
            let b = json!({"login_id": id, "finishLoginRequest": f});
            raw(&app, Method::POST, "/-/auth/opaque/login/finish", &[], b)
                .await
                .0
        }
    };
    assert_eq!(finish(id, f).await, 200);
    let t = pat(&e, &e.alice).await;
    let me = |t: String| {
        let app = e.app.clone();
        async move {
            raw(
                &app,
                Method::GET,
                "/api/v4/user",
                &[("private-token", t)],
                Value::Null,
            )
            .await
            .0
        }
    };
    assert_eq!(me(t.clone()).await, 200);
    let link = crate::auth::routes::new_enrollment_link(&e.app, e.alice.id, "reset")
        .await
        .unwrap();
    // The upload the browser sends is the record the server stores.
    let record = crypto::b64url(&opaque::record(&e.app, e.alice.id, "new"));
    let (s, _, v) = raw(
        &e.app,
        Method::POST,
        "/-/auth/opaque/register/finish",
        &[],
        json!({"token": link, "registrationRecord": record}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        finish(id2, f2).await,
        401,
        "a sign-in started with the old password"
    );
    assert_eq!(me(t).await, 401, "tokens end with a reset");
    let (id, f) = login_start(&e, &e.alice, "new").await;
    assert_eq!(finish(id, f).await, 200);
}

#[tokio::test]
async fn second_factor_guesses_are_limited_per_account() {
    let e = env().await;
    set_password(&e, &e.alice, "pw").await;
    let codes = crate::auth::totp::new_recovery_codes(&e.app, e.alice.id)
        .await
        .unwrap();
    crate::auth::totp::setup(&e.app, e.alice.id).await.unwrap();
    sql(
        &e,
        "UPDATE totp_secrets SET enabled = 1 WHERE user_id = ?",
        &[e.alice.id],
    )
    .await;
    let guess = |code: String| {
        let e = &e;
        async move {
            let h = session(e, &e.alice, "mfa").await;
            raw(
                &e.app,
                Method::POST,
                "/-/auth/mfa/totp",
                &h,
                json!({"code": code}),
            )
            .await
            .0
        }
    };
    assert_eq!(guess(codes[0].clone()).await, 200);
    for _ in 0..10 {
        assert_eq!(guess("nope".into()).await, 401);
    }
    // The right password does not start the count again.
    let (id, f) = login_start(&e, &e.alice, "pw").await;
    let b = json!({"login_id": id, "finishLoginRequest": f});
    let (s, _, _) = raw(&e.app, Method::POST, "/-/auth/opaque/login/finish", &[], b).await;
    assert_eq!(s, 200);
    assert_eq!(guess(codes[1].clone()).await, 429);
}

#[tokio::test]
async fn failed_git_logins_do_not_lock_the_account_named() {
    let e = env().await;
    set_password(&e, &e.alice, "pw").await;
    let pid = project(&e, &e.alice, "private", true).await;
    let path = path_of(&e, &e.alice, pid).await;
    let uri = format!("/{path}.git/info/refs?service=git-upload-pack");
    for _ in 0..12 {
        let (s, _) = basic(&e, "alice", "garbage", Method::GET, &uri, vec![], "").await;
        assert_eq!(s, 401);
    }
    let t = pat(&e, &e.alice).await;
    let (s, _) = basic(&e, "alice", &t, Method::GET, &uri, vec![], "").await;
    assert_eq!(s, 200);
    login_start(&e, &e.alice, "pw").await;
}

#[tokio::test]
async fn credentials_change_only_after_a_recent_proof() {
    let e = env().await;
    set_password(&e, &e.alice, "pw").await;
    admin(&e, &e.alice).await;
    let h = session(&e, &e.alice, "full").await;
    let post = |uri: &'static str, b: Value| {
        let (app, h) = (e.app.clone(), h.clone());
        async move { raw(&app, Method::POST, uri, &h, b).await }
    };
    let token = json!({"name": "t", "scopes": ["api"]});
    assert_eq!(post("/-/profile/tokens", token.clone()).await.0, 201);
    sql(
        &e,
        "UPDATE sessions SET reauth_at = '2020-01-01T00:00:00.000Z' WHERE user_id = ?",
        &[e.alice.id],
    )
    .await;
    for uri in [
        "/-/profile/tokens",
        "/-/profile/totp/setup",
        "/-/profile/totp/enable",
        "/-/profile/totp/disable",
        "/-/profile/recovery_codes",
        "/-/profile/passkeys/start",
        "/-/profile/password/start",
        "/-/profile/password/finish",
        "/-/auth/oidc/x/link",
        "/-/admin/users",
        "/-/admin/users/1/reset_link",
    ] {
        let (s, _, v) = post(uri, token.clone()).await;
        assert_eq!((s, &v["error"]), (403, &json!("reauth_required")), "{uri}");
    }
    // Somebody else's password, or a wrong code, proves nothing.
    set_password(&e, &e.bob, "pw").await;
    let (id, f) = login_start(&e, &e.bob, "pw").await;
    let b = json!({"login_id": id, "finishLoginRequest": f});
    assert_eq!(post("/-/profile/reauth", b).await.0, 401);
    assert_eq!(
        post("/-/profile/reauth", json!({"code": "123456"})).await.0,
        401
    );
    assert_eq!(post("/-/profile/tokens", token.clone()).await.0, 403);
    let (id, f) = login_start(&e, &e.alice, "pw").await;
    let b = json!({"login_id": id, "finishLoginRequest": f});
    assert_eq!(post("/-/profile/reauth", b).await.0, 204);
    assert_eq!(post("/-/profile/tokens", token).await.0, 201);
    // Enabling what is enabled would be a way to guess codes.
    assert_eq!(post("/-/profile/totp/setup", json!({})).await.0, 200);
    let code = json!({"code": "123456"});
    assert_eq!(post("/-/profile/totp/enable", code.clone()).await.0, 400);
    sql(
        &e,
        "UPDATE totp_secrets SET enabled = 1 WHERE user_id = ?",
        &[e.alice.id],
    )
    .await;
    assert_eq!(post("/-/profile/totp/enable", code).await.0, 409);
    assert_eq!(post("/-/profile/totp/disable", json!({})).await.0, 204);
    // Recovery codes end with the last second factor.
    assert_eq!(post("/-/profile/recovery_codes", json!({})).await.0, 200);
    sqlx::query("INSERT INTO webauthn_credentials (user_id, cred_id, name, passkey, created_at) VALUES (?, x'00', 'k', '{}', '')")
        .bind(e.alice.id).execute(&e.app.db).await.unwrap();
    let k = count(
        &e,
        "SELECT id FROM webauthn_credentials WHERE user_id = ?",
        e.alice.id,
    )
    .await;
    let uri = format!("/-/profile/passkeys/{k}");
    let (s, _, _) = raw(&e.app, Method::DELETE, &uri, &h, Value::Null).await;
    assert_eq!(s, 204);
    assert_eq!(
        count(
            &e,
            "SELECT COUNT(*) FROM recovery_codes WHERE user_id = ?",
            e.alice.id
        )
        .await,
        0
    );
}

#[tokio::test]
async fn a_verified_claim_confirms_the_address() {
    let e = env().await;
    for u in [&e.alice, &e.bob] {
        let b = json!({"email": "x@example.com"});
        ok(&e.app, u, Method::POST, "/api/v4/user/emails", b).await;
    }
    sqlx::query("INSERT INTO oidc_identities (user_id, provider, issuer, subject, email, created_at) VALUES (?, 'p', 'i', 's', 'X@example.com', '')")
        .bind(e.alice.id)
        .execute(&e.app.db)
        .await
        .unwrap();
    crate::api::identity::confirm_from_oidc(&e.app, e.alice.id)
        .await
        .unwrap();
    let mine = get(&e, &e.alice, "/api/v4/user/emails").await;
    assert!(mine[0]["confirmed_at"].is_string(), "{mine}");
    let theirs = get(&e, &e.bob, "/api/v4/user/emails").await;
    assert_eq!(theirs, json!([]), "nobody else can claim it any more");
}

#[tokio::test]
async fn ids_are_not_used_twice() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let repo = e.app.cfg.repo_path(pid);
    ok(
        &e.app,
        &e.alice,
        Method::DELETE,
        &format!("/api/v4/projects/{pid}"),
        Value::Null,
    )
    .await;
    assert!(repo.exists(), "not purged yet");
    let next = project(&e, &e.bob, "private", false).await;
    assert!(next > pid);
    crate::queue::drain(&e.app).await;
    assert!(!repo.exists() && e.app.cfg.repo_path(next).exists());
    // A restored database may be behind the files: a repository found there is not handed out.
    std::fs::create_dir_all(e.app.cfg.repo_path(next + 1)).unwrap();
    let body = json!({"name": "x"});
    assert_eq!(
        status(&e, &e.bob, Method::POST, "/api/v4/projects", body.clone()).await,
        409
    );
    assert_eq!(
        status(&e, &e.bob, Method::POST, "/api/v4/projects", body).await,
        201
    );
    sql(&e, "DELETE FROM users WHERE id = ?", &[e.carol.id]).await;
    let dave = crate::auth::routes::insert_user(&e.app, "dave", "Dave", false, "active")
        .await
        .unwrap();
    assert!(dave.id > e.carol.id);
}

#[tokio::test]
async fn the_badge_is_for_the_committer_shown_and_the_keys_holder() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let dir = e.app.cfg.data_dir.join("work");
    std::fs::create_dir_all(&dir).unwrap();
    sh(&dir, "ssh-keygen -q -t ed25519 -N '' -C k -f key", &[]);
    let key = std::fs::read_to_string(dir.join("key.pub")).unwrap();
    // Bob registers Alice's public key first; she can still register it, and it counts for her.
    for u in [&e.bob, &e.alice] {
        ok(
            &e.app,
            u,
            Method::POST,
            "/api/v4/user/keys",
            json!({"title": "k", "key": key}),
        )
        .await;
    }
    let twice = json!({"title": "k", "key": key});
    assert_eq!(
        status(&e, &e.alice, Method::POST, "/api/v4/user/keys", twice).await,
        400
    );
    let signing = format!(
        "-c gpg.format=ssh -c user.signingkey={}",
        dir.join("key").display()
    );
    let mail = "alice@users.noreply.git.example.test";
    let sha = signed_commit(&e, pid, &dir, &signing, mail, &[]);
    let badge = |sha: String| {
        let e = &e;
        async move {
            let uri = format!("/-/projects/{pid}/commit_signatures?shas[]={sha}");
            get(e, &e.alice, &uri).await[&sha].clone()
        }
    };
    let b = badge(sha.clone()).await;
    assert_eq!(
        (&b["verification_status"], &b["user"]["username"]),
        (&json!("verified"), &json!("alice"))
    );
    // A second `committer` line with the signer's address: the page shows the first.
    let script = r#"
tree=$(git rev-parse HEAD^{tree})
ident='1700000000 +0000'
{ echo "tree $tree"; echo "author V <victim@example.org> $ident"; echo "committer V <victim@example.org> $ident"
  echo "committer A <alice@users.noreply.git.example.test> $ident"; } > head
{ cat head; echo; echo msg; } > payload
ssh-keygen -q -Y sign -n git -f key payload
{ cat head; printf 'gpgsig '; sed '2,$s/^/ /' payload.sig; echo; echo msg; } > commit
git hash-object -t commit -w --literally --stdin < commit
"#;
    let forged = sh(&dir, script, &[]);
    let bare = e.app.cfg.repo_path(pid);
    sh(
        &dir,
        &format!(
            "mkdir -p {bare}/objects/{a} && cp .git/objects/{a}/{b} {bare}/objects/{a}/",
            bare = bare.display(),
            a = &forged[..2],
            b = &forged[2..]
        ),
        &[],
    );
    e.app.repos.forget(&bare);
    let b = badge(forged).await;
    assert_eq!(
        b["verification_status"], "same_user_different_email",
        "a good signature of Alice's, on a commit that says V: {b}"
    );
}

// ---- Git processes ----

#[tokio::test]
async fn a_stalled_client_gives_git_back() {
    use futures_util::StreamExt;
    let e = env().await;
    let max = e.app.cfg.max_git_processes;
    let mut held = vec![];
    for _ in 0..max - 1 {
        held.push(
            crate::git::cmd::client_permit(&e.app, "ip:a")
                .await
                .unwrap(),
        );
    }
    // The same client waits; another one, and the server itself, still get the last process.
    let again = crate::git::cmd::client_permit(&e.app, "ip:a");
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), again)
            .await
            .is_err()
    );
    let other = crate::git::cmd::client_permit(&e.app, "ip:b")
        .await
        .unwrap();
    drop(held);
    let child = tokio::process::Command::new("yes")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = Box::pin(crate::git::cmd::stream_output(child, false, other));
    assert!(out.next().await.unwrap().is_ok());
    // Reading nothing for longer than the limit (1 s in tests).
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(e.app.git_sem.available_permits(), max);
    let mut last = None;
    while let Some(c) = out.next().await {
        last = Some(c.is_err());
    }
    assert_eq!(last, Some(true), "a cut body ends with an error");
}

#[tokio::test]
async fn a_request_git_stops_reading_ends() {
    let e = env().await;
    let pid = project(&e, &e.alice, "public", true).await;
    let path = path_of(&e, &e.alice, pid).await;
    let t = pat(&e, &e.alice).await;
    let sha = sh(&e.app.cfg.repo_path(pid), "git rev-parse main", &[]);
    let line = |s: String| format!("{:04x}{s}", s.len() + 4);
    // Git answers every `have` as it reads it: its output fills while the request is still coming.
    let body = line(format!("want {sha} multi_ack_detailed\n"))
        + "0000"
        + &line(format!("have {sha}\n")).repeat(20_000);
    let uri = format!("/{path}.git/git-upload-pack");
    let r = basic(
        &e,
        "alice",
        &t,
        Method::POST,
        &uri,
        body.into_bytes(),
        "application/x-git-upload-pack-request",
    );
    tokio::time::timeout(std::time::Duration::from_secs(20), r)
        .await
        .expect("the request ends");
    let all = e
        .app
        .git_sem
        .acquire_many(e.app.cfg.max_git_processes as u32);
    let _all = tokio::time::timeout(std::time::Duration::from_secs(5), all)
        .await
        .expect("git is given back")
        .unwrap();
}

#[tokio::test]
async fn pushes_are_checked_with_the_access_of_now() {
    use crate::git::hooks::{PushCtx, RefUpdate, pre_receive, register_push};
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, pid, &e.bob, 30).await;
    pat(&e, &e.bob).await;
    let tid = count(
        &e,
        "SELECT id FROM personal_access_tokens WHERE user_id = ?",
        e.bob.id,
    )
    .await;
    let ctx = PushCtx {
        project_id: pid,
        user_id: e.bob.id,
        token_id: Some(tid),
        wiki: false,
    };
    let up = [RefUpdate {
        old: crate::git::cmd::ZERO_SHA.into(),
        new: "1".repeat(40),
        refname: "refs/heads/b".into(),
        force: false,
    }];
    assert!(pre_receive(&e.app, &ctx, &up).await.is_ok());
    for (off, on) in [
        (
            "UPDATE personal_access_tokens SET revoked = 1 WHERE user_id = ?",
            "UPDATE personal_access_tokens SET revoked = 0 WHERE user_id = ?",
        ),
        (
            "UPDATE users SET state = 'blocked' WHERE id = ?",
            "UPDATE users SET state = 'active' WHERE id = ?",
        ),
        (
            "UPDATE project_members SET access_level = 20 WHERE user_id = ?",
            "UPDATE project_members SET access_level = 30 WHERE user_id = ?",
        ),
    ] {
        sql(&e, off, &[e.bob.id]).await;
        assert!(pre_receive(&e.app, &ctx, &up).await.is_err(), "{off}");
        let wiki = PushCtx {
            wiki: true,
            ..ctx.clone()
        };
        assert!(pre_receive(&e.app, &wiki, &up).await.is_err(), "{off}");
        sql(&e, on, &[e.bob.id]).await;
    }
    assert!(pre_receive(&e.app, &ctx, &up).await.is_ok());
    // The session of a push ends with its process.
    let t = register_push(ctx);
    let token = t.0.clone();
    assert!(crate::git::hooks::lookup(&token).is_some());
    drop(t);
    assert!(crate::git::hooks::lookup(&token).is_none());
}

#[tokio::test]
async fn recursive_listings_of_deep_trees_are_bounded() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let repo = e.app.cfg.repo_path(pid);
    let script = r#"
blob=$(echo x | git hash-object -w --stdin)
tree=$(printf '100644 blob %s\tf\n' $blob | git mktree)
name=$(printf 'd%.0s' $(seq 200))
i=0; while [ $i -lt 300 ]; do tree=$(printf '040000 tree %s\t%s\n' $tree $name | git mktree); i=$((i+1)); done
git -c user.name=a -c user.email=a@b commit-tree -m m $tree
"#;
    let sha = sh(&repo, script, &[]);
    let id = gix::ObjectId::from_hex(sha.as_bytes()).unwrap();
    let list = e
        .app
        .repos
        .with(repo, move |r| crate::git::repo::tree(r, id, "", true))
        .await
        .unwrap()
        .unwrap();
    assert!(
        list.len() < 30 && list.iter().all(|t| t.path.len() < 4096 + 201),
        "{}",
        list.len()
    );
}

#[tokio::test]
async fn issues_move_many_times_into_the_same_place() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    let mut ids = vec![];
    for i in 0..5 {
        let v = issue(&e, &e.alice, pid, json!({"title": format!("{i}")})).await;
        ids.push((v["iid"].as_i64().unwrap(), v["id"].as_i64().unwrap()));
    }
    let order = || async {
        let uri = format!("/api/v4/projects/{pid}/issues?order_by=relative_position&sort=asc");
        let l = get(&e, &e.alice, &uri).await;
        l.as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].as_i64().unwrap())
            .collect::<Vec<_>>()
    };
    let mut want: Vec<i64> = ids.iter().map(|i| i.1).collect();
    // Always right after the first: every move halves the same gap until it must be made again.
    for k in 0..60 {
        let (iid, id) = ids[1 + k % 4];
        let uri = format!("/api/v4/projects/{pid}/issues/{iid}/reorder");
        let body = if k % 2 == 0 {
            json!({"move_before_id": ids[0].1})
        } else {
            let next = *want.iter().filter(|x| **x != id).nth(1).unwrap();
            json!({"move_after_id": next})
        };
        ok(&e.app, &e.alice, Method::PUT, &uri, body).await;
        want.retain(|x| *x != id);
        want.insert(1, id);
        assert_eq!(order().await, want, "move {k}");
    }
}

#[tokio::test]
async fn downstream_pipelines_are_shown_to_readers_only() {
    let e = env().await;
    let up = project(&e, &e.alice, "public", true).await;
    let down = project(&e, &e.alice, "internal", true).await;
    put_file(&e, &e.alice, down, "main", CI, "a: { script: x }\n", None).await;
    let path = path_of(&e, &e.alice, down).await;
    let ci = format!("t:\n  trigger: {{ project: {path} }}\n");
    put_file(&e, &e.alice, up, "main", CI, &ci, None).await;
    crate::queue::drain(&e.app).await;
    let pl = pipelines(&e, up).await[0]["id"].clone();
    let uri = format!("/api/v4/projects/{up}/pipelines/{pl}/bridges");
    assert!(get(&e, &e.bob, &uri).await[0]["downstream_pipeline"].is_object());
    let mut req = Request::get(&uri).body(Body::empty()).unwrap();
    req.extensions_mut().insert(Auth {
        user: None,
        via: Via::Anonymous,
    });
    let r = crate::server::router(e.app.clone())
        .oneshot(req)
        .await
        .unwrap();
    let b = axum::body::to_bytes(r.into_body(), usize::MAX)
        .await
        .unwrap();
    let v: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(v[0]["name"], "t");
    assert!(v[0]["downstream_pipeline"].is_null(), "{v}");
}

#[tokio::test]
async fn small_bodies_stay_small_and_deep_archives_are_not_listed() {
    let e = env().await;
    let big = json!({"token": "x".repeat(3 << 20)});
    for uri in ["/api/v4/runners/verify", "/api/v4/jobs/request"] {
        let (s, _, _) = raw(&e.app, Method::POST, uri, &[], big.clone()).await;
        assert_eq!(s, 413, "{uri}");
    }
    for uri in ["batch", "verify"] {
        let uri = format!("/a/b.git/info/lfs/objects/{uri}");
        let (s, _, _) = raw(&e.app, Method::POST, &uri, &[], big.clone()).await;
        assert_eq!(s, 413, "{uri}");
    }
    let pid = project(&e, &e.alice, "private", false).await;
    let (id, token) = running_job(&e, pid, &e.alice).await;
    let upload = async |name: String| {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        for n in ["a/b.txt", &name] {
            w.start_file(n, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(b"hello").unwrap();
        }
        // Over 2 MB: artifacts have their own limit.
        w.start_file(
            "pad",
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
        w.write_all(&vec![0; 3 << 20]).unwrap();
        let mut body =
            b"--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.zip\"\r\n\r\n"
                .to_vec();
        body.extend(w.finish().unwrap().into_inner());
        body.extend(b"\r\n--B--\r\n");
        let req = Request::post(format!("/api/v4/jobs/{id}/artifacts"))
            .header("job-token", &token)
            .header("content-type", "multipart/form-data; boundary=B")
            .body(Body::from(body))
            .unwrap();
        crate::server::router(e.app.clone())
            .oneshot(req)
            .await
            .unwrap()
            .status()
    };
    let base = format!("/api/v4/projects/{pid}/jobs/{id}/artifacts");
    let tree = format!("{base}/tree?recursive=true");
    assert_eq!(upload("c".into()).await, 201);
    let l = get(&e, &e.alice, &tree).await;
    let paths: Vec<&str> = l
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["a", "a/b.txt", "c", "pad"]);
    let f = call(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("{base}/a/b.txt"),
        Value::Null,
    )
    .await;
    assert_eq!(
        (f.status.as_u16(), &f.headers["content-length"]),
        (200, &"5".parse().unwrap())
    );
    assert_eq!(upload("d/".repeat(5000) + "x").await, 201);
    assert_eq!(
        status(&e, &e.alice, Method::GET, &tree, Value::Null).await,
        400
    );
    let top = get(&e, &e.alice, &format!("{base}/tree")).await;
    assert_eq!(top.as_array().unwrap().len(), 3, "one level still works");
    // The trace goes on being accepted.
    let req = Request::patch(format!("/api/v4/jobs/{id}/trace"))
        .header("job-token", &token)
        .header("content-range", "0-2")
        .body(Body::from("log"))
        .unwrap();
    let r = crate::server::router(e.app.clone())
        .oneshot(req)
        .await
        .unwrap();
    assert_eq!(r.status(), 202);
}

#[tokio::test]
async fn an_oidc_sign_in_ends_in_the_browser_that_started_it() {
    let e = env().await;
    let pending = |browser: &str| crate::auth::oidc::PendingAuth {
        provider: "idp".into(),
        verifier: openidconnect::PkceCodeVerifier::new("v".repeat(43)),
        nonce: openidconnect::Nonce::new("n".into()),
        redirect: "/".into(),
        link_user_id: None,
        browser: browser.into(),
    };
    let ttl = std::time::Duration::from_secs(60);
    let callback = async |cookie: &str| {
        e.app
            .ephemeral
            .oidc
            .insert("st".into(), pending("mine"), ttl);
        let h = [(
            "cookie",
            format!("{}={cookie}", crate::auth::oidc::BROWSER_COOKIE),
        )];
        let uri = "/-/auth/oidc/idp/callback?state=st&code=c";
        let (s, h, _) = raw(&e.app, Method::GET, uri, &h, Value::Null).await;
        (s, h["location"].to_str().unwrap().to_string())
    };
    assert_eq!(
        callback("other").await,
        (303, "/users/sign_in?error=expired".into())
    );
    // The right browser gets past that check (this instance has no such provider).
    assert_eq!(
        callback("mine").await,
        (303, "/users/sign_in?error=provider".into())
    );
    // Texts from the URL never reach the page.
    let uri = "/-/auth/oidc/idp/callback?error=x&error_description=call+0800";
    let (_, h, _) = raw(&e.app, Method::GET, uri, &[], Value::Null).await;
    assert_eq!(h["location"], "/users/sign_in?error=provider");
}
