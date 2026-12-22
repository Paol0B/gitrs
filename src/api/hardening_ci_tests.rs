//! Regression tests for the security review of 2.1: pipelines, runners, environments, schedules
//! and the work queued for them.

use axum::http::Method;
use serde_json::{Value, json};

use super::security_tests::raw;
use super::tests::*;
use crate::models::User;

const CI: &str = ".gitlab-ci.yml";

async fn get(e: &Env, u: &User, uri: &str) -> Value {
    ok(&e.app, u, Method::GET, uri, Value::Null).await
}

async fn status(e: &Env, u: &User, m: Method, uri: &str, b: Value) -> u16 {
    call(&e.app, u, m, uri, b).await.status.as_u16()
}

/// Commits a CI file.
async fn ci(e: &Env, u: &User, pid: i64, branch: &str, text: &str) {
    let start = (branch != "main").then_some("main");
    put_file(e, u, pid, branch, CI, text, start).await;
}

/// The newest pipeline of a project.
async fn last(e: &Env, pid: i64) -> i64 {
    sqlx::query_scalar("SELECT MAX(id) FROM pipelines WHERE project_id = ?")
        .bind(pid)
        .fetch_one(&e.app.db)
        .await
        .unwrap()
}

/// (status, user) of a job.
async fn job(e: &Env, pl: i64, name: &str) -> (String, Option<i64>) {
    let j = ci_jobs(e, pl)
        .await
        .into_iter()
        .find(|j| j.name == name)
        .unwrap();
    (j.status, j.user_id)
}

async fn runner(e: &Env, u: &User, pid: i64, more: Value) -> Value {
    let mut b = json!({"runner_type": "project_type", "project_id": pid});
    b.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    ok(&e.app, u, Method::POST, "/api/v4/user/runners", b).await
}

/// The next job for a runner.
async fn claim(e: &Env, r: &Value) -> (u16, Value) {
    let b = json!({"token": r["token"]});
    let (s, _, v) = raw(&e.app, Method::POST, "/api/v4/jobs/request", &[], b).await;
    (s, v)
}

async fn report(e: &Env, j: &Value, state: &str) -> u16 {
    let b = json!({"token": j["token"], "state": state});
    let uri = format!("/api/v4/jobs/{}", j["id"]);
    raw(&e.app, Method::PUT, &uri, &[], b).await.0
}

fn variable<'a>(j: &'a Value, key: &str) -> Option<&'a str> {
    let v = j["variables"]
        .as_array()?
        .iter()
        .find(|v| v["key"] == key)?;
    v["value"].as_str()
}

/// A project of alice, where bob is a Developer, with a variable for protected branches only.
async fn guarded(e: &Env) -> i64 {
    let pid = project(e, &e.alice, "private", true).await;
    member(e, &e.alice, pid, &e.bob, 30).await;
    let b = json!({"key": "PROD_KEY", "value": "secret", "protected": true});
    let uri = format!("/api/v4/projects/{pid}/variables");
    ok(&e.app, &e.alice, Method::POST, &uri, b).await;
    pid
}

// ---- Protected branches ----

#[tokio::test]
async fn branch_rules_do_not_cover_merge_request_refs() {
    let e = env().await;
    let pid = guarded(&e).await;
    let b = json!({"name": "*/*", "push_access_level": 40, "merge_access_level": 40});
    let uri = format!("/api/v4/projects/{pid}/protected_branches");
    ok(&e.app, &e.alice, Method::POST, &uri, b).await;
    let r = runner(&e, &e.alice, pid, json!({})).await;
    let text =
        "a:\n  script: x\n  rules: [ { if: $CI_PIPELINE_SOURCE == \"merge_request_event\" } ]\n";
    ci(&e, &e.bob, pid, "topic", text).await;
    mr(&e, &e.bob, pid, "topic").await;
    let (s, j) = claim(&e, &r).await;
    assert_eq!((s, &j["git_info"]["protected"]), (201, &json!(false)));
    assert_eq!(variable(&j, "PROD_KEY"), None);
    // Whoever started it may retry it.
    assert_eq!(report(&e, &j, "failed").await, 200);
    let uri = format!("/api/v4/projects/{pid}/jobs/{}/retry", j["id"]);
    assert_eq!(
        status(&e, &e.bob, Method::POST, &uri, Value::Null).await,
        201
    );
}

#[tokio::test]
async fn canceling_needs_the_rights_of_starting() {
    let e = env().await;
    let pid = guarded(&e).await;
    ci(&e, &e.alice, pid, "main", "a: { script: x }\n").await;
    let pl = last(&e, pid).await;
    let jid = ci_jobs(&e, pl).await[0].id;
    let base = format!("/api/v4/projects/{pid}");
    for uri in [
        format!("{base}/pipelines/{pl}/cancel"),
        format!("{base}/jobs/{jid}/cancel"),
    ] {
        assert_eq!(
            status(&e, &e.bob, Method::POST, &uri, Value::Null).await,
            403
        );
        assert_eq!(
            status(&e, &e.alice, Method::POST, &uri, Value::Null).await,
            201
        );
    }
}

// ---- Environments ----

const DEPLOY: &str = "deploy:\n  script: x\n  environment: { name: prod, on_stop: teardown }\nteardown:\n  script: x\n  when: manual\n  environment: { name: prod, action: stop }\n";

/// `prod` deployed from main by alice; returns the pipeline.
async fn deployed(e: &Env, pid: i64) -> i64 {
    ci(e, &e.alice, pid, "main", DEPLOY).await;
    let pl = last(e, pid).await;
    finish(e, pl, "deploy", "success").await;
    pl
}

#[tokio::test]
async fn a_stop_follows_the_deployment_it_belongs_to() {
    let e = env().await;
    let pid = guarded(&e).await;
    // An older pipeline of bob's branch deploys after main: it neither sets main's auto-stop...
    let own = "mine:\n  script: x\n  environment: { name: prod, auto_stop_in: 1 second }\n";
    ci(&e, &e.bob, pid, "b", own).await;
    let mine = last(&e, pid).await;
    let pl = deployed(&e, pid).await;
    finish(&e, mine, "mine", "success").await;
    sqlx::query("UPDATE environments SET auto_stop_at = '2020-01-01T00:00:00.000Z' WHERE auto_stop_at IS NOT NULL")
        .execute(&e.app.db)
        .await
        .unwrap();
    crate::ci::deploy::auto_stop(&e.app).await.unwrap();
    assert_eq!(job(&e, pl, "teardown").await.0, "manual");
    // ... nor does a deployment that never ran, once its branch goes.
    ci(
        &e,
        &e.bob,
        pid,
        "c",
        "mine:\n  script: x\n  when: manual\n  environment: { name: prod }\n",
    )
    .await;
    let uri = format!("/api/v4/projects/{pid}/repository/branches/c");
    ok(&e.app, &e.bob, Method::DELETE, &uri, Value::Null).await;
    assert_eq!(job(&e, pl, "teardown").await.0, "manual");
}

#[tokio::test]
async fn a_stop_job_runs_as_whoever_started_its_pipeline() {
    let e = env().await;
    let pid = guarded(&e).await;
    let other = project(&e, &e.alice, "private", true).await;
    let path = get(&e, &e.alice, &format!("/api/v4/projects/{other}")).await["path_with_namespace"]
        .as_str()
        .unwrap()
        .to_string();
    ci(&e, &e.alice, other, "main", "a: { script: x }\n").await;
    let text = format!(
        "deploy:\n  script: x\n  environment: {{ name: review, on_stop: stop }}\nstop:\n  when: manual\n  environment: {{ name: review, action: stop }}\n  trigger: {{ project: {path} }}\n"
    );
    ci(&e, &e.bob, pid, "b", &text).await;
    let pl = last(&e, pid).await;
    finish(&e, pl, "deploy", "success").await;
    let before = pipelines(&e, other).await.len();
    let uri = format!("/api/v4/projects/{pid}/repository/branches/b");
    ok(&e.app, &e.alice, Method::DELETE, &uri, Value::Null).await;
    crate::queue::drain(&e.app).await;
    assert_eq!(job(&e, pl, "stop").await.1, Some(e.bob.id));
    assert_eq!(
        pipelines(&e, other).await.len(),
        before,
        "bob has no role there"
    );
}

#[tokio::test]
async fn a_huge_duration_does_not_stop_the_queue() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    put_file(
        &e,
        &e.alice,
        pid,
        "main",
        "child.yml",
        "c: { script: x }\n",
        None,
    )
    .await;
    let text = "t:\n  trigger: { include: child.yml }\n  environment: { name: x, auto_stop_in: 1000000 years }\n";
    ci(&e, &e.alice, pid, "main", text).await;
    let pl = last(&e, pid).await;
    crate::queue::drain(&e.app).await;
    assert_eq!(job(&e, pl, "t").await.0, "success");
}

// ---- Runners ----

#[tokio::test]
async fn a_job_ends_with_whoever_answers_for_its_runner() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, pid, &e.bob, 40).await;
    let tree = format!("/api/v4/projects/{pid}/repository/tree");
    let reads = async |j: &Value| {
        let h = [("job-token", j["token"].as_str().unwrap().to_string())];
        raw(&e.app, Method::GET, &tree, &h, Value::Null).await.0
    };
    ci(
        &e,
        &e.alice,
        pid,
        "main",
        "a: { script: x }\nb: { script: x }\nc: { script: x }\n",
    )
    .await;
    let r = runner(&e, &e.bob, pid, json!({})).await;
    let (s, j) = claim(&e, &r).await;
    assert_eq!((s, reads(&j).await), (201, 200));
    let m = format!("/api/v4/projects/{pid}/members/{}", e.bob.id);
    ok(&e.app, &e.alice, Method::DELETE, &m, Value::Null).await;
    assert_eq!(reads(&j).await, 401);
    crate::ci::runner::end_revoked(&e.app).await.unwrap();
    assert_eq!(report(&e, &j, "success").await, 403, "the job is over");
    // Deleting a runner, or its token, ends its jobs too.
    for how in ["delete", "reset"] {
        let r = runner(&e, &e.alice, pid, json!({})).await;
        let (s, j) = claim(&e, &r).await;
        assert_eq!((s, reads(&j).await), (201, 200));
        let one = format!("/api/v4/runners/{}", r["id"]);
        if how == "delete" {
            ok(&e.app, &e.alice, Method::DELETE, &one, Value::Null).await;
        } else {
            let uri = format!("{one}/reset_authentication_token");
            ok(&e.app, &e.alice, Method::POST, &uri, Value::Null).await;
        }
        assert_eq!(reads(&j).await, 401, "{how}");
    }
}

#[tokio::test]
async fn a_role_elsewhere_does_not_keep_a_shared_runner() {
    let e = env().await;
    let first = project(&e, &e.alice, "private", true).await;
    let second = project(&e, &e.alice, "private", true).await;
    let own = project(&e, &e.bob, "private", true).await;
    member(&e, &e.alice, first, &e.bob, 40).await;
    let r = runner(&e, &e.bob, first, json!({})).await;
    let b = json!({"runner_id": r["id"]});
    for (u, p) in [(&e.alice, second), (&e.bob, own)] {
        ok(
            &e.app,
            u,
            Method::POST,
            &format!("/api/v4/projects/{p}/runners"),
            b.clone(),
        )
        .await;
    }
    let m = format!("/api/v4/projects/{first}/members/{}", e.bob.id);
    ok(&e.app, &e.alice, Method::DELETE, &m, Value::Null).await;
    ci(&e, &e.alice, second, "main", "a: { script: x }\n").await;
    assert_eq!(claim(&e, &r).await.0, 204, "not in alice's project");
    ci(&e, &e.bob, own, "main", "a: { script: x }\n").await;
    assert_eq!(claim(&e, &r).await.0, 201, "still in bob's");
}

#[tokio::test]
async fn a_runner_brought_from_elsewhere_stops_too() {
    let e = env().await;
    let own = project(&e, &e.bob, "private", true).await;
    let first = project(&e, &e.alice, "private", true).await;
    let second = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, first, &e.bob, 40).await;
    let r = runner(&e, &e.bob, own, json!({})).await;
    let b = json!({"runner_id": r["id"]});
    for (u, p) in [(&e.bob, first), (&e.alice, second)] {
        ok(
            &e.app,
            u,
            Method::POST,
            &format!("/api/v4/projects/{p}/runners"),
            b.clone(),
        )
        .await;
    }
    ci(
        &e,
        &e.alice,
        second,
        "main",
        "a: { script: x }\nb: { script: x }\n",
    )
    .await;
    assert_eq!(claim(&e, &r).await.0, 201, "alice enabled it");
    let m = format!("/api/v4/projects/{first}/members/{}", e.bob.id);
    ok(&e.app, &e.alice, Method::DELETE, &m, Value::Null).await;
    assert_eq!(claim(&e, &r).await.0, 204);
}

#[tokio::test]
async fn a_locked_runner_serves_no_other_project() {
    let e = env().await;
    let first = project(&e, &e.alice, "private", true).await;
    let second = project(&e, &e.alice, "private", true).await;
    let uri = format!("/api/v4/projects/{second}/runners");
    for (locked, expected) in [(true, 403), (false, 201)] {
        let r = runner(&e, &e.alice, first, json!({"locked": locked})).await;
        let b = json!({"runner_id": r["id"]});
        assert_eq!(status(&e, &e.alice, Method::POST, &uri, b).await, expected);
    }
}

// ---- Schedules and variables ----

#[tokio::test]
async fn only_its_owner_decides_what_a_schedule_runs() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, pid, &e.bob, 40).await;
    let base = format!("/api/v4/projects/{pid}/pipeline_schedules");
    let b = json!({"description": "nightly", "ref": "main", "cron": "0 1 * * *"});
    let s = ok(&e.app, &e.alice, Method::POST, &base, b).await;
    let one = format!("{base}/{}", s["id"]);
    let vars = format!("{one}/variables");
    let v = json!({"key": "K", "value": "v"});
    for b in [
        json!({"ref": "main"}),
        json!({"cron": "* * * * *"}),
        json!({"active": true}),
    ] {
        assert_eq!(status(&e, &e.bob, Method::PUT, &one, b).await, 403);
    }
    assert_eq!(
        status(&e, &e.bob, Method::POST, &vars, v.clone()).await,
        403
    );
    ok(&e.app, &e.bob, Method::PUT, &one, json!({"active": false})).await;
    let uri = format!("{one}/take_ownership");
    ok(&e.app, &e.bob, Method::POST, &uri, Value::Null).await;
    ok(
        &e.app,
        &e.bob,
        Method::PUT,
        &one,
        json!({"cron": "0 2 * * *"}),
    )
    .await;
    ok(&e.app, &e.bob, Method::POST, &vars, v).await;
}

#[tokio::test]
async fn pipeline_variables_are_not_stored_in_clear() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let hooks = format!("/api/v4/projects/{pid}/hooks");
    let b = json!({"url": "https://hook.example/x", "pipeline_events": true});
    ok(&e.app, &e.alice, Method::POST, &hooks, b).await;
    ci(&e, &e.alice, pid, "main", "a: { script: x }\n").await;
    let r = runner(&e, &e.alice, pid, json!({})).await;
    let (_, first) = claim(&e, &r).await;
    report(&e, &first, "success").await;
    let b = json!({"ref": "main", "variables": [{"key": "TOKEN", "value": "marker-value"}]});
    let uri = format!("/api/v4/projects/{pid}/pipeline");
    ok(&e.app, &e.alice, Method::POST, &uri, b).await;
    let (s, j) = claim(&e, &r).await;
    assert_eq!(
        (s, variable(&j, "TOKEN")),
        (201, Some("marker-value")),
        "the job gets it"
    );
    let queued: String = sqlx::query_scalar("SELECT group_concat(payload) FROM background_jobs")
        .fetch_one(&e.app.db)
        .await
        .unwrap();
    assert!(queued.contains(r#""key":"TOKEN""#) && !queued.contains("marker-value"));
    let copy = e.app.cfg.data_dir.join("copy.db");
    crate::db::backup(&e.app.db, &copy).await.unwrap();
    let bytes = std::fs::read(&copy).unwrap();
    assert!(!bytes.windows(12).any(|w| w == b"marker-value"));
}

// ---- Rows that are gone ----

#[tokio::test]
async fn deleted_rows_give_their_id_to_nobody() {
    let e = env().await;
    let a = project(&e, &e.alice, "private", true).await;
    let b = project(&e, &e.bob, "private", true).await;
    // A webhook, with a delivery waiting.
    let hook = async |u: &User, p: i64, url: &str| {
        let b = json!({"url": url, "issues_events": true, "token": "t"});
        ok(
            &e.app,
            u,
            Method::POST,
            &format!("/api/v4/projects/{p}/hooks"),
            b,
        )
        .await["id"]
            .clone()
    };
    let h = hook(&e.alice, a, "https://a.example/").await;
    issue(&e, &e.alice, a, json!({"title": "x"})).await;
    ok(
        &e.app,
        &e.alice,
        Method::DELETE,
        &format!("/api/v4/projects/{a}/hooks/{h}"),
        Value::Null,
    )
    .await;
    assert_ne!(hook(&e.bob, b, "https://b.example/").await, h);
    crate::queue::drain(&e.app).await;
    let sent: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM webhook_deliveries")
        .fetch_one(&e.app.db)
        .await
        .unwrap();
    assert_eq!(sent, 0);
    // A schedule: its pipelines are not those of the next one.
    ci(&e, &e.alice, a, "main", "a: { script: x }\n").await;
    let schedule = async |u: &User, p: i64| {
        let b = json!({"description": "d", "ref": "main", "cron": "0 1 * * *"});
        let uri = format!("/api/v4/projects/{p}/pipeline_schedules");
        ok(&e.app, u, Method::POST, &uri, b).await["id"].clone()
    };
    let s = schedule(&e.alice, a).await;
    let one = format!("/api/v4/projects/{a}/pipeline_schedules/{s}");
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("{one}/play"),
        Value::Null,
    )
    .await;
    crate::queue::drain(&e.app).await;
    ok(&e.app, &e.alice, Method::DELETE, &one, Value::Null).await;
    let s = schedule(&e.bob, b).await;
    let one = format!("/api/v4/projects/{b}/pipeline_schedules/{s}");
    assert_eq!(
        get(&e, &e.bob, &format!("{one}/pipelines")).await,
        json!([])
    );
}

#[tokio::test]
async fn a_trigger_job_touches_its_own_pipelines_only() {
    let e = env().await;
    let a = project(&e, &e.alice, "private", true).await;
    let b = project(&e, &e.bob, "private", true).await;
    put_file(
        &e,
        &e.bob,
        b,
        "main",
        "child.yml",
        "c: { script: x }\n",
        None,
    )
    .await;
    let text = "t:\n  trigger: { include: child.yml, strategy: depend }\n";
    ci(&e, &e.bob, b, "main", text).await;
    let up = last(&e, b).await;
    crate::queue::drain(&e.app).await;
    let child = last(&e, b).await;
    assert_ne!(up, child);
    let one = |p: i64, pl: i64| format!("/api/v4/projects/{p}/pipelines/{pl}");
    ok(&e.app, &e.bob, Method::DELETE, &one(b, child), Value::Null).await;
    assert_eq!(
        job(&e, up, "t").await.0,
        "canceled",
        "it does not wait forever"
    );
    ci(&e, &e.alice, a, "main", "test: { script: x }\n").await;
    let theirs = last(&e, a).await;
    ok(
        &e.app,
        &e.bob,
        Method::POST,
        &format!("{}/cancel", one(b, up)),
        Value::Null,
    )
    .await;
    assert_eq!(job(&e, theirs, "test").await.0, "pending");
    // A trigger that still waits in the queue when its pipeline goes.
    ci(
        &e,
        &e.bob,
        b,
        "main",
        "t:\n  trigger: { include: child.yml }\n",
    )
    .await;
    let up = last(&e, b).await;
    ok(&e.app, &e.bob, Method::DELETE, &one(b, up), Value::Null).await;
    ci(&e, &e.alice, a, "main", "again: { script: x }\n").await;
    let theirs = last(&e, a).await;
    crate::queue::drain(&e.app).await;
    assert_eq!(job(&e, theirs, "again").await.0, "pending");
}

#[tokio::test]
async fn auto_merge_waits_for_the_pipeline_of_the_merge_request() {
    let e = env().await;
    let pid = guarded(&e).await;
    put_file(
        &e,
        &e.alice,
        pid,
        "main",
        "child.yml",
        "c: { script: x }\n",
        None,
    )
    .await;
    let text = "a: { script: x }\nt:\n  trigger: { include: child.yml }\n";
    ci(&e, &e.bob, pid, "s", text).await;
    let up = last(&e, pid).await;
    let m = mr(&e, &e.bob, pid, "s").await;
    let one = format!("/api/v4/projects/{pid}/merge_requests/{}", m["iid"]);
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("{one}/merge"),
        json!({"auto_merge": true}),
    )
    .await;
    crate::queue::drain(&e.app).await;
    let child = last(&e, pid).await;
    assert_ne!(up, child);
    finish(&e, child, "c", "success").await;
    assert_eq!(
        get(&e, &e.alice, &one).await["state"],
        "opened",
        "job a still runs"
    );
    finish(&e, up, "a", "success").await;
    assert_eq!(get(&e, &e.alice, &one).await["state"], "merged");
}

// ---- Reports of a fork ----

#[tokio::test]
async fn test_reports_of_a_private_fork_stay_with_its_readers() {
    let e = env().await;
    let pid = project(&e, &e.alice, "public", true).await;
    let uri = format!("/api/v4/projects/{pid}/fork");
    let f = ok(
        &e.app,
        &e.bob,
        Method::POST,
        &uri,
        json!({"visibility": "private"}),
    )
    .await["id"]
        .as_i64()
        .unwrap();
    crate::queue::drain(&e.app).await;
    ci(&e, &e.bob, f, "s", "a: { script: x }\n").await;
    let b = json!({"source_branch": "s", "target_branch": "main", "target_project_id": pid, "title": "t"});
    let uri = format!("/api/v4/projects/{f}/merge_requests");
    let m = ok(&e.app, &e.bob, Method::POST, &uri, b).await;
    let pl = last(&e, f).await;
    let j = ci_jobs(&e, pl).await[0].id;
    sqlx::query(
        "INSERT INTO job_test_summaries (job_id, pipeline_id, total, failed) VALUES (?, ?, 1, 1)",
    )
    .bind(j)
    .bind(pl)
    .execute(&e.app.db)
    .await
    .unwrap();
    let uri = format!("/-/projects/{pid}/merge_requests/{}/test_reports", m["iid"]);
    assert_eq!(get(&e, &e.bob, &uri).await["head_pipeline_id"], pl);
    let v = get(&e, &e.carol, &uri).await;
    assert_eq!(v["head_pipeline_id"], Value::Null);
}
