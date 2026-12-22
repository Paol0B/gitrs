//! Regression tests for the security review of 2.1: merge gates, commands in text, forks, issues,
//! memberships, identities and sign-in. Those of CI, packages, images and MCP are next to them.

use axum::http::Method;
use serde_json::{Value, json};

use super::security_tests::{opaque, raw, running_job, session, set_password};
use super::tests::*;
use crate::models::User;

async fn get(e: &Env, u: &User, uri: &str) -> (u16, Value) {
    let r = call(&e.app, u, Method::GET, uri, Value::Null).await;
    (r.status.as_u16(), r.json)
}

async fn send(e: &Env, u: &User, m: Method, uri: &str, b: Value) -> (u16, Value) {
    let r = call(&e.app, u, m, uri, b).await;
    (r.status.as_u16(), r.json)
}

async fn anon(e: &Env, uri: &str) -> (u16, Value) {
    let r = raw(&e.app, Method::GET, uri, &[], Value::Null).await;
    (r.0, r.2)
}

/// Is the file on `main`?
async fn on_main(e: &Env, pid: i64, file: &str) -> bool {
    let uri = format!("/api/v4/projects/{pid}/repository/files/{file}?ref=main");
    get(e, &e.alice, &uri).await.0 == 200
}

/// A project of alice where bob is a Developer and only Maintainers push and merge to `main`.
async fn guarded(e: &Env, visibility: &str) -> i64 {
    let pid = project(e, &e.alice, visibility, true).await;
    member(e, &e.alice, pid, &e.bob, 30).await;
    pid
}

async fn fork_of(e: &Env, u: &User, pid: i64) -> i64 {
    let uri = format!("/api/v4/projects/{pid}/fork");
    let f = ok(
        &e.app,
        u,
        Method::POST,
        &uri,
        json!({"path": "forked", "name": "forked"}),
    )
    .await;
    crate::queue::drain(&e.app).await;
    f["id"].as_i64().unwrap()
}

/// A merge request from branch `s` of a fork, with `file` as its change. Returns its URI.
async fn fork_mr(e: &Env, u: &User, fork: i64, pid: i64, file: &str, description: &str) -> String {
    put_file(e, u, fork, "s", file, "1\n", Some("main")).await;
    let b = json!({"source_branch": "s", "target_branch": "main", "target_project_id": pid, "title": "t", "description": description});
    let uri = format!("/api/v4/projects/{fork}/merge_requests");
    let m = ok(&e.app, u, Method::POST, &uri, b).await;
    format!("/api/v4/projects/{pid}/merge_requests/{}", m["iid"])
}

fn mr_uri(pid: i64, m: &Value) -> String {
    format!("/api/v4/projects/{pid}/merge_requests/{}", m["iid"])
}

// ---- Merge gates ----

#[tokio::test]
async fn a_full_ref_name_means_that_ref_only() {
    let e = env().await;
    let pid = guarded(&e, "private").await;
    put_file(&e, &e.bob, pid, "topic", "good.txt", "1\n", Some("main")).await;
    let m = mr(&e, &e.bob, pid, "topic").await;
    let new =
        |name: &str| format!("/api/v4/projects/{pid}/repository/branches?branch={name}&ref=main");
    let (s, _) = send(
        &e,
        &e.bob,
        Method::POST,
        &new("refs/heads/topic"),
        Value::Null,
    )
    .await;
    assert_eq!(s, 400, "a branch named like a full ref");
    // One that is there already (pushed to an older version) changes nothing.
    put_file(&e, &e.bob, pid, "other", "other.txt", "1\n", Some("main")).await;
    let dir = e.app.cfg.repo_path(pid);
    sh(
        &dir,
        "git update-ref refs/heads/refs/heads/topic refs/heads/other",
        &[],
    );
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("{}/merge", mr_uri(pid, &m)),
        json!({}),
    )
    .await;
    assert!(on_main(&e, pid, "good.txt").await);
    assert!(
        !on_main(&e, pid, "other.txt").await,
        "only what was reviewed"
    );
}

#[tokio::test]
async fn approvals_are_for_one_target_branch() {
    let e = env().await;
    let pid = guarded(&e, "private").await;
    member(&e, &e.alice, pid, &e.carol, 30).await;
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}"),
        json!({"approvals_before_merge": 1}),
    )
    .await;
    put_file(&e, &e.bob, pid, "base", "hidden.txt", "1\n", Some("main")).await;
    put_file(&e, &e.bob, pid, "s", "shown.txt", "1\n", Some("base")).await;
    let b = json!({"source_branch": "s", "target_branch": "base", "title": "t"});
    let uri = format!("/api/v4/projects/{pid}/merge_requests");
    let m = ok(&e.app, &e.bob, Method::POST, &uri, b).await;
    let one = mr_uri(pid, &m);
    ok(
        &e.app,
        &e.carol,
        Method::POST,
        &format!("{one}/approve"),
        Value::Null,
    )
    .await;
    let left = |v: Value| v["approvals_left"].as_i64();
    let approvals = format!("{one}/approvals");
    assert_eq!(left(get(&e, &e.alice, &approvals).await.1), Some(0));
    ok(
        &e.app,
        &e.bob,
        Method::PUT,
        &one,
        json!({"target_branch": "main"}),
    )
    .await;
    assert_eq!(left(get(&e, &e.alice, &approvals).await.1), Some(1));
    let (s, _) = send(
        &e,
        &e.alice,
        Method::PUT,
        &format!("{one}/merge"),
        json!({}),
    )
    .await;
    assert_eq!(s, 405);
}

#[tokio::test]
async fn code_owners_count_past_the_diff_limit() {
    let e = env().await;
    let pid = guarded(&e, "private").await;
    put_file(
        &e,
        &e.alice,
        pid,
        "main",
        "CODEOWNERS",
        "/secure/ @alice\n",
        None,
    )
    .await;
    let rules = format!("/api/v4/projects/{pid}/protected_branches");
    let (s, _) = send(
        &e,
        &e.alice,
        Method::DELETE,
        &format!("{rules}/main"),
        Value::Null,
    )
    .await;
    assert!(s == 204 || s == 404);
    let b = json!({"name": "main", "push_access_level": 40, "merge_access_level": 30, "code_owner_approval_required": true});
    ok(&e.app, &e.alice, Method::POST, &rules, b).await;
    let n = e.app.cfg.max_diff_files;
    let mut actions: Vec<Value> = (0..n)
        .map(|i| json!({"action": "create", "file_path": format!("a/{i:04}"), "content": "x"}))
        .collect();
    actions.push(json!({"action": "create", "file_path": "secure/key", "content": "x"}));
    let b =
        json!({"branch": "s", "start_branch": "main", "commit_message": "m", "actions": actions});
    let uri = format!("/api/v4/projects/{pid}/repository/commits");
    ok(&e.app, &e.bob, Method::POST, &uri, b).await;
    let m = mr(&e, &e.bob, pid, "s").await;
    let (s, _) = send(
        &e,
        &e.bob,
        Method::PUT,
        &format!("{}/merge", mr_uri(pid, &m)),
        json!({}),
    )
    .await;
    assert_eq!(s, 405, "the owner of secure/ has not approved");
}

#[tokio::test]
async fn a_merge_keeps_to_the_head_it_was_asked_for() {
    let e = env().await;
    let pid = guarded(&e, "private").await;
    put_file(
        &e,
        &e.bob,
        pid,
        "s",
        ".gitlab-ci.yml",
        "a: { script: x }\n",
        Some("main"),
    )
    .await;
    let m = mr(&e, &e.bob, pid, "s").await;
    let one = mr_uri(pid, &m);
    let reviewed = m["sha"].clone();
    put_file(&e, &e.bob, pid, "s", "later.txt", "1\n", None).await;
    // Its pipeline runs: auto-merge would wait for it.
    let b = json!({"sha": reviewed, "auto_merge": true});
    let (s, _) = send(&e, &e.alice, Method::PUT, &format!("{one}/merge"), b).await;
    assert_eq!(s, 409);
    let v = get(&e, &e.alice, &one).await.1;
    assert_eq!(v["merge_when_pipeline_succeeds"], false);
    // The /merge command follows the head its author saw.
    let b = json!({"body": "/merge", "merge_request_diff_head_sha": reviewed});
    let (_, v) = send(&e, &e.alice, Method::POST, &format!("{one}/notes"), b).await;
    assert_eq!(
        v,
        json!({"commands_changes": {}, "summary": ["Did not merge: SHA does not match HEAD of source branch."]})
    );
    let v = get(&e, &e.alice, &one).await.1;
    assert_eq!(
        (&v["state"], &v["merge_when_pipeline_succeeds"]),
        (&json!("opened"), &json!(false))
    );
    let b = json!({"body": "/merge", "merge_request_diff_head_sha": v["sha"]});
    send(&e, &e.alice, Method::POST, &format!("{one}/notes"), b).await;
    let v = get(&e, &e.alice, &one).await.1;
    assert_eq!(v["merge_when_pipeline_succeeds"], true);
}

#[tokio::test]
async fn code_owners_that_cannot_be_read_block_one_merge_request_only() {
    let e = env().await;
    let pid = project(&e, &e.bob, "public", true).await;
    let long = format!("/{} @bob\n", "a".repeat(2000));
    put_file(&e, &e.bob, pid, "main", "CODEOWNERS", &long, None).await;
    put_file(&e, &e.bob, pid, "s", "x.txt", "1\n", Some("main")).await;
    let b = json!({"source_branch": "s", "target_branch": "main", "title": "t", "assignee_ids": [e.alice.id]});
    let uri = format!("/api/v4/projects/{pid}/merge_requests");
    let m = ok(&e.app, &e.bob, Method::POST, &uri, b).await;
    for list in ["scope=all", "scope=assigned_to_me"] {
        let (s, v) = get(&e, &e.alice, &format!("/api/v4/merge_requests?{list}")).await;
        assert_eq!((s, v.as_array().map(Vec::len)), (200, Some(1)), "{list}");
    }
    assert_eq!(get(&e, &e.alice, "/api/v4/todos").await.0, 200);
    let (s, _) = send(
        &e,
        &e.bob,
        Method::PUT,
        &format!("{}/merge", mr_uri(pid, &m)),
        json!({}),
    )
    .await;
    assert_eq!(s, 405);
}

#[tokio::test]
async fn reopening_needs_access_to_the_fork() {
    let e = env().await;
    let pid = project(&e, &e.alice, "public", true).await;
    member(&e, &e.alice, pid, &e.carol, 30).await;
    let f = fork_of(&e, &e.bob, pid).await;
    let one = fork_mr(&e, &e.bob, f, pid, "a.txt", "").await;
    ok(
        &e.app,
        &e.bob,
        Method::PUT,
        &one,
        json!({"state_event": "close"}),
    )
    .await;
    let fork = format!("/api/v4/projects/{f}");
    ok(
        &e.app,
        &e.bob,
        Method::PUT,
        &fork,
        json!({"visibility": "private"}),
    )
    .await;
    put_file(&e, &e.bob, f, "s", "later.txt", "1\n", None).await;
    crate::queue::drain(&e.app).await;
    let reopen = json!({"state_event": "reopen"});
    assert_eq!(
        send(&e, &e.carol, Method::PUT, &one, reopen.clone())
            .await
            .0,
        403
    );
    let (_, d) = get(&e, &e.carol, &format!("{one}/diffs")).await;
    assert_eq!(d.as_array().unwrap().len(), 1, "nothing was copied");
    assert_eq!(
        send(&e, &e.bob, Method::PUT, &one, reopen.clone()).await.0,
        200
    );
    // A fork that is gone.
    ok(
        &e.app,
        &e.bob,
        Method::PUT,
        &one,
        json!({"state_event": "close"}),
    )
    .await;
    ok(&e.app, &e.bob, Method::DELETE, &fork, Value::Null).await;
    crate::queue::drain(&e.app).await;
    assert_eq!(send(&e, &e.alice, Method::PUT, &one, reopen).await.0, 400);
    assert_eq!(get(&e, &e.alice, &one).await.1["state"], "closed");
}

#[tokio::test]
async fn write_access_to_a_fork_ends_with_the_merge_request() {
    let e = env().await;
    let pid = project(&e, &e.alice, "public", true).await;
    let f = fork_of(&e, &e.bob, pid).await;
    put_file(&e, &e.bob, f, "s", "x.txt", "fork\n", Some("main")).await;
    let b = json!({"source_branch": "s", "target_branch": "main", "target_project_id": pid, "title": "t", "allow_collaboration": true});
    let uri = format!("/api/v4/projects/{f}/merge_requests");
    let m = ok(&e.app, &e.bob, Method::POST, &uri, b).await;
    let one = mr_uri(pid, &m);
    put_file(&e, &e.alice, pid, "main", "x.txt", "target\n", None).await;
    crate::queue::drain(&e.app).await;
    let conflicts = format!("/-/projects/{pid}/merge_requests/{}/conflicts", m["iid"]);
    let (_, v) = get(&e, &e.alice, &conflicts).await;
    assert_eq!(v["can_push"], true, "while it is open: {v}");
    let b = json!({"state_event": "close", "allow_collaboration": false});
    let v = ok(&e.app, &e.bob, Method::PUT, &one, b).await;
    assert_eq!(v["allow_collaboration"], false, "the author takes it back");
    let b = json!({"commit_message": "m", "files": [{"path": "x.txt", "content": "changed\n"}]});
    let resolve = format!("{conflicts}/resolve");
    assert_eq!(
        send(&e, &e.alice, Method::POST, &resolve, b.clone())
            .await
            .0,
        405
    );
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &one,
        json!({"state_event": "reopen"}),
    )
    .await;
    assert_eq!(send(&e, &e.alice, Method::POST, &resolve, b).await.0, 403);
}

// ---- Commands in text ----

#[tokio::test]
async fn commands_in_a_description_run_for_its_author_only() {
    let e = env().await;
    let pid = project(&e, &e.alice, "public", true).await;
    let f = fork_of(&e, &e.bob, pid).await;
    let text = "Fixes a typo.\n<!--\n/approve\n/merge\n-->";
    let one = fork_mr(&e, &e.bob, f, pid, "new.txt", text).await;
    // The edit form sends the description back with the new title.
    let stored = get(&e, &e.alice, &one).await.1["description"].clone();
    let b = json!({"title": "Fix a typo", "description": stored});
    let v = ok(&e.app, &e.alice, Method::PUT, &one, b).await;
    assert_eq!(
        (&v["state"], &v["title"]),
        (&json!("opened"), &json!("Fix a typo"))
    );
    assert!(!on_main(&e, pid, "new.txt").await);
    let v = get(&e, &e.alice, &format!("{one}/approvals")).await.1;
    assert_eq!(v["approved_by"], json!([]));
    // Issues have the same form.
    let labels = format!("/api/v4/projects/{pid}/labels");
    let b = json!({"name": "a", "color": "#112233"});
    ok(&e.app, &e.alice, Method::POST, &labels, b).await;
    let b = json!({"title": "i", "description": "x\n/label ~a"});
    let i = issue(&e, &e.bob, pid, b).await;
    let uri = format!("/api/v4/projects/{pid}/issues/{}", i["iid"]);
    let v = ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &uri,
        json!({"description": i["description"]}),
    )
    .await;
    assert_eq!((&v["labels"], &v["description"]), (&json!([]), &json!("x")));
    // An author's own commands still run.
    let i = issue(&e, &e.alice, pid, json!({"title": "mine"})).await;
    let uri = format!("/api/v4/projects/{pid}/issues/{}", i["iid"]);
    let v = ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &uri,
        json!({"description": "x\n/close"}),
    )
    .await;
    assert_eq!(v["state"], "closed");
}

// ---- Issues ----

#[tokio::test]
async fn a_locked_discussion_takes_no_new_text() {
    let e = env().await;
    let pid = project(&e, &e.alice, "public", true).await;
    let i = issue(&e, &e.alice, pid, json!({"title": "i"})).await;
    let one = format!("/api/v4/projects/{pid}/issues/{}", i["iid"]);
    let notes = format!("{one}/notes");
    let n = ok(
        &e.app,
        &e.bob,
        Method::POST,
        &notes,
        json!({"body": "before"}),
    )
    .await;
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &one,
        json!({"discussion_locked": true}),
    )
    .await;
    let mine = format!("{notes}/{}", n["id"]);
    assert_eq!(
        send(&e, &e.bob, Method::PUT, &mine, json!({"body": "after"}))
            .await
            .0,
        403
    );
    let award = format!("{one}/award_emoji");
    assert_eq!(
        send(
            &e,
            &e.bob,
            Method::POST,
            &award,
            json!({"name": "thumbsup"})
        )
        .await
        .0,
        403
    );
    assert_eq!(get(&e, &e.bob, &mine).await.1["body"], "before");
    ok(&e.app, &e.bob, Method::DELETE, &mine, Value::Null).await;
}

#[tokio::test]
async fn links_neither_name_nor_change_a_project_out_of_reach() {
    let e = env().await;
    let public = project(&e, &e.alice, "public", true).await;
    let private = project(&e, &e.alice, "private", true).await;
    let a = issue(&e, &e.alice, public, json!({"title": "a"})).await;
    let b = issue(&e, &e.alice, private, json!({"title": "b"})).await;
    let link = json!({"target_project_id": private, "target_issue_iid": b["iid"]});
    let links = |p: i64, i: &Value| format!("/api/v4/projects/{p}/issues/{}/links", i["iid"]);
    ok(&e.app, &e.alice, Method::POST, &links(public, &a), link).await;
    let path = get(&e, &e.alice, &format!("/api/v4/projects/{private}"))
        .await
        .1["path_with_namespace"]
        .as_str()
        .unwrap()
        .to_string();
    let notes = |p: i64, i: &Value| format!("/api/v4/projects/{p}/issues/{}/notes", i["iid"]);
    let (s, v) = anon(&e, &notes(public, &a)).await;
    assert_eq!(s, 200);
    assert!(v.to_string().contains("marked this issue as related to"));
    assert!(!v.to_string().contains(&path), "{v}");
    // The private side names the public one.
    let (_, v) = get(&e, &e.alice, &notes(private, &b)).await;
    assert!(v.to_string().contains(&format!("#{}", a["iid"])));
    // Removing a link writes on both sides: it takes a role on both.
    let other = project(&e, &e.bob, "public", true).await;
    let c = issue(&e, &e.bob, other, json!({"title": "c"})).await;
    member(&e, &e.bob, other, &e.alice, 20).await;
    let link = json!({"target_project_id": other, "target_issue_iid": c["iid"]});
    ok(&e.app, &e.alice, Method::POST, &links(public, &a), link).await;
    member(&e, &e.alice, public, &e.carol, 20).await;
    let (_, all) = get(&e, &e.alice, &links(public, &a)).await;
    let l = all
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["project_id"] == other)
        .unwrap();
    let one = format!("{}/{}", links(public, &a), l["issue_link_id"]);
    assert_eq!(
        send(&e, &e.carol, Method::DELETE, &one, Value::Null)
            .await
            .0,
        403
    );
    ok(&e.app, &e.alice, Method::DELETE, &one, Value::Null).await;
}

// ---- Projects, forks, memberships ----

#[tokio::test]
async fn a_private_origin_stays_hidden_in_lists() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, pid, &e.bob, 30).await;
    let f = fork_of(&e, &e.bob, pid).await;
    member(&e, &e.bob, f, &e.carol, 30).await;
    let origin = |v: Value| {
        let l = v.as_array().unwrap().clone();
        l.into_iter().find(|p| p["id"] == f).unwrap()["forked_from_project"].clone()
    };
    assert_eq!(
        origin(get(&e, &e.carol, "/api/v4/projects").await.1),
        Value::Null
    );
    assert_eq!(
        origin(get(&e, &e.bob, "/api/v4/projects").await.1)["id"],
        pid
    );
}

#[tokio::test]
async fn a_fork_follows_the_rules_of_new_projects() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, pid, &e.bob, 30).await;
    let fork = format!("/api/v4/projects/{pid}/fork");
    for path in ["../../x", "a$(b)"] {
        let (s, _) = send(
            &e,
            &e.bob,
            Method::POST,
            &fork,
            json!({"path": path, "name": "x"}),
        )
        .await;
        assert_eq!(s, 400, "{path}");
    }
    let f = fork_of(&e, &e.bob, pid).await;
    let one = format!("/api/v4/projects/{f}");
    let (s, _) = send(
        &e,
        &e.bob,
        Method::PUT,
        &one,
        json!({"visibility": "public"}),
    )
    .await;
    assert_eq!(s, 400, "no more visible than its origin");
    ok(
        &e.app,
        &e.bob,
        Method::PUT,
        &one,
        json!({"description": "x"}),
    )
    .await;
}

#[tokio::test]
async fn a_waiting_fork_copies_only_what_its_owner_still_reads() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, pid, &e.bob, 30).await;
    let uri = format!("/api/v4/projects/{pid}/fork");
    let f = ok(&e.app, &e.bob, Method::POST, &uri, json!({})).await;
    let m = format!("/api/v4/projects/{pid}/members/{}", e.bob.id);
    ok(&e.app, &e.alice, Method::DELETE, &m, Value::Null).await;
    put_file(&e, &e.alice, pid, "main", "later.txt", "1\n", None).await;
    crate::queue::drain(&e.app).await;
    let one = format!("/api/v4/projects/{}", f["id"]);
    assert_eq!(get(&e, &e.bob, &one).await.1["import_status"], "failed");
    let file = format!("{one}/repository/files/later.txt?ref=main");
    assert_eq!(get(&e, &e.bob, &file).await.0, 404);
}

#[tokio::test]
async fn namespace_counts_cover_what_the_caller_sees() {
    let e = env().await;
    let g = ok(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/groups",
        json!({"name": "team", "path": "team", "visibility": "public"}),
    )
    .await;
    let b = json!({"name": "sub", "path": "sub", "visibility": "private", "parent_id": g["id"]});
    let sub = ok(&e.app, &e.alice, Method::POST, "/api/v4/groups", b).await;
    let b = json!({"user_id": e.carol.id, "access_level": 30});
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/groups/{}/members", sub["id"]),
        b,
    )
    .await;
    let b = json!({"name": "p", "namespace_id": g["id"], "visibility": "private"});
    ok(&e.app, &e.alice, Method::POST, "/api/v4/projects", b).await;
    let uri = format!("/api/v4/namespaces/{}", g["id"]);
    let seen = async |u: &User| {
        let v = get(&e, u, &uri).await.1;
        (
            v["projects_count"].as_i64(),
            v["members_count_with_descendants"].as_i64(),
        )
    };
    assert_eq!(seen(&e.alice).await, (Some(1), Some(2)));
    assert_eq!(seen(&e.bob).await, (Some(0), Some(1)));
}

#[tokio::test]
async fn a_membership_end_date_is_a_date() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let uri = format!("/api/v4/projects/{pid}/members");
    let add = |d: &str| json!({"user_id": e.bob.id, "access_level": 30, "expires_at": d});
    assert_eq!(
        send(&e, &e.alice, Method::POST, &uri, add("31/12/2020"))
            .await
            .0,
        400
    );
    let v = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &uri,
        add("2020-12-31T10:00:00Z"),
    )
    .await;
    assert_eq!(v["expires_at"], "2020-12-31");
    assert_eq!(
        get(&e, &e.bob, &format!("/api/v4/projects/{pid}")).await.0,
        404
    );
    let g = ok(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/groups",
        json!({"name": "team", "path": "team"}),
    )
    .await;
    let uri = format!("/api/v4/groups/{}/members", g["id"]);
    assert_eq!(
        send(&e, &e.alice, Method::POST, &uri, add("never")).await.0,
        400
    );
}

#[tokio::test]
async fn a_job_token_sees_no_other_project() {
    let e = env().await;
    let pid = project(&e, &e.alice, "internal", true).await;
    let f = fork_of(&e, &e.alice, pid).await;
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{f}"),
        json!({"visibility": "private"}),
    )
    .await;
    let (_, t) = running_job(&e, pid, &e.alice).await;
    let h = [("job-token", t)];
    let r = raw(
        &e.app,
        Method::GET,
        &format!("/api/v4/projects/{pid}/forks"),
        &h,
        Value::Null,
    )
    .await;
    assert_eq!((r.0, &r.2), (200, &json!([])));
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}"),
        json!({"visibility": "private"}),
    )
    .await;
    let (_, t) = running_job(&e, f, &e.alice).await;
    let h = [("job-token", t)];
    let r = raw(
        &e.app,
        Method::GET,
        &format!("/api/v4/projects/{f}"),
        &h,
        Value::Null,
    )
    .await;
    assert_eq!((r.0, &r.2["forked_from_project"]), (200, &Value::Null));
}

// ---- Identities ----

#[tokio::test]
async fn noreply_addresses_belong_to_the_account_they_name() {
    let e = env().await;
    let mail = "Alice@users.noreply.git.example.test";
    let (s, _) = send(
        &e,
        &e.bob,
        Method::POST,
        "/api/v4/user/emails",
        json!({"email": mail}),
    )
    .await;
    assert_eq!(s, 400);
    // A claim an older version accepted is not confirmed, and one confirmed then does not count.
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO user_emails (user_id, email, created_at) VALUES (?, ?, 'x') RETURNING id",
    )
    .bind(e.bob.id)
    .bind(mail)
    .fetch_one(&e.app.db)
    .await
    .unwrap();
    let root = admin(&e, &e.carol).await;
    let h = session(&e, &root, "full").await;
    let uri = format!("/-/admin/users/{}/emails/{id}/confirm", e.bob.id);
    assert_eq!(
        raw(&e.app, Method::POST, &uri, &h, Value::Null).await.0,
        400
    );
    sqlx::query("UPDATE user_emails SET confirmed_at = 'x' WHERE id = ?")
        .bind(id)
        .execute(&e.app.db)
        .await
        .unwrap();
    let pid = project(&e, &e.alice, "private", true).await;
    let c = get(
        &e,
        &e.alice,
        &format!("/api/v4/projects/{pid}/repository/commits/main"),
    )
    .await
    .1;
    assert_eq!(c["author"]["username"], "alice", "{c}");
}

#[tokio::test]
async fn confirming_an_email_is_administration() {
    let e = env().await;
    let em = ok(
        &e.app,
        &e.bob,
        Method::POST,
        "/api/v4/user/emails",
        json!({"email": "bob@work.example"}),
    )
    .await;
    let root = admin(&e, &e.carol).await;
    let uri = format!("/-/admin/users/{}/emails/{}/confirm", e.bob.id, em["id"]);
    let h = session(&e, &root, "full").await;
    sqlx::query("UPDATE sessions SET reauth_at = '2020-01-01T00:00:00.000Z'")
        .execute(&e.app.db)
        .await
        .unwrap();
    assert_eq!(
        raw(&e.app, Method::POST, &uri, &h, Value::Null).await.0,
        403,
        "an old sign-in"
    );
    let h = session(&e, &root, "full").await;
    assert_eq!(
        raw(&e.app, Method::POST, &uri, &h, Value::Null).await.0,
        200
    );
}

#[tokio::test]
async fn sign_up_does_not_give_out_the_name_of_a_deleted_account() {
    let e = env().await;
    let root = admin(&e, &e.carol).await;
    let h = session(&e, &root, "full").await;
    let open = json!({"registration_open": true});
    assert_eq!(
        raw(&e.app, Method::PUT, "/-/admin/settings", &h, open)
            .await
            .0,
        200
    );
    let one = format!("/-/admin/users/{}", e.bob.id);
    assert_eq!(
        raw(&e.app, Method::DELETE, &one, &h, Value::Null).await.0,
        204
    );
    let sign_up = async |name: &str| {
        let b = json!({"username": name, "name": "x"});
        raw(&e.app, Method::POST, "/-/auth/signup", &[], b).await.0
    };
    assert_eq!(sign_up("Bob").await, 400);
    assert_eq!(sign_up("dave").await, 200);
    // An administrator may.
    let b = json!({"username": "bob", "name": "Bob"});
    let s = raw(&e.app, Method::POST, "/-/admin/users", &h, b).await.0;
    assert!((200..300).contains(&s), "{s}");
}

#[tokio::test]
async fn a_replaced_openpgp_key_keeps_its_revocation() {
    if std::process::Command::new("gpg")
        .arg("--version")
        .output()
        .is_err()
    {
        return;
    }
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let d = std::env::temp_dir().join(format!("gitrs-gpg-{}", crate::crypto::random_alnum(8)));
    std::fs::create_dir_all(d.join("h")).unwrap();
    let home = d.join("h").display().to_string();
    let env = [("GNUPGHOME", home.as_str())];
    let mail = "alice@users.noreply.git.example.test";
    let gpg = "gpg --batch --pinentry-mode loopback --passphrase ''";
    sh(
        &d,
        &format!(
            "chmod 700 h && {gpg} --quick-gen-key 'Alice <{mail}>' ed25519 sign never 2>/dev/null"
        ),
        &env,
    );
    let valid = sh(&d, "gpg --armor --export", &env);
    let c = signed_commit(
        &e,
        pid,
        &d,
        &format!("-c gpg.format=openpgp -c user.signingkey={mail}"),
        mail,
        &env,
    );
    let add = json!({"key": valid});
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/user/gpg_keys",
        add.clone(),
    )
    .await;
    let uri = format!("/api/v4/projects/{pid}/repository/commits/{c}/signature");
    let status = async || get(&e, &e.alice, &uri).await.1["verification_status"].clone();
    assert_eq!(status().await, "verified");
    // The certificate GnuPG writes with every key, made usable by removing the colon.
    sh(
        &d,
        "sed -i 's/^:-----BEGIN/-----BEGIN/' h/openpgp-revocs.d/*.rev && gpg --batch --import h/openpgp-revocs.d/*.rev 2>/dev/null",
        &env,
    );
    let revoked = sh(&d, "gpg --armor --export", &env);
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/user/gpg_keys",
        json!({"key": revoked}),
    )
    .await;
    assert_eq!(status().await, "unverified");
    // The older block does not bring it back.
    assert_eq!(
        send(&e, &e.alice, Method::POST, "/api/v4/user/gpg_keys", add)
            .await
            .0,
        400
    );
    assert_eq!(status().await, "unverified");
    sh(&d, "gpgconf --kill all", &env);
    let _ = std::fs::remove_dir_all(&d);
}

// ---- Sign-in ----

#[tokio::test]
async fn a_password_guess_counts_when_it_is_answered() {
    let e = env().await;
    set_password(&e, &e.alice, "right").await;
    // The answer to the first step already tells the client whether the password is right.
    let start = async || {
        let (_, request) = opaque::start("wrong");
        let b = json!({"username": "alice", "startLoginRequest": request});
        raw(&e.app, Method::POST, "/-/auth/opaque/login/start", &[], b)
            .await
            .0
    };
    for _ in 0..10 {
        assert_eq!(start().await, 200);
    }
    assert_eq!(start().await, 429);
}

#[tokio::test]
async fn a_reset_removes_every_other_way_in() {
    let e = env().await;
    for sql in [
        "INSERT INTO webauthn_credentials (user_id, cred_id, name, passkey, created_at) VALUES (?, x'01', 'k', '{}', 'x')",
        "INSERT INTO totp_secrets (user_id, secret_enc, enabled, created_at) VALUES (?, x'01', 1, 'x')",
        "INSERT INTO recovery_codes (user_id, code_hash) VALUES (?, x'01')",
        "INSERT INTO oidc_identities (user_id, provider, issuer, subject, created_at) VALUES (?, 'p', 'i', 's', 'x')",
    ] {
        sqlx::query(sql)
            .bind(e.alice.id)
            .execute(&e.app.db)
            .await
            .unwrap();
    }
    let link = crate::auth::routes::new_enrollment_link(&e.app, e.alice.id, "reset")
        .await
        .unwrap();
    let record = crate::crypto::b64url(&opaque::record(&e.app, e.alice.id, "new"));
    let b = json!({"token": link, "registrationRecord": record});
    let uri = "/-/auth/opaque/register/finish";
    assert_eq!(raw(&e.app, Method::POST, uri, &[], b).await.0, 200);
    let left: i64 = sqlx::query_scalar("SELECT (SELECT COUNT(*) FROM webauthn_credentials) + (SELECT COUNT(*) FROM totp_secrets) + (SELECT COUNT(*) FROM recovery_codes) + (SELECT COUNT(*) FROM oidc_identities)")
        .fetch_one(&e.app.db)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

// ---- Answers and caches ----

#[tokio::test]
async fn answers_are_private_unless_they_say_otherwise() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    for path in [
        "repository/archive.zip",
        "repository/files/README.md/raw?ref=main",
        "repository/tree",
    ] {
        let r = call(
            &e.app,
            &e.alice,
            Method::GET,
            &format!("/api/v4/projects/{pid}/{path}"),
            Value::Null,
        )
        .await;
        assert_eq!(r.status, 200, "{path}");
        assert_eq!(r.headers["cache-control"], "private, no-cache", "{path}");
    }
}

#[tokio::test]
async fn a_host_name_is_a_name() {
    let e = env().await;
    for url in ["https://-a.example/x.git", "http://a$b.example/"] {
        let Ok(url) = url::Url::parse(url) else {
            continue;
        };
        let r = crate::webhooks::check_target(&e.app, &url).await;
        assert_eq!(r, Err("the host name is not valid".into()), "{url}");
    }
}

#[tokio::test]
async fn pushes_create_no_name_that_reads_like_a_full_ref() {
    let e = env().await;
    let pid = guarded(&e, "private").await;
    let ctx = crate::git::hooks::PushCtx {
        project_id: pid,
        user_id: e.bob.id,
        token_id: None,
        wiki: false,
    };
    let push = async |name: &str, new: String| {
        let up = [crate::git::hooks::RefUpdate {
            old: "2".repeat(40),
            new,
            refname: name.into(),
            force: false,
        }];
        crate::git::hooks::pre_receive(&e.app, &ctx, &up)
            .await
            .is_ok()
    };
    assert!(push("refs/heads/topic", "1".repeat(40)).await);
    for name in ["refs/heads/refs/heads/main", "refs/tags/refs/heads/main"] {
        assert!(!push(name, "1".repeat(40)).await, "{name}");
        let gone = crate::git::cmd::ZERO_SHA.to_string();
        assert!(push(name, gone).await, "{name} can be deleted");
    }
}
