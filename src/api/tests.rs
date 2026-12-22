//! Regression tests for SPEC-EVOLUTIVA (one per defect or feature), against an in-process instance.

use std::path::PathBuf;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::auth::{Auth, Via};
use crate::crypto;
use crate::models::User;
use crate::state::AppState;

pub(crate) struct Env {
    pub app: AppState,
    dir: PathBuf,
    pub alice: User,
    pub bob: User,
    pub carol: User,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(crate) async fn env() -> Env {
    let dir = std::env::temp_dir().join(format!("gitrs-api-{}", crypto::random_alnum(12)));
    std::fs::create_dir_all(&dir).unwrap();
    let toml = format!(
        "external_url = 'https://git.example.test'\ndata_dir = '{}'\n",
        dir.display()
    );
    let cfg = crate::config::Config::from_table(&toml.parse().unwrap()).unwrap();
    let app = crate::server::open_app(cfg).await.unwrap();
    let mk = |name: &'static str| {
        let app = app.clone();
        async move {
            crate::auth::routes::insert_user(&app, name, name, false, "active")
                .await
                .unwrap()
        }
    };
    let (alice, bob, carol) = (mk("alice").await, mk("bob").await, mk("carol").await);
    Env {
        app,
        dir,
        alice,
        bob,
        carol,
    }
}

pub(crate) struct Res {
    pub status: StatusCode,
    pub headers: axum::http::HeaderMap,
    pub total: Option<i64>,
    pub json: Value,
}

/// One request as `user` (the Auth extension stands in for the session).
pub(crate) async fn call(
    app: &AppState,
    user: &User,
    method: Method,
    uri: &str,
    body: Value,
) -> Res {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(if body.is_null() {
            String::new()
        } else {
            body.to_string()
        }))
        .unwrap();
    req.extensions_mut().insert(Auth {
        user: Some(user.clone()),
        via: Via::Session,
    });
    let r = crate::server::router(app.clone())
        .oneshot(req)
        .await
        .unwrap();
    let status = r.status();
    let headers = r.headers().clone();
    let total = r
        .headers()
        .get("x-total")
        .and_then(|v| v.to_str().ok()?.parse().ok());
    let bytes = axum::body::to_bytes(r.into_body(), usize::MAX)
        .await
        .unwrap();
    Res {
        status,
        headers,
        total,
        json: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    }
}

/// `call` that must succeed.
pub(crate) async fn ok(
    app: &AppState,
    user: &User,
    method: Method,
    uri: &str,
    body: Value,
) -> Value {
    let r = call(app, user, method.clone(), uri, body).await;
    assert!(
        r.status.is_success(),
        "{method} {uri}: {} {}",
        r.status,
        r.json
    );
    r.json
}

pub(crate) async fn project(e: &Env, owner: &User, visibility: &str, readme: bool) -> i64 {
    ok(
        &e.app,
        owner,
        Method::POST,
        "/api/v4/projects",
        json!({"name": format!("p{}", crypto::random_alnum(6)), "visibility": visibility, "initialize_with_readme": readme}),
    )
    .await["id"]
        .as_i64()
        .unwrap()
}

pub(crate) async fn member(e: &Env, owner: &User, pid: i64, u: &User, level: i64) {
    ok(
        &e.app,
        owner,
        Method::POST,
        &format!("/api/v4/projects/{pid}/members"),
        json!({"user_id": u.id, "access_level": level}),
    )
    .await;
}

async fn todos(e: &Env, u: &User) -> (usize, Option<i64>, Value) {
    let r = call(&e.app, u, Method::GET, "/api/v4/todos", Value::Null).await;
    assert!(r.status.is_success());
    (r.json.as_array().unwrap().len(), r.total, r.json)
}

async fn notes(e: &Env, u: &User, pid: i64, iid: i64) -> Vec<String> {
    ok(
        &e.app,
        u,
        Method::GET,
        &format!("/api/v4/projects/{pid}/issues/{iid}/notes?per_page=100"),
        Value::Null,
    )
    .await
    .as_array()
    .unwrap()
    .iter()
    .map(|n| n["body"].as_str().unwrap().to_string())
    .collect()
}

#[tokio::test]
async fn c01_self_assignment_and_self_mention_create_todos() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    ok(&e.app, &e.alice, Method::POST, &format!("/api/v4/projects/{pid}/issues"),
        json!({"title": "mine", "assignee_ids": [e.alice.id], "description": "note to self @alice"})).await;
    let (n, total, v) = todos(&e, &e.alice).await;
    assert_eq!((n, total), (2, Some(2)), "{v}");
}

#[tokio::test]
async fn c02_backfill_creates_missing_assignment_todos() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    let iid = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues"),
        json!({"title": "old"}),
    )
    .await["id"]
        .as_i64()
        .unwrap();
    // An assignment as 1.0.2 stored it: no todo for the assignee.
    sqlx::query("INSERT INTO issue_assignees (issue_id, user_id) VALUES (?, ?)")
        .bind(iid)
        .bind(e.alice.id)
        .execute(&e.app.db)
        .await
        .unwrap();
    assert_eq!(todos(&e, &e.alice).await.0, 0);
    sqlx::raw_sql(include_str!("../../migrations/0006_evolutiva_fixes.sql"))
        .execute(&e.app.db)
        .await
        .unwrap();
    assert_eq!(todos(&e, &e.alice).await.0, 1);
}

#[tokio::test]
async fn c03_removed_member_counter_matches_list() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    member(&e, &e.alice, pid, &e.bob, 30).await;
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues"),
        json!({"title": "for bob", "assignee_ids": [e.bob.id]}),
    )
    .await;
    assert_eq!(todos(&e, &e.bob).await.1, Some(1));
    ok(
        &e.app,
        &e.alice,
        Method::DELETE,
        &format!("/api/v4/projects/{pid}/members/{}", e.bob.id),
        Value::Null,
    )
    .await;
    let (n, total, _) = todos(&e, &e.bob).await;
    assert_eq!((n, total), (0, Some(0)));
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM todos WHERE user_id = ?")
        .bind(e.bob.id)
        .fetch_one(&e.app.db)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn c04_only_added_mentions_create_todos() {
    let e = env().await;
    let pid = project(&e, &e.alice, "internal", false).await;
    let i = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues"),
        json!({"title": "t", "description": "cc @bob"}),
    )
    .await;
    let iid = i["iid"].as_i64().unwrap();
    let (_, _, v) = todos(&e, &e.bob).await;
    ok(
        &e.app,
        &e.bob,
        Method::POST,
        &format!("/api/v4/todos/{}/mark_as_done", v[0]["id"]),
        Value::Null,
    )
    .await;
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/issues/{iid}"),
        json!({"description": "cc @bob, more text"}),
    )
    .await;
    assert_eq!(
        todos(&e, &e.bob).await.0,
        0,
        "unchanged mention must not notify again"
    );
    let n = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues/{iid}/notes"),
        json!({"body": "first draft"}),
    )
    .await;
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/issues/{iid}/notes/{}", n["id"]),
        json!({"body": "first draft, @carol please look"}),
    )
    .await;
    assert_eq!(
        todos(&e, &e.carol).await.0,
        1,
        "a mention added by editing a comment notifies"
    );
}

#[tokio::test]
async fn c05_acting_on_an_issue_resolves_own_todos() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    member(&e, &e.alice, pid, &e.bob, 30).await;
    let i = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues"),
        json!({"title": "t", "assignee_ids": [e.bob.id]}),
    )
    .await;
    assert_eq!(todos(&e, &e.bob).await.0, 1);
    ok(
        &e.app,
        &e.bob,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/issues/{}", i["iid"]),
        json!({"state_event": "close"}),
    )
    .await;
    assert_eq!(todos(&e, &e.bob).await.0, 0);
}

#[tokio::test]
async fn c07_commits_carry_author_and_committer() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let v = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/repository/commits"),
        Value::Null,
    )
    .await;
    assert_eq!(v[0]["author"]["username"], "alice", "{v}");
    assert_eq!(v[0]["committer"]["username"], "alice");
    let sha = v[0]["id"].as_str().unwrap().to_string();
    let c = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/repository/commits/{sha}"),
        Value::Null,
    )
    .await;
    assert_eq!(c["author"]["username"], "alice");
    let b = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/repository/files/README.md/blame?ref=main"),
        Value::Null,
    )
    .await;
    assert_eq!(b[0]["commit"]["author"]["username"], "alice", "{b}");
    // A commit by someone gitrs does not know: null, the UI falls back to initials.
    let mut x = vec![
        json!({"author_email": "stranger@example.org", "committer_email": "alice@users.noreply.git.example.test"}),
    ];
    crate::entities::attach_commit_users(&e.app, &mut x)
        .await
        .unwrap();
    assert!(x[0]["author"].is_null());
    assert_eq!(x[0]["committer"]["username"], "alice");
}

#[tokio::test]
async fn c12_empty_comment_and_title_are_rejected() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    let i = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues"),
        json!({"title": "t"}),
    )
    .await;
    let base = format!("/api/v4/projects/{pid}/issues/{}", i["iid"]);
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::POST,
            &format!("{base}/notes"),
            json!({"body": "  "})
        )
        .await
        .status,
        400
    );
    assert_eq!(
        call(&e.app, &e.alice, Method::PUT, &base, json!({"title": ""}))
            .await
            .status,
        400
    );
    let n = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("{base}/notes"),
        json!({"body": "x"}),
    )
    .await;
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::PUT,
            &format!("{base}/notes/{}", n["id"]),
            json!({"body": ""})
        )
        .await
        .status,
        400
    );
}

#[tokio::test]
async fn c17_due_date_order_puts_undated_last() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    for (t, d) in [
        ("none", None),
        ("late", Some("2027-05-01")),
        ("soon", Some("2027-01-01")),
    ] {
        ok(
            &e.app,
            &e.alice,
            Method::POST,
            &format!("/api/v4/projects/{pid}/issues"),
            json!({"title": t, "due_date": d}),
        )
        .await;
    }
    let titles = |v: Value| {
        v.as_array()
            .unwrap()
            .iter()
            .map(|i| i["title"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let v = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/issues?order_by=due_date"),
        Value::Null,
    )
    .await;
    assert_eq!(titles(v), ["soon", "late", "none"]);
    let v = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/issues?order_by=due_date&sort=desc"),
        Value::Null,
    )
    .await;
    assert_eq!(titles(v), ["late", "soon", "none"]);
}

#[tokio::test]
async fn c22_invalid_update_writes_nothing() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    let i = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues"),
        json!({"title": "t"}),
    )
    .await;
    let iid = i["iid"].as_i64().unwrap();
    let r = call(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/issues/{iid}"),
        json!({"title": "changed", "labels": "bug", "milestone_id": 999}),
    )
    .await;
    assert_eq!(r.status, 404);
    let r = call(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/issues/{iid}"),
        json!({"title": "changed", "labels": "bug", "state_event": "bogus"}),
    )
    .await;
    assert_eq!(r.status, 400);
    let i = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/issues/{iid}"),
        Value::Null,
    )
    .await;
    assert_eq!(
        (i["title"].as_str(), i["labels"].as_array().unwrap().len()),
        (Some("t"), 0)
    );
    assert!(notes(&e, &e.alice, pid, iid).await.is_empty());
    let labels: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM labels")
        .fetch_one(&e.app.db)
        .await
        .unwrap();
    assert_eq!(labels, 0);
}

#[tokio::test]
async fn c23_due_date_needs_reporter() {
    let e = env().await;
    let pid = project(&e, &e.alice, "public", false).await;
    let i = ok(
        &e.app,
        &e.bob,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues"),
        json!({"title": "t", "due_date": "2027-01-01"}),
    )
    .await;
    assert!(i["due_date"].is_null());
    let i = ok(
        &e.app,
        &e.bob,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/issues/{}", i["iid"]),
        json!({"due_date": "2027-01-01"}),
    )
    .await;
    assert!(i["due_date"].is_null());
}

#[tokio::test]
async fn c24_ambiguous_label_names_are_rejected() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    for n in ["a,b", "None", "any", "123"] {
        let r = call(
            &e.app,
            &e.alice,
            Method::POST,
            &format!("/api/v4/projects/{pid}/labels"),
            json!({"name": n, "color": "#ff0000"}),
        )
        .await;
        assert_eq!(r.status, 400, "{n}");
    }
    let r = call(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues"),
        json!({"title": "t", "labels": "42"}),
    )
    .await;
    assert_eq!(r.status, 400);
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/labels"),
        json!({"name": "v1.2", "color": "#ff0000"}),
    )
    .await;
}

#[tokio::test]
async fn c28_milestone_start_after_due_is_rejected() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    let r = call(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/milestones"),
        json!({"title": "m", "start_date": "2027-02-01", "due_date": "2027-01-01"}),
    )
    .await;
    assert_eq!(r.status, 400);
    let m = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/milestones"),
        json!({"title": "m", "due_date": "2027-01-01"}),
    )
    .await;
    let r = call(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/milestones/{}", m["id"]),
        json!({"start_date": "2027-03-01"}),
    )
    .await;
    assert_eq!(r.status, 400);
}

#[tokio::test]
async fn c29_unknown_order_by_is_rejected() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    let r = call(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/issues?order_by=bogus"),
        Value::Null,
    )
    .await;
    assert_eq!(r.status, 400);
    assert_eq!(r.json["error"], "order_by does not have a valid value");
}

// ---- Phase 1 (1.1) ----

pub(crate) async fn issue(e: &Env, u: &User, pid: i64, body: Value) -> Value {
    ok(
        &e.app,
        u,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues"),
        body,
    )
    .await
}

#[tokio::test]
async fn e1_1_scoped_labels_are_exclusive() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    let i = issue(
        &e,
        &e.alice,
        pid,
        json!({"title": "t", "labels": "prio::bassa,bug"}),
    )
    .await;
    let iid = i["iid"].as_i64().unwrap();
    let i = ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/issues/{iid}"),
        json!({"add_labels": "prio::alta"}),
    )
    .await;
    assert_eq!(i["labels"], json!(["bug", "prio::alta"]));
    let n = notes(&e, &e.alice, pid, iid).await;
    assert!(
        n.iter()
            .any(|b| b == r#"added ~"prio::alta" label and removed ~"prio::bassa" label"#),
        "{n:?}"
    );
}

#[tokio::test]
async fn e1_2_reactions_and_votes() {
    let e = env().await;
    let pid = project(&e, &e.alice, "internal", false).await;
    let i = issue(&e, &e.alice, pid, json!({"title": "t"})).await;
    let base = format!("/api/v4/projects/{pid}/issues/{}", i["iid"]);
    let a = ok(
        &e.app,
        &e.bob,
        Method::POST,
        &format!("{base}/award_emoji"),
        json!({"name": "thumbsup"}),
    )
    .await;
    assert_eq!(
        call(
            &e.app,
            &e.bob,
            Method::POST,
            &format!("{base}/award_emoji"),
            json!({"name": "thumbsup"})
        )
        .await
        .status,
        404
    );
    assert_eq!(
        call(
            &e.app,
            &e.bob,
            Method::POST,
            &format!("{base}/award_emoji"),
            json!({"name": "nope_not_emoji"})
        )
        .await
        .status,
        404
    );
    let v = ok(&e.app, &e.alice, Method::GET, &base, Value::Null).await;
    assert_eq!(
        (v["upvotes"].as_i64(), v["downvotes"].as_i64()),
        (Some(1), Some(0))
    );
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::DELETE,
            &format!("{base}/award_emoji/{}", a["id"]),
            Value::Null
        )
        .await
        .status,
        403
    );
    let n = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("{base}/notes"),
        json!({"body": "hi"}),
    )
    .await;
    ok(
        &e.app,
        &e.bob,
        Method::POST,
        &format!("{base}/notes/{}/award_emoji", n["id"]),
        json!({"name": "tada"}),
    )
    .await;
    let r = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/-/projects/{pid}/issues/{}/reactions", i["iid"]),
        Value::Null,
    )
    .await;
    assert_eq!(r["awards"].as_array().unwrap().len(), 1);
    assert_eq!(r["notes"][n["id"].to_string()][0]["name"], "tada");
    ok(
        &e.app,
        &e.bob,
        Method::DELETE,
        &format!("{base}/award_emoji/{}", a["id"]),
        Value::Null,
    )
    .await;
    let emojis = ok(&e.app, &e.alice, Method::GET, "/-/emojis", Value::Null).await;
    assert!(
        emojis
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["name"] == "tada")
    );
}

#[tokio::test]
async fn e1_5_description_versions_keep_the_previous_text() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    let i = issue(
        &e,
        &e.alice,
        pid,
        json!({"title": "t", "description": "one"}),
    )
    .await;
    let iid = i["iid"].as_i64().unwrap();
    for d in ["two", "three"] {
        ok(
            &e.app,
            &e.alice,
            Method::PUT,
            &format!("/api/v4/projects/{pid}/issues/{iid}"),
            json!({"description": d}),
        )
        .await;
    }
    let v = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/-/projects/{pid}/issues/{iid}/description_versions"),
        Value::Null,
    )
    .await;
    assert_eq!(v[0]["description"], "two");
    assert_eq!(v[1]["description"], "one");
    assert!(
        v[0]["diff"].as_str().unwrap().contains("-two\n+three"),
        "{v}"
    );
    assert!(v[0]["note_id"].as_i64().is_some());
}

#[tokio::test]
async fn e1_6_issue_threads() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    let i = issue(&e, &e.alice, pid, json!({"title": "t"})).await;
    let base = format!("/api/v4/projects/{pid}/issues/{}", i["iid"]);
    let n = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("{base}/notes"),
        json!({"body": "first"}),
    )
    .await;
    let d = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("{base}/discussions"),
        Value::Null,
    )
    .await;
    let did = d
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["notes"][0]["id"] == n["id"])
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("{base}/discussions/{did}/notes"),
        json!({"body": "reply"}),
    )
    .await;
    let t = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("{base}/discussions"),
        json!({"body": "new thread"}),
    )
    .await;
    assert_eq!(t["individual_note"], false);
    let d = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("{base}/discussions"),
        Value::Null,
    )
    .await;
    let th = d
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == did)
        .unwrap();
    assert_eq!(
        (
            th["individual_note"].as_bool(),
            th["notes"].as_array().unwrap().len()
        ),
        (Some(false), 2)
    );
}

#[tokio::test]
async fn e1_7_links_and_blocked() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    let a = issue(&e, &e.alice, pid, json!({"title": "a"})).await;
    let b = issue(&e, &e.alice, pid, json!({"title": "b"})).await;
    let base = format!("/api/v4/projects/{pid}/issues/{}", a["iid"]);
    let l = ok(&e.app, &e.alice, Method::POST, &format!("{base}/links"),
        json!({"target_project_id": pid.to_string(), "target_issue_iid": b["iid"], "link_type": "blocks"})).await;
    assert_eq!(l["link_type"], "blocks");
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::POST,
            &format!("{base}/links"),
            json!({"target_project_id": pid.to_string(), "target_issue_iid": b["iid"]})
        )
        .await
        .status,
        409
    );
    let from_b = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/issues/{}/links", b["iid"]),
        Value::Null,
    )
    .await;
    assert_eq!(from_b[0]["link_type"], "is_blocked_by");
    let blocked = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/-/projects/{pid}/blocked_issues"),
        Value::Null,
    )
    .await;
    assert_eq!(blocked["iids"], json!([b["iid"]]));
    assert_eq!(
        ok(&e.app, &e.alice, Method::GET, &base, Value::Null).await["blocking_issues_count"],
        1
    );
    ok(
        &e.app,
        &e.alice,
        Method::DELETE,
        &format!("{base}/links/{}", from_b[0]["issue_link_id"]),
        Value::Null,
    )
    .await;
    assert!(
        ok(
            &e.app,
            &e.alice,
            Method::GET,
            &format!("{base}/links"),
            Value::Null
        )
        .await
        .as_array()
        .unwrap()
        .is_empty()
    );
}

#[tokio::test]
async fn e1_8_toggle_task_is_idempotent() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    let i = issue(
        &e,
        &e.alice,
        pid,
        json!({"title": "t", "description": "- [ ] a\n- [ ] b"}),
    )
    .await;
    let url = format!("/-/projects/{pid}/issues/{}/toggle_task", i["iid"]);
    let v = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &url,
        json!({"index": 1, "checked": true}),
    )
    .await;
    assert_eq!(v["description"], "- [ ] a\n- [x] b");
    let v = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &url,
        json!({"index": 1, "checked": true}),
    )
    .await;
    assert_eq!(v["description"], "- [ ] a\n- [x] b");
    assert_eq!(v["task_completion_status"]["completed_count"], 1);
    let n = notes(&e, &e.alice, pid, i["iid"].as_i64().unwrap()).await;
    assert_eq!(
        n.iter()
            .filter(|b| b.starts_with("marked the checklist item **b** as completed"))
            .count(),
        1
    );
}

#[tokio::test]
async fn e1_9_quick_actions_only_comment_is_202() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/labels"),
        json!({"name": "bug", "color": "#ff0000"}),
    )
    .await;
    let i = issue(&e, &e.alice, pid, json!({"title": "t"})).await;
    let base = format!("/api/v4/projects/{pid}/issues/{}", i["iid"]);
    let r = call(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("{base}/notes"),
        json!({"body": "/label ~bug\n/assign me"}),
    )
    .await;
    assert_eq!(r.status, 202, "{}", r.json);
    assert_eq!(r.json["summary"].as_array().unwrap().len(), 2);
    let v = ok(&e.app, &e.alice, Method::GET, &base, Value::Null).await;
    assert_eq!(v["labels"], json!(["bug"]));
    assert_eq!(v["assignees"][0]["username"], "alice");
    let n = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("{base}/notes?per_page=100"),
        Value::Null,
    )
    .await;
    assert!(n.as_array().unwrap().iter().all(|x| x["system"] == true));
    // Text plus a command: the note keeps the text; code blocks and unknown commands stay text.
    let n = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("{base}/notes"),
        json!({"body": "done here\n/close\n```\n/reopen\n```\n/nonsense"}),
    )
    .await;
    assert_eq!(n["body"], "done here\n```\n/reopen\n```\n/nonsense");
    assert_eq!(
        ok(&e.app, &e.alice, Method::GET, &base, Value::Null).await["state"],
        "closed"
    );
    // Not allowed for a guest: stays text.
    let g = issue(&e, &e.alice, pid, json!({"title": "g"})).await;
    member(&e, &e.alice, pid, &e.bob, 10).await;
    let n = ok(
        &e.app,
        &e.bob,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues/{}/notes", g["iid"]),
        json!({"body": "/label ~bug"}),
    )
    .await;
    assert_eq!(n["body"], "/label ~bug");
}

#[tokio::test]
async fn e1_11_filters_statistics_and_order() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    let m = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/milestones"),
        json!({"title": "v1"}),
    )
    .await;
    issue(
        &e,
        &e.alice,
        pid,
        json!({"title": "a", "labels": "bug", "milestone_id": m["id"]}),
    )
    .await;
    issue(
        &e,
        &e.alice,
        pid,
        json!({"title": "b", "labels": "doc", "milestone_id": m["id"]}),
    )
    .await;
    issue(&e, &e.alice, pid, json!({"title": "c", "labels": "bug"})).await;
    let titles = |v: Value| {
        v.as_array()
            .unwrap()
            .iter()
            .map(|i| i["title"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    // What `glab issue list --not-label bug --milestone v1` asks for.
    let v = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/issues?not[labels]=bug&milestone=v1"),
        Value::Null,
    )
    .await;
    assert_eq!(titles(v), ["b"]);
    let v = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/issues?milestone_id=None"),
        Value::Null,
    )
    .await;
    assert_eq!(titles(v), ["c"]);
    let s = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/issues_statistics?labels=bug&state=closed"),
        Value::Null,
    )
    .await;
    assert_eq!(
        s["statistics"]["counts"],
        json!({"all": 2, "opened": 2, "closed": 0})
    );
    let a = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/issues?search=a"),
        Value::Null,
    )
    .await;
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues/{}/award_emoji", a[0]["iid"]),
        json!({"name": "thumbsup"}),
    )
    .await;
    let v = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/issues?order_by=popularity"),
        Value::Null,
    )
    .await;
    assert_eq!(titles(v)[0], "a");
    let v = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/issues?my_reaction_emoji=Any"),
        Value::Null,
    )
    .await;
    assert_eq!(titles(v), ["a"]);
    let v = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/milestones/{}/issues", m["id"]),
        Value::Null,
    )
    .await;
    assert_eq!(v.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn e1_12_board_moves_and_order_survive_reload() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", false).await;
    let b = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/boards"),
        json!({"name": "Development"}),
    )
    .await;
    for n in ["todo", "doing"] {
        ok(
            &e.app,
            &e.alice,
            Method::POST,
            &format!("/api/v4/projects/{pid}/labels"),
            json!({"name": n, "color": "#ff0000"}),
        )
        .await;
    }
    let labels = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/labels"),
        Value::Null,
    )
    .await;
    for l in labels.as_array().unwrap() {
        ok(
            &e.app,
            &e.alice,
            Method::POST,
            &format!("/api/v4/projects/{pid}/boards/{}/lists", b["id"]),
            json!({"label_id": l["id"]}),
        )
        .await;
    }
    let x = issue(&e, &e.alice, pid, json!({"title": "x", "labels": "todo"})).await;
    let y = issue(&e, &e.alice, pid, json!({"title": "y", "labels": "todo"})).await;
    let z = issue(&e, &e.alice, pid, json!({"title": "z", "labels": "todo"})).await;
    // Card x: todo -> doing.
    let v = ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/issues/{}", x["iid"]),
        json!({"add_labels": "doing", "remove_labels": "todo"}),
    )
    .await;
    assert_eq!(v["labels"], json!(["doing"]));
    // z above y in the todo list.
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/issues/{}/reorder", z["iid"]),
        json!({"move_after_id": y["id"]}),
    )
    .await;
    let order = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/issues?labels=todo&order_by=relative_position"),
        Value::Null,
    )
    .await;
    assert_eq!(
        order
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["title"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["z", "y"]
    );
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/issues/{}/reorder", z["iid"]),
        json!({"move_before_id": y["id"]}),
    )
    .await;
    let order = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/issues?labels=todo&order_by=relative_position"),
        Value::Null,
    )
    .await;
    assert_eq!(
        order
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["title"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["y", "z"]
    );
    // Open list: issues without any list label.
    let open = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/issues?state=opened&not[labels]=todo,doing"),
        Value::Null,
    )
    .await;
    assert!(open.as_array().unwrap().is_empty());
    let lists = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/boards/{}/lists", b["id"]),
        Value::Null,
    )
    .await;
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!(
            "/api/v4/projects/{pid}/boards/{}/lists/{}",
            b["id"], lists[1]["id"]
        ),
        json!({"position": 0}),
    )
    .await;
    let lists = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/boards/{}/lists", b["id"]),
        Value::Null,
    )
    .await;
    assert_eq!(lists[0]["label"]["name"], "todo");
}

#[tokio::test]
async fn e1_13_snooze_marked_and_build_failed() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let i = issue(&e, &e.alice, pid, json!({"title": "t"})).await;
    let r = call(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues/{}/todo", i["iid"]),
        Value::Null,
    )
    .await;
    assert_eq!(
        (r.status, r.json["action_name"].as_str()),
        (StatusCode::CREATED, Some("marked"))
    );
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::POST,
            &format!("/api/v4/projects/{pid}/issues/{}/todo", i["iid"]),
            Value::Null
        )
        .await
        .status,
        304
    );
    let id = r.json["id"].as_i64().unwrap();
    let until = crate::db::in_secs(3600);
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/-/todos/{id}/snooze"),
        json!({"until": until}),
    )
    .await;
    assert_eq!(
        todos(&e, &e.alice).await.1,
        Some(0),
        "snoozed todo leaves list and counter"
    );
    let s = ok(
        &e.app,
        &e.alice,
        Method::GET,
        "/-/todos/snoozed",
        Value::Null,
    )
    .await;
    assert_eq!(s[0]["snoozed_until"], until);
    // Expiry: the snooze instant passes.
    sqlx::query("UPDATE todos SET snoozed_until = ? WHERE id = ?")
        .bind(crate::db::in_secs(-1))
        .bind(id)
        .execute(&e.app.db)
        .await
        .unwrap();
    assert_eq!(todos(&e, &e.alice).await.1, Some(1));
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/todos/{id}/mark_as_done"),
        Value::Null,
    )
    .await;
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/-/todos/{id}/restore"),
        Value::Null,
    )
    .await;
    assert_eq!(todos(&e, &e.alice).await.1, Some(1));
    // A failed pipeline at the head of an MR.
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/repository/branches"),
        json!({"branch": "f", "ref": "main"}),
    )
    .await;
    let mr = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/merge_requests"),
        json!({"source_branch": "f", "target_branch": "main", "title": "m"}),
    )
    .await;
    let pl = crate::ci::pipeline::PipelineRow {
        id: 1,
        project_id: pid,
        iid: 1,
        r#ref: "f".into(),
        tag: false,
        sha: mr["sha"].as_str().unwrap().into(),
        before_sha: String::new(),
        source: "push".into(),
        status: "failed".into(),
        user_id: Some(e.bob.id),
        yaml_errors: None,
        protected: false,
        created_at: String::new(),
        updated_at: String::new(),
        started_at: None,
        finished_at: None,
        committed_at: None,
        parent_pipeline_id: None,
        mcp_projects: None,
    };
    crate::api::mrs::pipeline_failed(&e.app, &pl).await.unwrap();
    let (_, _, v) = todos(&e, &e.alice).await;
    assert!(
        v.as_array()
            .unwrap()
            .iter()
            .any(|t| t["action_name"] == "build_failed"),
        "{v}"
    );
}

#[tokio::test]
async fn e1_10_templates_from_the_default_branch() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/repository/files/.gitlab%2Fissue_templates%2FBug.md"),
        json!({"branch": "main", "content": "## Steps\n/label ~bug\n", "commit_message": "tpl"}),
    )
    .await;
    let l = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/templates/issues"),
        Value::Null,
    )
    .await;
    assert_eq!(l, json!([{"key": "Bug", "name": "Bug"}]));
    let t = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/templates/issues/Bug"),
        Value::Null,
    )
    .await;
    assert_eq!(t["content"], "## Steps\n/label ~bug\n");
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::GET,
            &format!("/api/v4/projects/{pid}/templates/issues/Nope"),
            Value::Null
        )
        .await
        .status,
        404
    );
    assert!(
        ok(
            &e.app,
            &e.alice,
            Method::GET,
            &format!("/api/v4/projects/{pid}/templates/merge_requests"),
            Value::Null
        )
        .await
        .as_array()
        .unwrap()
        .is_empty()
    );
    // The template's quick actions run at creation (labels must exist, as in GitLab).
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/labels"),
        json!({"name": "bug", "color": "#ff0000"}),
    )
    .await;
    let i = issue(
        &e,
        &e.alice,
        pid,
        json!({"title": "t", "description": t["content"]}),
    )
    .await;
    let i = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/issues/{}", i["iid"]),
        Value::Null,
    )
    .await;
    assert_eq!(
        (i["labels"].clone(), i["description"].as_str()),
        (json!(["bug"]), Some("## Steps"))
    );
}

// ---- Phase 2 (1.2) ----

pub(crate) fn sh(dir: &std::path::Path, cmd: &str, envs: &[(&str, &str)]) -> String {
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .current_dir(dir)
        .envs(envs.iter().copied())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{cmd}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A commit signed by `signing` (git `-c` flags), fetched into the project's repository.
pub(crate) fn signed_commit(
    e: &Env,
    pid: i64,
    work: &std::path::Path,
    signing: &str,
    email: &str,
    envs: &[(&str, &str)],
) -> String {
    sh(
        work,
        "git init -q -b main . 2>/dev/null || true; echo $RANDOM >> f; git add f",
        envs,
    );
    sh(
        work,
        &format!("git -c user.name=Signer -c user.email={email} {signing} commit -q -S -m signed"),
        envs,
    );
    let sha = sh(work, "git rev-parse HEAD", envs);
    let bare = e.app.cfg.repo_path(pid);
    sh(
        work,
        &format!(
            "git -C {} fetch -q {} +main:refs/heads/signed-{}",
            bare.display(),
            work.display(),
            &sha[..8]
        ),
        envs,
    );
    sha
}

pub(crate) async fn admin(e: &Env, u: &User) -> User {
    sqlx::query("UPDATE users SET is_admin = 1 WHERE id = ?")
        .bind(u.id)
        .execute(&e.app.db)
        .await
        .unwrap();
    crate::auth::user_by_id(&e.app, u.id)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn e2_1_only_confirmed_emails_attribute_commits() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let commit = |email: &'static str| {
        let e = &e;
        async move {
            ok(&e.app, &e.alice, Method::POST, &format!("/api/v4/projects/{pid}/repository/files/x{}.txt", crypto::random_alnum(4)),
                json!({"branch": "main", "content": "x", "commit_message": "c", "author_email": email, "author_name": "Alice Work"})).await;
            ok(
                &e.app,
                &e.alice,
                Method::GET,
                &format!("/api/v4/projects/{pid}/repository/commits?per_page=1"),
                Value::Null,
            )
            .await[0]
                .clone()
        }
    };
    let em = ok(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/user/emails",
        json!({"email": "alice@work.example"}),
    )
    .await;
    assert!(em["confirmed_at"].is_null());
    // An unproven claim takes the address from nobody; a confirmed one ends the other claims.
    let claim = json!({"email": "ALICE@work.example"});
    ok(
        &e.app,
        &e.bob,
        Method::POST,
        "/api/v4/user/emails",
        claim.clone(),
    )
    .await;
    assert!(
        commit("alice@work.example").await["author"].is_null(),
        "unconfirmed email must not attribute"
    );
    let root = admin(&e, &e.carol).await;
    let uri = format!("/-/admin/users/{}/emails/{}/confirm", e.alice.id, em["id"]);
    let h = super::security_tests::session(&e, &root, "full").await;
    let r = super::security_tests::raw(&e.app, Method::POST, &uri, &h, Value::Null).await;
    assert_eq!(r.0, 200, "{}", r.2);
    assert_eq!(
        commit("alice@work.example").await["author"]["username"],
        "alice"
    );
    let mine = ok(
        &e.app,
        &e.bob,
        Method::GET,
        "/api/v4/user/emails",
        Value::Null,
    )
    .await;
    assert_eq!(mine, json!([]));
    let r = call(&e.app, &e.bob, Method::POST, "/api/v4/user/emails", claim).await;
    assert_eq!(r.status, 400);
    // Choosing the noreply address for web commits.
    sqlx::query(
        "UPDATE users SET commit_email_id = 0, public_email = 'alice@work.example' WHERE id = ?",
    )
    .bind(e.alice.id)
    .execute(&e.app.db)
    .await
    .unwrap();
    let a = crate::auth::user_by_id(&e.app, e.alice.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        crate::git::cmd::user_email(&e.app, &a).await,
        "alice@users.noreply.git.example.test"
    );
    ok(
        &e.app,
        &e.alice,
        Method::DELETE,
        &format!("/api/v4/user/emails/{}", em["id"]),
        Value::Null,
    )
    .await;
    let a = crate::auth::user_by_id(&e.app, e.alice.id)
        .await
        .unwrap()
        .unwrap();
    assert!(
        a.public_email.is_none(),
        "a removed address stops being the public email"
    );
}

#[tokio::test]
async fn e2_3_ssh_signatures() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let work = std::env::temp_dir().join(format!("gitrs-sig-{}", crypto::random_alnum(8)));
    std::fs::create_dir_all(&work).unwrap();
    sh(&work, "ssh-keygen -q -t ed25519 -N '' -C test -f key", &[]);
    let pubkey = std::fs::read_to_string(work.join("key.pub")).unwrap();
    let signing = "-c gpg.format=ssh -c user.signingkey=key";
    let sha = signed_commit(
        &e,
        pid,
        &work,
        signing,
        "alice@users.noreply.git.example.test",
        &[],
    );
    let url = format!("/api/v4/projects/{pid}/repository/commits/{sha}/signature");
    let s = ok(&e.app, &e.alice, Method::GET, &url, Value::Null).await;
    assert_eq!(
        (
            s["signature_type"].as_str(),
            s["verification_status"].as_str()
        ),
        (Some("SSH"), Some("unknown_key"))
    );
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::POST,
            "/api/v4/user/keys",
            json!({"title": "k", "key": pubkey, "usage_type": "auth"})
        )
        .await
        .status,
        400
    );
    let k = ok(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/user/keys",
        json!({"title": "k", "key": pubkey}),
    )
    .await;
    assert_eq!(
        ok(&e.app, &e.alice, Method::GET, &url, Value::Null).await["verification_status"],
        "verified"
    );
    let b = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/-/projects/{pid}/commit_signatures?shas[]={sha}"),
        Value::Null,
    )
    .await;
    assert_eq!(b[&sha]["user"]["username"], "alice");
    ok(
        &e.app,
        &e.alice,
        Method::DELETE,
        &format!("/api/v4/user/keys/{}", k["id"]),
        Value::Null,
    )
    .await;
    assert_eq!(
        ok(&e.app, &e.alice, Method::GET, &url, Value::Null).await["verification_status"],
        "unknown_key"
    );
    // Bob's valid signature on a commit with Alice's email is never verified (criterion 15).
    ok(
        &e.app,
        &e.bob,
        Method::POST,
        "/api/v4/user/keys",
        json!({"title": "k", "key": pubkey}),
    )
    .await;
    assert_eq!(
        ok(&e.app, &e.alice, Method::GET, &url, Value::Null).await["verification_status"],
        "other_user"
    );
    let sha2 = signed_commit(&e, pid, &work, signing, "nobody@else.example", &[]);
    let s2 = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/repository/commits/{sha2}/signature"),
        Value::Null,
    )
    .await;
    assert_eq!(s2["verification_status"], "same_user_different_email");
    let unsigned = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/repository/commits?ref_name=main"),
        Value::Null,
    )
    .await;
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::GET,
            &format!(
                "/api/v4/projects/{pid}/repository/commits/{}/signature",
                unsigned[0]["id"].as_str().unwrap()
            ),
            Value::Null
        )
        .await
        .status,
        404
    );
    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test]
async fn e2_3_gpg_signatures() {
    if std::process::Command::new("gpg")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("gpg not installed: skipped");
        return;
    }
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let work = std::env::temp_dir().join(format!("gitrs-gpg-{}", crypto::random_alnum(8)));
    let home = work.join("gnupg");
    std::fs::create_dir_all(&home).unwrap();
    let h = home.display().to_string();
    let envs = [("GNUPGHOME", h.as_str())];
    sh(
        &work,
        "chmod 700 gnupg && gpg --batch --pinentry-mode loopback --passphrase '' --quick-gen-key 'Alice <alice@users.noreply.git.example.test>' ed25519 sign never 2>/dev/null",
        &envs,
    );
    let armored = sh(
        &work,
        "gpg --armor --export alice@users.noreply.git.example.test",
        &envs,
    );
    let keyid = sh(
        &work,
        "gpg --list-keys --with-colons | awk -F: '/^pub/{print $5; exit}'",
        &envs,
    );
    let signing = format!("-c gpg.format=openpgp -c user.signingkey={keyid}");
    let sha = signed_commit(
        &e,
        pid,
        &work,
        &signing,
        "alice@users.noreply.git.example.test",
        &envs,
    );
    let url = format!("/api/v4/projects/{pid}/repository/commits/{sha}/signature");
    assert_eq!(
        ok(&e.app, &e.alice, Method::GET, &url, Value::Null).await["verification_status"],
        "unknown_key"
    );
    let k = ok(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/user/gpg_keys",
        json!({"key": armored}),
    )
    .await;
    let s = ok(&e.app, &e.alice, Method::GET, &url, Value::Null).await;
    assert_eq!(
        (
            s["signature_type"].as_str(),
            s["verification_status"].as_str()
        ),
        (Some("PGP"), Some("verified")),
        "{s}"
    );
    assert_eq!(s["gpg_key_primary_keyid"], keyid);
    ok(
        &e.app,
        &e.alice,
        Method::DELETE,
        &format!("/api/v4/user/gpg_keys/{}", k["id"]),
        Value::Null,
    )
    .await;
    assert_eq!(
        ok(&e.app, &e.alice, Method::GET, &url, Value::Null).await["verification_status"],
        "unknown_key"
    );
    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test]
async fn e2_4_status() {
    let e = env().await;
    let s = ok(
        &e.app,
        &e.alice,
        Method::PUT,
        "/api/v4/user/status",
        json!({"emoji": "coffee", "message": "away", "availability": "busy"}),
    )
    .await;
    assert_eq!(
        (s["emoji"].as_str(), s["availability"].as_str()),
        (Some("coffee"), Some("busy"))
    );
    let a = crate::auth::user_by_id(&e.app, e.alice.id)
        .await
        .unwrap()
        .unwrap();
    let s = ok(
        &e.app,
        &a,
        Method::PATCH,
        "/api/v4/user/status",
        json!({"message": "back soon"}),
    )
    .await;
    assert_eq!(
        (s["emoji"].as_str(), s["message"].as_str()),
        (Some("coffee"), Some("back soon"))
    );
    assert_eq!(
        call(
            &e.app,
            &a,
            Method::PUT,
            "/api/v4/user/status",
            json!({"emoji": "not_an_emoji_x"})
        )
        .await
        .status,
        400
    );
    assert_eq!(
        call(
            &e.app,
            &a,
            Method::PUT,
            "/api/v4/user/status",
            json!({"message": "x".repeat(101)})
        )
        .await
        .status,
        400
    );
    sqlx::query("UPDATE users SET status_clear_at = ? WHERE id = ?")
        .bind(crate::db::in_secs(-1))
        .bind(e.alice.id)
        .execute(&e.app.db)
        .await
        .unwrap();
    let s = ok(
        &e.app,
        &e.bob,
        Method::GET,
        "/api/v4/users/alice/status",
        Value::Null,
    )
    .await;
    assert!(s["message"].is_null(), "expired status is cleared");
}

// ---- Phase 3 (1.3) ----

pub(crate) async fn put_file(
    e: &Env,
    u: &User,
    pid: i64,
    branch: &str,
    path: &str,
    content: &str,
    start: Option<&str>,
) {
    let enc = path.replace('/', "%2F");
    let at = start.unwrap_or(branch);
    let exists = call(
        &e.app,
        u,
        Method::GET,
        &format!("/api/v4/projects/{pid}/repository/files/{enc}?ref={at}"),
        Value::Null,
    )
    .await
    .status
    .is_success();
    let mut body =
        json!({"branch": branch, "content": content, "commit_message": format!("edit {path}")});
    if let Some(s) = start {
        body["start_branch"] = json!(s);
    }
    let method = if exists { Method::PUT } else { Method::POST };
    ok(
        &e.app,
        u,
        method,
        &format!("/api/v4/projects/{pid}/repository/files/{enc}"),
        body,
    )
    .await;
}

pub(crate) async fn mr(e: &Env, u: &User, pid: i64, source: &str) -> Value {
    ok(
        &e.app,
        u,
        Method::POST,
        &format!("/api/v4/projects/{pid}/merge_requests"),
        json!({"source_branch": source, "target_branch": "main", "title": format!("MR {source}")}),
    )
    .await
}

#[tokio::test]
async fn e3_1_suggestions() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, pid, &e.bob, 30).await;
    put_file(
        &e,
        &e.alice,
        pid,
        "f",
        "a.txt",
        "one\ntwo\nthree\n",
        Some("main"),
    )
    .await;
    let m = mr(&e, &e.alice, pid, "f").await;
    let base = format!("/api/v4/projects/{pid}/merge_requests/{}", m["iid"]);
    let refs = ok(&e.app, &e.alice, Method::GET, &base, Value::Null).await["diff_refs"].clone();
    let pos = json!({"position_type": "text", "base_sha": refs["base_sha"], "start_sha": refs["start_sha"], "head_sha": refs["head_sha"],
        "new_path": "a.txt", "old_path": "a.txt", "new_line": 2});
    let d = ok(
        &e.app,
        &e.bob,
        Method::POST,
        &format!("{base}/discussions"),
        json!({"body": "```suggestion:-0+0\nTWO\n```", "position": pos}),
    )
    .await;
    let s = &d["notes"][0]["suggestions"][0];
    assert_eq!(
        (s["appliable"].as_bool(), s["from_content"].as_str()),
        (Some(true), Some("two\n")),
        "{d}"
    );
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/suggestions/{}/apply", s["id"]),
        json!({}),
    )
    .await;
    let c = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/repository/commits?ref_name=f&per_page=1"),
        Value::Null,
    )
    .await;
    assert!(
        c[0]["message"]
            .as_str()
            .unwrap()
            .contains("Co-authored-by: bob <bob@users.noreply.git.example.test>"),
        "{}",
        c[0]["message"]
    );
    let raw = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/repository/files/a.txt?ref=f"),
        Value::Null,
    )
    .await;
    assert_eq!(
        base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            raw["content"].as_str().unwrap()
        )
        .unwrap(),
        b"one\nTWO\nthree\n"
    );
    let ds = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("{base}/discussions"),
        Value::Null,
    )
    .await;
    let th = ds
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == d["id"])
        .unwrap();
    assert_eq!(
        (
            th["resolved"].as_bool(),
            th["notes"][0]["suggestions"][0]["applied"].as_bool()
        ),
        (Some(true), Some(true))
    );
    // A second suggestion becomes inapplicable after a push that changes its lines.
    let refs = ok(&e.app, &e.alice, Method::GET, &base, Value::Null).await["diff_refs"].clone();
    let pos = json!({"position_type": "text", "base_sha": refs["base_sha"], "start_sha": refs["start_sha"], "head_sha": refs["head_sha"],
        "new_path": "a.txt", "old_path": "a.txt", "new_line": 3});
    let d2 = ok(
        &e.app,
        &e.bob,
        Method::POST,
        &format!("{base}/discussions"),
        json!({"body": "```suggestion\nTHREE\n```", "position": pos}),
    )
    .await;
    put_file(&e, &e.alice, pid, "f", "a.txt", "one\nTWO\n3\n", None).await;
    let sid = d2["notes"][0]["suggestions"][0]["id"].clone();
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::PUT,
            &format!("/api/v4/suggestions/{sid}/apply"),
            json!({})
        )
        .await
        .status,
        400
    );
}

#[tokio::test]
async fn e3_2_drafts_are_private_until_submitted() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, pid, &e.bob, 30).await;
    put_file(&e, &e.alice, pid, "f", "a.txt", "x\n", Some("main")).await;
    let m = ok(&e.app, &e.alice, Method::POST, &format!("/api/v4/projects/{pid}/merge_requests"),
        json!({"source_branch": "f", "target_branch": "main", "title": "t", "reviewer_ids": [e.bob.id]})).await;
    let base = format!("/api/v4/projects/{pid}/merge_requests/{}", m["iid"]);
    ok(
        &e.app,
        &e.bob,
        Method::POST,
        &format!("{base}/draft_notes"),
        json!({"note": "draft one"}),
    )
    .await;
    let r = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("{base}/reviewers"),
        Value::Null,
    )
    .await;
    assert_eq!(r[0]["state"], "review_started");
    assert!(
        ok(
            &e.app,
            &e.alice,
            Method::GET,
            &format!("{base}/draft_notes"),
            Value::Null
        )
        .await
        .as_array()
        .unwrap()
        .is_empty()
    );
    let n = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("{base}/notes"),
        Value::Null,
    )
    .await;
    assert!(
        n.as_array()
            .unwrap()
            .iter()
            .all(|x| x["body"] != "draft one"),
        "draft visible before submit"
    );
    ok(
        &e.app,
        &e.bob,
        Method::POST,
        &format!("/-/projects/{pid}/merge_requests/{}/review", m["iid"]),
        json!({"summary": "LGTM", "outcome": "approve"}),
    )
    .await;
    let n = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("{base}/notes?per_page=100"),
        Value::Null,
    )
    .await;
    let bodies: Vec<&str> = n
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|x| x["body"].as_str())
        .collect();
    assert!(
        bodies.contains(&"draft one") && bodies.contains(&"LGTM"),
        "{bodies:?}"
    );
    assert_eq!(
        ok(
            &e.app,
            &e.alice,
            Method::GET,
            &format!("{base}/reviewers"),
            Value::Null
        )
        .await[0]["state"],
        "approved"
    );
    let (_, _, t) = todos(&e, &e.alice).await;
    assert!(
        t.as_array()
            .unwrap()
            .iter()
            .any(|t| t["action_name"] == "review_submitted")
    );
}

#[tokio::test]
async fn e3_3_conflicts_rebase_cherry_pick_revert() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, pid, &e.bob, 30).await;
    put_file(&e, &e.alice, pid, "main", "c.txt", "base\n", None).await;
    put_file(&e, &e.alice, pid, "f", "c.txt", "source\n", Some("main")).await;
    put_file(&e, &e.alice, pid, "main", "c.txt", "target\n", None).await;
    let m = mr(&e, &e.alice, pid, "f").await;
    let iid = m["iid"].as_i64().unwrap();
    let c = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/-/projects/{pid}/merge_requests/{iid}/conflicts"),
        Value::Null,
    )
    .await;
    assert_eq!(
        (
            c["resolvable"].as_bool(),
            c["files"][0]["sections"][0]["type"].as_str()
        ),
        (Some(true), Some("conflict")),
        "{c}"
    );
    // Stale SHAs: 409.
    let bad = call(&e.app, &e.alice, Method::POST, &format!("/-/projects/{pid}/merge_requests/{iid}/conflicts/resolve"),
        json!({"source_sha": c["target_sha"], "target_sha": c["target_sha"], "files": [{"path": "c.txt", "content": "both\n"}]})).await;
    assert_eq!(bad.status, 409);
    ok(&e.app, &e.alice, Method::POST, &format!("/-/projects/{pid}/merge_requests/{iid}/conflicts/resolve"),
        json!({"source_sha": c["source_sha"], "target_sha": c["target_sha"], "files": [{"path": "c.txt", "content": "both\n"}]})).await;
    let st = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/merge_requests/{iid}"),
        Value::Null,
    )
    .await;
    assert_eq!(st["detailed_merge_status"], "mergeable", "{st}");
    // Rebase keeps the authors of 3 commits.
    put_file(&e, &e.alice, pid, "r", "r1.txt", "1\n", Some("main")).await;
    put_file(&e, &e.bob, pid, "r", "r2.txt", "2\n", None).await;
    put_file(&e, &e.alice, pid, "r", "r3.txt", "3\n", None).await;
    put_file(&e, &e.alice, pid, "main", "other.txt", "o\n", None).await;
    let r = mr(&e, &e.alice, pid, "r").await;
    let rr = call(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/merge_requests/{}/rebase", r["iid"]),
        Value::Null,
    )
    .await;
    assert_eq!(rr.status, 202);
    crate::api::mr_ops::rebase_job(&e.app, &json!({"mr_id": r["id"], "user_id": e.alice.id}))
        .await
        .unwrap();
    let commits = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/repository/commits?ref_name=r&per_page=4"),
        Value::Null,
    )
    .await;
    let authors: Vec<&str> = commits
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["author_name"].as_str().unwrap())
        .collect();
    assert_eq!(&authors[..3], ["alice", "bob", "alice"]);
    assert_eq!(
        commits[3]["title"], "edit other.txt",
        "rebased onto the target"
    );
    // A conflicting rebase leaves the branch untouched and says why.
    put_file(&e, &e.alice, pid, "k", "c.txt", "k\n", Some("main")).await;
    put_file(&e, &e.alice, pid, "main", "c.txt", "main again\n", None).await;
    let k = mr(&e, &e.alice, pid, "k").await;
    let before = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/repository/branches/k"),
        Value::Null,
    )
    .await["commit"]["id"]
        .clone();
    call(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/merge_requests/{}/rebase", k["iid"]),
        Value::Null,
    )
    .await;
    crate::api::mr_ops::rebase_job(&e.app, &json!({"mr_id": k["id"], "user_id": e.alice.id}))
        .await
        .unwrap();
    let after = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/repository/branches/k"),
        Value::Null,
    )
    .await["commit"]["id"]
        .clone();
    assert_eq!(before, after);
    let km = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/merge_requests/{}", k["iid"]),
        Value::Null,
    )
    .await;
    assert!(
        km["merge_error"].as_str().unwrap().contains("conflict"),
        "{km}"
    );
    // Cherry-pick and revert.
    put_file(&e, &e.alice, pid, "p", "pick.txt", "picked\n", Some("main")).await;
    let sha = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/repository/branches/p"),
        Value::Null,
    )
    .await["commit"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/repository/branches"),
        json!({"branch": "q", "ref": "main"}),
    )
    .await;
    let pc = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/repository/commits/{sha}/cherry_pick"),
        json!({"branch": "q"}),
    )
    .await;
    assert!(
        pc["message"]
            .as_str()
            .unwrap()
            .contains(&format!("(cherry picked from commit {sha})"))
    );
    let again = call(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/repository/commits/{sha}/cherry_pick"),
        json!({"branch": "q"}),
    )
    .await;
    assert_eq!(
        (again.status, again.json["error_code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("empty"))
    );
    let rv = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!(
            "/api/v4/projects/{pid}/repository/commits/{}/revert",
            pc["id"].as_str().unwrap()
        ),
        json!({"branch": "q"}),
    )
    .await;
    assert!(rv["title"].as_str().unwrap().starts_with("Revert \""));
}

#[tokio::test]
async fn e3_3_many_conflicts_are_resolved_locally() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let files = |v: &str| {
        (0..21)
            .map(|i| json!({"action": "create", "file_path": format!("f{i}.txt"), "content": v}))
            .collect::<Vec<_>>()
    };
    let upd = |v: &str| {
        (0..21)
            .map(|i| json!({"action": "update", "file_path": format!("f{i}.txt"), "content": v}))
            .collect::<Vec<_>>()
    };
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/repository/commits"),
        json!({"branch": "main", "commit_message": "files", "actions": files("base\n")}),
    )
    .await;
    ok(&e.app, &e.alice, Method::POST, &format!("/api/v4/projects/{pid}/repository/commits"), json!({"branch": "s", "start_branch": "main", "commit_message": "s", "actions": upd("s\n")})).await;
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/repository/commits"),
        json!({"branch": "main", "commit_message": "t", "actions": upd("t\n")}),
    )
    .await;
    let m = mr(&e, &e.alice, pid, "s").await;
    let c = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/-/projects/{pid}/merge_requests/{}/conflicts", m["iid"]),
        Value::Null,
    )
    .await;
    assert_eq!(c["resolvable"], false);
    assert!(
        c["commands"]
            .as_str()
            .unwrap()
            .contains("git merge 'origin/main'\n")
    );
}

#[tokio::test]
async fn e3_4_auto_merge_and_code_owners() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    member(&e, &e.alice, pid, &e.bob, 30).await;
    // Auto-merge waits for the head pipeline.
    put_file(&e, &e.alice, pid, "a", "a.txt", "a\n", Some("main")).await;
    let m = mr(&e, &e.alice, pid, "a").await;
    let head = m["sha"].as_str().unwrap().to_string();
    let plid: i64 = sqlx::query_scalar("INSERT INTO pipelines (project_id, iid, ref, tag, sha, before_sha, source, status, created_at, updated_at) VALUES (?, 99, 'a', 0, ?, '', 'push', 'running', '', '') RETURNING id")
        .bind(pid).bind(&head).fetch_one(&e.app.db).await.unwrap();
    let v = ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/merge_requests/{}/merge", m["iid"]),
        json!({"merge_when_pipeline_succeeds": true}),
    )
    .await;
    assert_eq!(
        (
            v["state"].as_str(),
            v["merge_when_pipeline_succeeds"].as_bool()
        ),
        (Some("opened"), Some(true))
    );
    sqlx::query("UPDATE pipelines SET status = 'success' WHERE id = ?")
        .bind(plid)
        .execute(&e.app.db)
        .await
        .unwrap();
    let pl = crate::ci::pipeline::pipeline(&e.app, plid)
        .await
        .unwrap()
        .unwrap();
    crate::api::mrs::pipeline_succeeded(&e.app, &pl)
        .await
        .unwrap();
    crate::api::mrs::auto_merge_job(&e.app, &json!({"mr_id": m["id"]}))
        .await
        .unwrap();
    assert_eq!(
        ok(
            &e.app,
            &e.alice,
            Method::GET,
            &format!("/api/v4/projects/{pid}/merge_requests/{}", m["iid"]),
            Value::Null
        )
        .await["state"],
        "merged"
    );
    // A new push cancels it.
    put_file(&e, &e.alice, pid, "b", "b.txt", "b\n", Some("main")).await;
    let m2 = mr(&e, &e.alice, pid, "b").await;
    sqlx::query("INSERT INTO pipelines (project_id, iid, ref, tag, sha, before_sha, source, status, created_at, updated_at) VALUES (?, 100, 'b', 0, ?, '', 'push', 'running', '', '')")
        .bind(pid).bind(m2["sha"].as_str().unwrap()).execute(&e.app.db).await.unwrap();
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/merge_requests/{}/merge", m2["iid"]),
        json!({"auto_merge": true}),
    )
    .await;
    put_file(&e, &e.alice, pid, "b", "b.txt", "b2\n", None).await;
    let v = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/merge_requests/{}", m2["iid"]),
        Value::Null,
    )
    .await;
    assert_eq!(v["merge_when_pipeline_succeeds"], false);
    assert!(
        notes_mr(&e, pid, m2["iid"].as_i64().unwrap())
            .await
            .iter()
            .any(|b| b.starts_with("aborted the automatic merge"))
    );
    // CODEOWNERS with code_owner_approval_required: the owner must approve.
    put_file(&e, &e.alice, pid, "main", "CODEOWNERS", "*.rs @bob\n", None).await;
    ok(
        &e.app,
        &e.alice,
        Method::PATCH,
        &format!("/api/v4/projects/{pid}/protected_branches/main"),
        json!({"code_owner_approval_required": true}),
    )
    .await;
    put_file(
        &e,
        &e.alice,
        pid,
        "c",
        "lib.rs",
        "fn x() {}\n",
        Some("main"),
    )
    .await;
    let m3 = mr(&e, &e.alice, pid, "c").await;
    let base = format!("/api/v4/projects/{pid}/merge_requests/{}", m3["iid"]);
    let st = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("{base}/approval_state"),
        Value::Null,
    )
    .await;
    let rule = st["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["rule_type"] == "code_owner")
        .unwrap()
        .clone();
    assert_eq!(
        (rule["approved"].as_bool(), rule["file_paths"][0].as_str()),
        (Some(false), Some("lib.rs")),
        "{st}"
    );
    assert_eq!(
        ok(&e.app, &e.alice, Method::GET, &base, Value::Null).await["detailed_merge_status"],
        "not_approved"
    );
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::POST,
            &format!("{base}/approve"),
            json!({})
        )
        .await
        .status,
        401,
        "the author may not approve"
    );
    assert!(
        !call(
            &e.app,
            &e.alice,
            Method::PUT,
            &format!("{base}/merge"),
            json!({})
        )
        .await
        .status
        .is_success()
    );
    ok(
        &e.app,
        &e.bob,
        Method::POST,
        &format!("{base}/approve"),
        json!({}),
    )
    .await;
    assert_eq!(
        ok(&e.app, &e.alice, Method::GET, &base, Value::Null).await["detailed_merge_status"],
        "mergeable"
    );
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("{base}/merge"),
        json!({}),
    )
    .await;
    // Approval rules API.
    let r = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/approval_rules"),
        json!({"name": "QA", "approvals_required": 1, "user_ids": [e.carol.id]}),
    )
    .await;
    assert_eq!(r["eligible_approvers"][0]["username"], "carol");
}

async fn notes_mr(e: &Env, pid: i64, iid: i64) -> Vec<String> {
    ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/merge_requests/{iid}/notes?per_page=100"),
        Value::Null,
    )
    .await
    .as_array()
    .unwrap()
    .iter()
    .map(|n| n["body"].as_str().unwrap().to_string())
    .collect()
}

#[tokio::test]
async fn e3_4_merge_request_pipelines() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let ci = "mr:\n  script: echo mr\n  rules:\n    - if: $CI_PIPELINE_SOURCE == \"merge_request_event\"\nbranch:\n  script: echo branch\n";
    put_file(&e, &e.alice, pid, "main", ".gitlab-ci.yml", ci, None).await;
    put_file(&e, &e.alice, pid, "f", "x.txt", "x\n", Some("main")).await;
    let m = mr(&e, &e.alice, pid, "f").await;
    let pls = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/pipelines?per_page=100"),
        Value::Null,
    )
    .await;
    let mrp: Vec<&Value> = pls
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["source"] == "merge_request_event")
        .collect();
    assert_eq!(mrp.len(), 1, "{pls}");
    assert_eq!(
        mrp[0]["ref"],
        format!("refs/merge-requests/{}/head", m["iid"])
    );
    let jobs = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/pipelines/{}/jobs", mrp[0]["id"]),
        Value::Null,
    )
    .await;
    assert_eq!(
        jobs.as_array()
            .unwrap()
            .iter()
            .map(|j| j["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["mr"],
        "jobs without rules stay out of MR pipelines"
    );
    // Without any job accepting MR pipelines, none is created, and starting one by hand says why.
    put_file(
        &e,
        &e.alice,
        pid,
        "main",
        ".gitlab-ci.yml",
        "branch:\n  script: echo branch\n",
        None,
    )
    .await;
    put_file(&e, &e.alice, pid, "g", "y.txt", "y\n", Some("main")).await;
    let m2 = mr(&e, &e.alice, pid, "g").await;
    let r = call(
        &e.app,
        &e.alice,
        Method::POST,
        &format!(
            "/api/v4/projects/{pid}/merge_requests/{}/pipelines",
            m2["iid"]
        ),
        Value::Null,
    )
    .await;
    assert_eq!(r.status, 400);
}

// ---- Phase 4 (1.4) ----

/// A personal access token for `u` (for git/LFS HTTP calls).
pub(crate) async fn pat(e: &Env, u: &User) -> String {
    let t = crypto::new_token("glpat-");
    sqlx::query("INSERT INTO personal_access_tokens (user_id, name, token_hash, scopes, created_at) VALUES (?, 't', ?, '[\"api\"]', ?)")
        .bind(u.id)
        .bind(crypto::hash_token(&t))
        .bind(crate::db::now())
        .execute(&e.app.db)
        .await
        .unwrap();
    t
}

/// A raw HTTP call with Basic auth (git and LFS endpoints).
pub(crate) async fn basic(
    e: &Env,
    user: &str,
    token: &str,
    method: Method,
    uri: &str,
    body: Vec<u8>,
    ctype: &str,
) -> (StatusCode, Vec<u8>) {
    let auth = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        format!("{user}:{token}"),
    );
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Basic {auth}"))
        .header("content-type", ctype)
        .body(Body::from(body))
        .unwrap();
    let r = crate::server::router(e.app.clone())
        .oneshot(req)
        .await
        .unwrap();
    let s = r.status();
    (
        s,
        axum::body::to_bytes(r.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
}

#[tokio::test]
async fn e4_1_code_and_commit_search() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    put_file(
        &e,
        &e.alice,
        pid,
        "main",
        "src/lib.rs",
        "fn Needle() {}\nfn other() {}\n",
        None,
    )
    .await;
    put_file(
        &e,
        &e.alice,
        pid,
        "main",
        "docs/a.md",
        "a needle here\n",
        None,
    )
    .await;
    let r = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/search?scope=blobs&search=needle"),
        Value::Null,
    )
    .await;
    assert_eq!(r.as_array().unwrap().len(), 2, "{r}");
    let r = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/search?scope=blobs&search=needle%20extension:rs"),
        Value::Null,
    )
    .await;
    assert_eq!(
        (r[0]["path"].as_str(), r[0]["startline"].as_i64()),
        (Some("src/lib.rs"), Some(1))
    );
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::GET,
            &format!("/api/v4/projects/{pid}/search?scope=blobs&search=n"),
            Value::Null
        )
        .await
        .status,
        400
    );
    let c = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/search?scope=commits&search=EDIT%20docs"),
        Value::Null,
    )
    .await;
    assert_eq!(c[0]["title"], "edit docs/a.md");
    let sha = c[0]["id"].as_str().unwrap()[..10].to_string();
    let c = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/search?scope=commits&search={sha}"),
        Value::Null,
    )
    .await;
    assert!(c[0]["id"].as_str().unwrap().starts_with(&sha));
}

#[tokio::test]
async fn e4_2_logs_tree_network_contributors() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let actions: Vec<Value> = (0..100)
        .map(|i| json!({"action": "create", "file_path": format!("d/f{i:03}.txt"), "content": "x"}))
        .collect();
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/repository/commits"),
        json!({"branch": "main", "commit_message": "many", "actions": actions}),
    )
    .await;
    put_file(&e, &e.alice, pid, "main", "d/f007.txt", "changed", None).await;
    let t = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/-/projects/{pid}/logs_tree?path=d"),
        Value::Null,
    )
    .await;
    let t = t.as_array().unwrap();
    assert_eq!(t.len(), 100);
    assert!(
        t.iter().all(|x| x["commit"]["id"].is_string()),
        "every entry has its last commit"
    );
    let n = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/-/projects/{pid}/network"),
        Value::Null,
    )
    .await;
    assert!(
        n["commits"][0]["refs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "main")
    );
    let c = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/repository/contributors"),
        Value::Null,
    )
    .await;
    assert_eq!(c[0]["name"], "alice");
    assert!(c[0]["additions"].as_i64().unwrap() >= 100);
    let c = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/-/projects/{pid}/contributors"),
        Value::Null,
    )
    .await;
    assert_eq!(c[0]["user"]["username"], "alice");
}

#[tokio::test]
async fn user_contributions_calendar() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    put_file(&e, &e.alice, pid, "main", "a.txt", "x", None).await;
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues"),
        json!({"title": "counted"}),
    )
    .await;
    let c = ok(
        &e.app,
        &e.alice,
        Method::GET,
        "/-/users/alice/contributions",
        Value::Null,
    )
    .await;
    assert!(c["commits"].as_i64().unwrap() >= 2, "{c}");
    assert_eq!(c["issues"], 1);
    assert_eq!(c["partial"], false);
    let total: i64 = c["days"]
        .as_object()
        .unwrap()
        .values()
        .map(|n| n.as_i64().unwrap())
        .sum();
    assert_eq!(total, c["commits"].as_i64().unwrap() + 1);
    // Bob cannot see the private project: nothing of it shows.
    let b = ok(
        &e.app,
        &e.bob,
        Method::GET,
        "/-/users/alice/contributions",
        Value::Null,
    )
    .await;
    assert_eq!(b["commits"], 0);
    assert_eq!(b["issues"], 0);
    assert!(b["days"].as_object().unwrap().is_empty(), "{b}");
}

#[tokio::test]
async fn e4_3_fork_and_merge_request_from_fork() {
    let e = env().await;
    let pid = project(&e, &e.alice, "public", true).await;
    let f = ok(
        &e.app,
        &e.bob,
        Method::POST,
        &format!("/api/v4/projects/{pid}/fork"),
        json!({}),
    )
    .await;
    assert_eq!(f["import_status"], "scheduled");
    let fid = f["id"].as_i64().unwrap();
    crate::api::forks::fork_job(&e.app, &json!({"project_id": fid, "source_id": pid}))
        .await
        .unwrap();
    let f = ok(
        &e.app,
        &e.bob,
        Method::GET,
        &format!("/api/v4/projects/{fid}"),
        Value::Null,
    )
    .await;
    assert_eq!(
        (
            f["import_status"].as_str(),
            f["forked_from_project"]["id"].as_i64()
        ),
        (Some("finished"), Some(pid))
    );
    assert_eq!(
        ok(
            &e.app,
            &e.bob,
            Method::GET,
            &format!("/api/v4/projects/{pid}/forks"),
            Value::Null
        )
        .await[0]["id"],
        fid
    );
    assert_eq!(
        call(
            &e.app,
            &e.bob,
            Method::POST,
            &format!("/api/v4/projects/{pid}/fork"),
            json!({"path": "x2", "visibility": "public"})
        )
        .await
        .status,
        201
    );
    // MR from the fork into the origin.
    put_file(&e, &e.bob, fid, "feature", "bob.txt", "one\n", Some("main")).await;
    let m = ok(&e.app, &e.bob, Method::POST, &format!("/api/v4/projects/{fid}/merge_requests"),
        json!({"source_branch": "feature", "target_branch": "main", "title": "From fork", "target_project_id": pid, "allow_collaboration": true})).await;
    assert_eq!(
        (m["project_id"].as_i64(), m["source_project_id"].as_i64()),
        (Some(pid), Some(fid))
    );
    let iid = m["iid"].as_i64().unwrap();
    put_file(&e, &e.bob, fid, "feature", "bob.txt", "two\n", None).await;
    let m2 = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/merge_requests/{iid}"),
        Value::Null,
    )
    .await;
    assert_ne!(m["sha"], m2["sha"], "a push to the fork updates the MR");
    let d = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/merge_requests/{iid}/diffs"),
        Value::Null,
    )
    .await;
    assert!(d[0]["diff"].as_str().unwrap().contains("+two"));
    ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/merge_requests/{iid}/merge"),
        json!({}),
    )
    .await;
    let raw = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/repository/files/bob.txt?ref=main"),
        Value::Null,
    )
    .await;
    assert_eq!(
        base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            raw["content"].as_str().unwrap()
        )
        .unwrap(),
        b"two\n"
    );
}

#[tokio::test]
async fn e4_4_lfs_batch_upload_download() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let path = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}"),
        Value::Null,
    )
    .await["path_with_namespace"]
        .as_str()
        .unwrap()
        .to_string();
    let tok = pat(&e, &e.alice).await;
    // Over 2 MB, the limit of other bodies.
    let data = b"large file content".repeat(200_000);
    let oid = crypto::sha256_hex(&data);
    let batch = |op: &str| {
        json!({"operation": op, "transfers": ["basic"], "objects": [{"oid": oid, "size": data.len()}]}).to_string().into_bytes()
    };
    let (s, b) = basic(
        &e,
        "alice",
        &tok,
        Method::POST,
        &format!("/{path}.git/info/lfs/objects/batch"),
        batch("upload"),
        "application/vnd.git-lfs+json",
    )
    .await;
    assert_eq!(s, 200);
    let v: Value = serde_json::from_slice(&b).unwrap();
    let href = v["objects"][0]["actions"]["upload"]["href"]
        .as_str()
        .unwrap()
        .replace("https://git.example.test", "");
    // Wrong content for the oid: refused.
    let (s, _) = basic(
        &e,
        "alice",
        &tok,
        Method::PUT,
        &href,
        b"tampered content!!".repeat(200_000),
        "application/octet-stream",
    )
    .await;
    assert_eq!(s, 422);
    let (s, _) = basic(
        &e,
        "alice",
        &tok,
        Method::PUT,
        &href,
        data.clone(),
        "application/octet-stream",
    )
    .await;
    assert_eq!(s, 200);
    let (_, b) = basic(
        &e,
        "alice",
        &tok,
        Method::POST,
        &format!("/{path}.git/info/lfs/objects/batch"),
        batch("download"),
        "application/vnd.git-lfs+json",
    )
    .await;
    let v: Value = serde_json::from_slice(&b).unwrap();
    let href = v["objects"][0]["actions"]["download"]["href"]
        .as_str()
        .unwrap()
        .replace("https://git.example.test", "");
    let (s, got) = basic(&e, "alice", &tok, Method::GET, &href, vec![], "").await;
    assert_eq!((s, got), (StatusCode::OK, data.clone()));
    // Another project cannot read it, and the pointer in the repository serves the content.
    let other = project(&e, &e.bob, "private", true).await;
    let opath = ok(
        &e.app,
        &e.bob,
        Method::GET,
        &format!("/api/v4/projects/{other}"),
        Value::Null,
    )
    .await["path_with_namespace"]
        .as_str()
        .unwrap()
        .to_string();
    let btok = pat(&e, &e.bob).await;
    let (s, _) = basic(
        &e,
        "bob",
        &btok,
        Method::GET,
        &format!("/{opath}.git/gitlab-lfs/objects/{oid}"),
        vec![],
        "",
    )
    .await;
    assert_eq!(s, 404);
    put_file(
        &e,
        &e.alice,
        pid,
        "main",
        "big.bin",
        &format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {}\n",
            data.len()
        ),
        None,
    )
    .await;
    let r = call(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/repository/files/big.bin/raw?ref=main&lfs=true"),
        Value::Null,
    )
    .await;
    assert_eq!(r.status, 200);
}

#[tokio::test]
async fn e4_5_mirror_to_loopback_is_refused() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let r = call(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/remote_mirrors"),
        json!({"url": "https://user:hunter2@127.0.0.1/x.git", "enabled": true}),
    )
    .await;
    assert_eq!(r.status, 400);
    assert!(!r.json.to_string().contains("hunter2"));
    let r = call(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/remote_mirrors"),
        json!({"url": "http://example.com/x.git", "enabled": true}),
    )
    .await;
    assert_eq!(r.status, 400, "https only");
    let r = call(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/mirror/pull"),
        json!({"url": "https://[::1]/x.git", "enabled": true}),
    )
    .await;
    assert_eq!(r.status, 400);
}

// ---- Phase 5 (1.5) ----

pub(crate) async fn pipelines(e: &Env, pid: i64) -> Vec<Value> {
    ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/pipelines?per_page=100"),
        Value::Null,
    )
    .await
    .as_array()
    .unwrap()
    .clone()
}

/// The latest attempt of each job of a pipeline, trigger jobs included.
pub(crate) async fn ci_jobs(e: &Env, pl: i64) -> Vec<crate::ci::pipeline::JobRow> {
    crate::ci::pipeline::latest_jobs(&e.app, pl).await.unwrap()
}

pub(crate) async fn finish(e: &Env, pl: i64, name: &str, status: &str) {
    let j = ci_jobs(e, pl)
        .await
        .into_iter()
        .find(|j| j.name == name)
        .unwrap();
    crate::ci::pipeline::finish_job(&e.app, &j, status, None, None)
        .await
        .unwrap();
    crate::queue::drain(&e.app).await;
}

#[tokio::test]
async fn e5_1_schedule_next_run_and_play() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    put_file(
        &e,
        &e.alice,
        pid,
        "main",
        ".gitlab-ci.yml",
        "nightly:\n  script: x\n  rules:\n    - if: $CI_PIPELINE_SOURCE == \"schedule\"\n",
        None,
    )
    .await;
    let s = ok(&e.app, &e.alice, Method::POST, &format!("/api/v4/projects/{pid}/pipeline_schedules"),
        json!({"description": "n", "ref": "main", "cron": "*/5 * * * *", "cron_timezone": "Asia/Kolkata"})).await;
    let next = crate::db::parse_time(s["next_run_at"].as_str().unwrap()).unwrap();
    let now = chrono::Utc::now();
    assert!(
        next > now && next - now <= chrono::Duration::minutes(5),
        "{s}"
    );
    // UTC+05:30: */5 local is minute 0 mod 5 there, so 30 mod 5 = 0 too; seconds are zero.
    assert_eq!(chrono::Timelike::minute(&next) % 5, 0);
    assert_eq!(chrono::Timelike::second(&next), 0);
    assert!(
        call(
            &e.app,
            &e.alice,
            Method::POST,
            &format!("/api/v4/projects/{pid}/pipeline_schedules"),
            json!({"description": "x", "ref": "main", "cron": "* * *", "cron_timezone": "UTC"})
        )
        .await
        .status
            == 400
    );
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/pipeline_schedules/{}/play", s["id"]),
        Value::Null,
    )
    .await;
    crate::queue::drain(&e.app).await;
    let pls = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!(
            "/api/v4/projects/{pid}/pipeline_schedules/{}/pipelines",
            s["id"]
        ),
        Value::Null,
    )
    .await;
    assert_eq!(pls.as_array().unwrap().len(), 1, "{pls}");
    assert_eq!(pls[0]["source"], "schedule");
}

fn junit(failed: &[&str], passed: &[&str]) -> Vec<u8> {
    use std::io::Write;
    let mut x = String::from("<testsuites><testsuite name=\"s\">");
    for n in passed {
        x += &format!("<testcase classname=\"c\" name=\"{n}\" time=\"0.1\"/>");
    }
    for n in failed {
        x += &format!(
            "<testcase classname=\"c\" name=\"{n}\"><failure message=\"boom\">trace</failure></testcase>"
        );
    }
    x += "</testsuite></testsuites>";
    let mut gz = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
    gz.write_all(x.as_bytes()).unwrap();
    gz.finish().unwrap()
}

/// Gives the pipeline's job `name` a JUnit report, as an upload would.
async fn report(e: &Env, pl: i64, name: &str, data: Vec<u8>) {
    let j = ci_jobs(e, pl)
        .await
        .into_iter()
        .find(|j| j.name == name)
        .unwrap();
    let path = crate::ci::pipeline::junit_path(&e.app, j.project_id, j.id);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, &data).unwrap();
    sqlx::query("INSERT INTO job_artifacts (job_id, project_id, file_type, file_format, filename, size, created_at) VALUES (?,?,'junit','gzip','junit.xml.gz',?,?)")
        .bind(j.id).bind(j.project_id).bind(data.len() as i64).bind(crate::db::now()).execute(&e.app.db).await.unwrap();
    crate::ci::reports::summarize(&e.app, &j).await.unwrap();
}

#[tokio::test]
async fn e5_2_junit_reports_and_mr_widget() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    put_file(
        &e,
        &e.alice,
        pid,
        "main",
        ".gitlab-ci.yml",
        "test:\n  script: x\n  artifacts:\n    reports:\n      junit: report.xml\n",
        None,
    )
    .await;
    let base = pipelines(&e, pid).await[0]["id"].as_i64().unwrap();
    report(&e, base, "test", junit(&["old"], &["a", "b"])).await;
    let s = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/pipelines/{base}/test_report_summary"),
        Value::Null,
    )
    .await;
    assert_eq!(s["total"]["count"], 3, "{s}");
    assert_eq!(s["total"]["failed"], 1, "{s}");
    let r = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/pipelines/{base}/test_report"),
        Value::Null,
    )
    .await;
    assert_eq!(
        r["test_suites"][0]["test_cases"].as_array().unwrap().len(),
        3,
        "{r}"
    );
    put_file(&e, &e.alice, pid, "f", "x.txt", "x\n", Some("main")).await;
    let m = mr(&e, &e.alice, pid, "f").await;
    let head = pipelines(&e, pid)
        .await
        .iter()
        .find(|p| p["ref"] == "f")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    report(&e, head, "test", junit(&["old", "new"], &["a"])).await;
    let w = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/-/projects/{pid}/merge_requests/{}/test_reports", m["iid"]),
        Value::Null,
    )
    .await;
    let names = |k: &str| {
        w[k].as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(names("new_failures"), ["new"], "{w}");
    assert_eq!(names("existing_failures"), ["old"], "{w}");
}

#[tokio::test]
async fn e5_3_html_artifacts_are_attachments() {
    use std::io::Write;
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    put_file(
        &e,
        &e.alice,
        pid,
        "main",
        ".gitlab-ci.yml",
        "build:\n  script: x\n  artifacts:\n    paths: [out/]\n",
        None,
    )
    .await;
    let pl = pipelines(&e, pid).await[0]["id"].as_i64().unwrap();
    let j = ci_jobs(&e, pl).await.remove(0);
    let path = crate::ci::pipeline::artifact_path(&e.app, pid, j.id);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    z.start_file("out/index.html", zip::write::SimpleFileOptions::default())
        .unwrap();
    z.write_all(b"<script>alert(1)</script>").unwrap();
    z.finish().unwrap();
    let size = std::fs::metadata(&path).unwrap().len() as i64;
    sqlx::query("INSERT INTO job_artifacts (job_id, project_id, filename, size, created_at) VALUES (?,?,'artifacts.zip',?,?)")
        .bind(j.id).bind(pid).bind(size).bind(crate::db::now()).execute(&e.app.db).await.unwrap();
    crate::ci::pipeline::finish_job(&e.app, &j, "success", None, None)
        .await
        .unwrap();
    let tree = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!(
            "/api/v4/projects/{pid}/jobs/{}/artifacts/tree?path=out",
            j.id
        ),
        Value::Null,
    )
    .await;
    assert_eq!(tree[0]["name"], "index.html", "{tree}");
    let all = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!(
            "/api/v4/projects/{pid}/jobs/{}/artifacts/tree?recursive=true",
            j.id
        ),
        Value::Null,
    )
    .await;
    let paths: Vec<&str> = all
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["out", "out/index.html"], "{all}");
    for uri in [
        format!(
            "/api/v4/projects/{pid}/jobs/{}/artifacts/out/index.html",
            j.id
        ),
        format!("/api/v4/projects/{pid}/jobs/artifacts/main/raw/out/index.html?job=build"),
    ] {
        let r = call(&e.app, &e.alice, Method::GET, &uri, Value::Null).await;
        assert_eq!(r.status, 200, "{uri}");
        assert!(
            r.headers["content-disposition"]
                .to_str()
                .unwrap()
                .starts_with("attachment"),
            "{uri}"
        );
        assert_eq!(r.headers["x-content-type-options"], "nosniff");
    }
}

#[tokio::test]
async fn e5_4_environment_and_stop_job() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let ci = "deploy:\n  script: x\n  environment:\n    name: review/$CI_COMMIT_REF_SLUG\n    url: https://$CI_COMMIT_REF_SLUG.example.test\n    on_stop: stop\n\
              stop:\n  script: x\n  when: manual\n  environment:\n    name: review/$CI_COMMIT_REF_SLUG\n    action: stop\n";
    put_file(&e, &e.alice, pid, "main", ".gitlab-ci.yml", ci, None).await;
    let pl = pipelines(&e, pid).await[0]["id"].as_i64().unwrap();
    let envs = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/environments"),
        Value::Null,
    )
    .await;
    assert_eq!(envs[0]["name"], "review/main", "{envs}");
    assert_eq!(envs[0]["last_deployment"]["status"], "created");
    let eid = envs[0]["id"].as_i64().unwrap();
    finish(&e, pl, "deploy", "success").await;
    let env1 = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/environments/{eid}"),
        Value::Null,
    )
    .await;
    assert_eq!(env1["state"], "available");
    assert_eq!(env1["external_url"], "https://main.example.test");
    assert_eq!(env1["last_deployment"]["status"], "success");
    let d = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/deployments?environment=review/main"),
        Value::Null,
    )
    .await;
    assert_eq!(d.as_array().unwrap().len(), 1);
    // A running environment can't be deleted; stopping runs the stop job.
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::DELETE,
            &format!("/api/v4/projects/{pid}/environments/{eid}"),
            Value::Null
        )
        .await
        .status,
        403
    );
    let st = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/environments/{eid}/stop"),
        Value::Null,
    )
    .await;
    assert_eq!(st["state"], "stopping");
    let stop = ci_jobs(&e, pl)
        .await
        .into_iter()
        .find(|j| j.name == "stop")
        .unwrap();
    assert_eq!(stop.status, "pending");
    finish(&e, pl, "stop", "success").await;
    let env2 = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/environments/{eid}"),
        Value::Null,
    )
    .await;
    assert_eq!(env2["state"], "stopped");
    ok(
        &e.app,
        &e.alice,
        Method::DELETE,
        &format!("/api/v4/projects/{pid}/environments/{eid}"),
        Value::Null,
    )
    .await;
}

#[tokio::test]
async fn e5_5_matrix_changes_and_depend_trigger() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let ci = "build:\n  script: x\n  parallel:\n    matrix:\n      - OS: [linux, mac]\n        ARCH: [amd64, arm64]\n\
              docs:\n  script: x\n  rules:\n    - changes: [docs/**/*]\n\
              child:\n  stage: deploy\n  trigger:\n    include: child.yml\n    strategy: depend\n";
    put_file(
        &e,
        &e.alice,
        pid,
        "main",
        "child.yml",
        "c:\n  script: x\n",
        None,
    )
    .await;
    put_file(&e, &e.alice, pid, "main", ".gitlab-ci.yml", ci, None).await;
    // The next push touches neither docs nor CI.
    put_file(&e, &e.alice, pid, "main", "src/a.txt", "a\n", None).await;
    let pl = pipelines(&e, pid).await[0]["id"].as_i64().unwrap();
    let jobs = ci_jobs(&e, pl).await;
    let mut names: Vec<&str> = jobs.iter().map(|j| j.name.as_str()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "build: [linux, amd64]",
            "build: [linux, arm64]",
            "build: [mac, amd64]",
            "build: [mac, arm64]",
            "child"
        ]
    );
    let listed = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/pipelines/{pl}/jobs"),
        Value::Null,
    )
    .await;
    assert_eq!(
        listed.as_array().unwrap().len(),
        4,
        "trigger jobs are listed as bridges"
    );
    put_file(&e, &e.alice, pid, "main", "docs/x.md", "x\n", None).await;
    let pl2 = pipelines(&e, pid).await[0]["id"].as_i64().unwrap();
    assert!(ci_jobs(&e, pl2).await.iter().any(|j| j.name == "docs"));
    for j in ci_jobs(&e, pl)
        .await
        .iter()
        .filter(|j| j.name.starts_with("build"))
    {
        crate::ci::pipeline::finish_job(&e.app, j, "success", None, None)
            .await
            .unwrap();
    }
    crate::queue::drain(&e.app).await;
    let bridges = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/pipelines/{pl}/bridges"),
        Value::Null,
    )
    .await;
    assert_eq!(bridges[0]["status"], "running", "{bridges}");
    let down = bridges[0]["downstream_pipeline"]["id"]
        .as_i64()
        .expect("downstream pipeline");
    assert_eq!(
        bridges[0]["downstream_pipeline"]["source"],
        "parent_pipeline"
    );
    finish(&e, down, "c", "failed").await;
    let b = ci_jobs(&e, pl)
        .await
        .into_iter()
        .find(|j| j.name == "child")
        .unwrap();
    assert_eq!(b.status, "failed");
    let p = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/pipelines/{pl}"),
        Value::Null,
    )
    .await;
    assert_eq!(p["status"], "failed");
}

#[tokio::test]
async fn e5_6_project_runner_takes_only_its_projects_jobs() {
    let e = env().await;
    let a = project(&e, &e.alice, "private", true).await;
    let b = project(&e, &e.bob, "private", true).await;
    let r = ok(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/user/runners",
        json!({"runner_type": "project_type", "project_id": a}),
    )
    .await;
    let token = r["token"].as_str().unwrap().to_string();
    put_file(
        &e,
        &e.bob,
        b,
        "main",
        ".gitlab-ci.yml",
        "j:\n  script: x\n",
        None,
    )
    .await;
    let req = || {
        call(
            &e.app,
            &e.alice,
            Method::POST,
            "/api/v4/jobs/request",
            json!({"token": token}),
        )
    };
    assert_eq!(req().await.status, 204, "a job of another project");
    put_file(
        &e,
        &e.alice,
        a,
        "main",
        ".gitlab-ci.yml",
        "j:\n  script: x\n",
        None,
    )
    .await;
    let got = req().await;
    assert_eq!(got.status, 201);
    let jid = got.json["id"].as_i64().unwrap();
    assert_eq!(
        crate::ci::pipeline::job(&e.app, jid)
            .await
            .unwrap()
            .unwrap()
            .project_id,
        a
    );
    // The project's runner list shows it; another project's maintainer can't use it.
    let list = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{a}/runners"),
        Value::Null,
    )
    .await;
    assert!(list.as_array().unwrap().iter().any(|x| x["id"] == r["id"]));
    assert!(
        !call(
            &e.app,
            &e.bob,
            Method::POST,
            &format!("/api/v4/projects/{b}/runners"),
            json!({"runner_id": r["id"]})
        )
        .await
        .status
        .is_success()
    );
}

// ---- Phase 6 (2.0) ----

pub(crate) async fn group(
    e: &Env,
    u: &User,
    path: &str,
    parent: Option<i64>,
    visibility: &str,
) -> Value {
    let mut body = json!({"name": path.to_uppercase(), "path": path, "visibility": visibility});
    if let Some(p) = parent {
        body["parent_id"] = json!(p);
    }
    ok(&e.app, u, Method::POST, "/api/v4/groups", body).await
}

#[tokio::test]
async fn e6_1_group_roles_reach_subgroup_projects() {
    let e = env().await;
    let top = group(&e, &e.alice, "acme", None, "private").await;
    let sub = group(&e, &e.alice, "tools", top["id"].as_i64(), "private").await;
    assert_eq!(sub["full_path"], "acme/tools");
    assert_eq!(sub["full_name"], "ACME / TOOLS");
    let pr = ok(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/projects",
        json!({"name": "cli", "namespace_id": sub["id"], "initialize_with_readme": true}),
    )
    .await;
    assert_eq!(pr["path_with_namespace"], "acme/tools/cli");
    assert_eq!(pr["name_with_namespace"], "ACME / TOOLS / cli");
    assert_eq!(pr["namespace"]["kind"], "group");
    let uri = "/api/v4/projects/acme%2Ftools%2Fcli";
    assert_eq!(
        call(&e.app, &e.bob, Method::GET, uri, Value::Null)
            .await
            .status,
        404,
        "bob is no member yet"
    );
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/groups/{}/members", top["id"]),
        json!({"user_id": e.bob.id, "access_level": 30}),
    )
    .await;
    let p = ok(&e.app, &e.bob, Method::GET, uri, Value::Null).await;
    assert_eq!(
        p["permissions"]["project_access"]["access_level"], 30,
        "the UI gates actions on the effective role"
    );
    let ctx = crate::perm::project_ctx(
        &e.app,
        &Auth {
            user: Some(e.bob.clone()),
            via: Via::Session,
        },
        "acme/tools/cli",
    )
    .await
    .unwrap();
    assert_eq!(ctx.access, 30, "inherited Developer");
    // glab: the group's projects, with subgroups.
    let list = ok(
        &e.app,
        &e.bob,
        Method::GET,
        &format!(
            "/api/v4/groups/{}/projects?include_subgroups=true",
            top["id"]
        ),
        Value::Null,
    )
    .await;
    assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
    assert!(
        ok(
            &e.app,
            &e.bob,
            Method::GET,
            &format!("/api/v4/groups/{}/projects", top["id"]),
            Value::Null
        )
        .await
        .as_array()
        .unwrap()
        .is_empty()
    );
    let members = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("{uri}/members/all"),
        Value::Null,
    )
    .await;
    assert!(
        members
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["username"] == "bob" && m["access_level"] == 30),
        "{members}"
    );
    // Git over HTTP on the nested path.
    let t = pat(&e, &e.bob).await;
    let (s, body) = basic(
        &e,
        "bob",
        &t,
        Method::GET,
        "/acme/tools/cli.git/info/refs?service=git-upload-pack",
        vec![],
        "text/plain",
    )
    .await;
    assert_eq!(s, 200, "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains("refs/heads/main"));
    // The SPA's resolver.
    let r = ok(
        &e.app,
        &e.bob,
        Method::GET,
        "/-/namespaces/resolve?path=acme/tools",
        Value::Null,
    )
    .await;
    assert_eq!(
        (r["kind"].as_str(), r["access_level"].as_i64()),
        (Some("group"), Some(30))
    );
    let r = ok(
        &e.app,
        &e.bob,
        Method::GET,
        "/-/namespaces/resolve?path=acme/tools/cli",
        Value::Null,
    )
    .await;
    assert_eq!(r["kind"], "project");
    let r = ok(
        &e.app,
        &e.bob,
        Method::GET,
        "/-/namespaces/resolve?path=alice",
        Value::Null,
    )
    .await;
    assert_eq!(r["kind"], "user");
    // Personal projects keep working, and /namespaces lists groups too.
    let mine = project(&e, &e.alice, "private", true).await;
    let pp = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{mine}"),
        Value::Null,
    )
    .await;
    assert!(
        pp["path_with_namespace"]
            .as_str()
            .unwrap()
            .starts_with("alice/")
    );
    let ns = ok(
        &e.app,
        &e.bob,
        Method::GET,
        "/api/v4/namespaces",
        Value::Null,
    )
    .await;
    let paths: Vec<&str> = ns
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["full_path"].as_str().unwrap())
        .collect();
    assert!(
        paths.contains(&"bob") && paths.contains(&"acme") && paths.contains(&"acme/tools"),
        "{paths:?}"
    );
}

#[tokio::test]
async fn e6_2_inheritance_and_visibility_rules() {
    let e = env().await;
    let top = group(&e, &e.alice, "corp", None, "internal").await;
    let gid = top["id"].as_i64().unwrap();
    // A child is never more visible than its parent.
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::POST,
            "/api/v4/groups",
            json!({"name": "x", "path": "x", "parent_id": gid, "visibility": "public"})
        )
        .await
        .status,
        400
    );
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::POST,
            "/api/v4/projects",
            json!({"name": "pub", "namespace_id": gid, "visibility": "public"})
        )
        .await
        .status,
        400
    );
    let pid = ok(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/projects",
        json!({"name": "app", "namespace_id": gid, "visibility": "internal"}),
    )
    .await["id"]
        .as_i64()
        .unwrap();
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::PUT,
            &format!("/api/v4/groups/{gid}"),
            json!({"visibility": "private"})
        )
        .await
        .status,
        400,
        "an internal project is below"
    );
    // Group labels and milestones are usable in the project.
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/groups/{gid}/labels"),
        json!({"name": "team::core", "color": "#123456"}),
    )
    .await;
    let ms = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/groups/{gid}/milestones"),
        json!({"title": "Q1"}),
    )
    .await;
    let labels = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/labels"),
        Value::Null,
    )
    .await;
    assert!(
        labels
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["name"] == "team::core" && l["is_project_label"] == false),
        "{labels}"
    );
    let i = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues"),
        json!({"title": "t", "labels": "team::core", "milestone_id": ms["id"]}),
    )
    .await;
    assert_eq!(i["labels"], json!(["team::core"]));
    assert_eq!(i["milestone"]["group_id"], json!(gid));
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM labels WHERE project_id = ?")
        .bind(pid)
        .fetch_one(&e.app.db)
        .await
        .unwrap();
    assert_eq!(count, 0, "the group label was used, not copied");
    let gi = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/groups/{gid}/issues"),
        Value::Null,
    )
    .await;
    assert_eq!(gi.as_array().unwrap().len(), 1);
    let st = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/groups/{gid}/issues_statistics"),
        Value::Null,
    )
    .await;
    assert_eq!(st["statistics"]["counts"]["opened"], 1, "{st}");
    // Group variables reach the project's pipelines; the project's own win.
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/groups/{gid}/variables"),
        json!({"key": "FROM_GROUP", "value": "g"}),
    )
    .await;
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/groups/{gid}/variables"),
        json!({"key": "BOTH", "value": "g"}),
    )
    .await;
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/variables"),
        json!({"key": "BOTH", "value": "p"}),
    )
    .await;
    let vars = crate::ci::pipeline::project_variables(&e.app, pid, false)
        .await
        .unwrap();
    let get = |k: &str| {
        vars.iter()
            .filter(|v| v.0 == k)
            .map(|v| v.1.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        (get("FROM_GROUP"), get("BOTH")),
        (vec!["g".to_string()], vec!["p".to_string()])
    );
    // Group runners take the jobs of projects below the group only.
    let r = ok(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/user/runners",
        json!({"runner_type": "group_type", "group_id": gid}),
    )
    .await;
    put_file(
        &e,
        &e.alice,
        pid,
        "main",
        ".gitlab-ci.yml",
        "j:\n  script: x\n",
        None,
    )
    .await;
    let got = call(
        &e.app,
        &e.alice,
        Method::POST,
        "/api/v4/jobs/request",
        json!({"token": r["token"]}),
    )
    .await;
    assert_eq!(got.status, 201);
    assert_eq!(
        crate::ci::pipeline::job(&e.app, got.json["id"].as_i64().unwrap())
            .await
            .unwrap()
            .unwrap()
            .project_id,
        pid
    );
    // The last Owner of a top-level group stays.
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::DELETE,
            &format!("/api/v4/groups/{gid}/members/{}", e.alice.id),
            Value::Null
        )
        .await
        .status,
        403
    );
    // Only empty groups are deleted.
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::DELETE,
            &format!("/api/v4/groups/{gid}"),
            Value::Null
        )
        .await
        .status,
        400
    );
}

#[tokio::test]
async fn e6_3_group_code_owners_and_transfer() {
    let e = env().await;
    let g = group(&e, &e.alice, "owners", None, "private").await;
    let gid = g["id"].as_i64().unwrap();
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/groups/{gid}/members"),
        json!({"user_id": e.bob.id, "access_level": 30}),
    )
    .await;
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/groups/{gid}/members"),
        json!({"user_id": e.carol.id, "access_level": 20}),
    )
    .await;
    let pid = project(&e, &e.alice, "private", true).await;
    // Transfer the personal project into the group.
    let t = ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("/api/v4/projects/{pid}/transfer"),
        json!({"namespace": "owners"}),
    )
    .await;
    assert!(
        t["path_with_namespace"]
            .as_str()
            .unwrap()
            .starts_with("owners/"),
        "{t}"
    );
    put_file(&e, &e.alice, pid, "main", "CODEOWNERS", "* @owners\n", None).await;
    let co = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/-/projects/{pid}/code_owners?path=README.md"),
        Value::Null,
    )
    .await;
    let users: Vec<&str> = co["sections"][0]["users"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["username"].as_str().unwrap())
        .collect();
    assert!(
        users.contains(&"bob") && users.contains(&"alice") && !users.contains(&"carol"),
        "Developers and up: {users:?}"
    );
    // @group in a comment is a link and makes no to-do.
    let i = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/issues"),
        json!({"title": "ping", "description": "cc @owners"}),
    )
    .await;
    assert!(i["description"].is_string());
    let html = crate::markdown::render("cc @owners/sub", None);
    assert!(html.contains("href=\"/owners/sub\""), "{html}");
    let todos: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM todos WHERE action_name = 'mentioned'")
            .fetch_one(&e.app.db)
            .await
            .unwrap();
    assert_eq!(todos, 0);
}

#[tokio::test]
async fn e6_4_wiki_pages_and_git() {
    let e = env().await;
    let pid = project(&e, &e.alice, "private", true).await;
    let path = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}"),
        Value::Null,
    )
    .await["path_with_namespace"]
        .as_str()
        .unwrap()
        .to_string();
    let w = format!("/api/v4/projects/{pid}/wikis");
    let pg = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &w,
        json!({"title": "Getting started", "content": "# Hello\nwiki needle"}),
    )
    .await;
    assert_eq!(
        (pg["slug"].as_str(), pg["title"].as_str()),
        (Some("Getting-started"), Some("Getting started"))
    );
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::POST,
            &w,
            json!({"title": "x", "format": "rdoc"})
        )
        .await
        .status,
        400
    );
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::POST,
            &w,
            json!({"title": "Getting started"})
        )
        .await
        .status,
        400,
        "duplicate"
    );
    ok(
        &e.app,
        &e.alice,
        Method::POST,
        &w,
        json!({"title": "docs/deep page", "content": "deep"}),
    )
    .await;
    // Reporter reads, cannot write.
    member(&e, &e.alice, pid, &e.bob, 20).await;
    assert_eq!(
        ok(
            &e.app,
            &e.bob,
            Method::GET,
            &format!("{w}/docs%2Fdeep-page"),
            Value::Null
        )
        .await["content"],
        "deep"
    );
    assert_eq!(
        call(
            &e.app,
            &e.bob,
            Method::PUT,
            &format!("{w}/docs%2Fdeep-page"),
            json!({"content": "x"})
        )
        .await
        .status,
        403
    );
    // The page is in the wiki repository...
    let work = e.dir.join("wiki-work");
    let bare = e.app.cfg.wiki_path(pid);
    sh(
        &e.dir,
        &format!("git clone -q {} {}", bare.display(), work.display()),
        &[],
    );
    assert!(
        std::fs::read_to_string(work.join("Getting-started.md"))
            .unwrap()
            .contains("wiki needle")
    );
    // ...and a page committed with git shows up in the API.
    sh(
        &work,
        "printf 'from git' > Pushed.md && git add Pushed.md && git -c user.name=A -c user.email=a@x commit -q -m push",
        &[],
    );
    sh(
        &work,
        &format!(
            "git -C {} fetch -q {} +main:refs/heads/main",
            bare.display(),
            work.display()
        ),
        &[],
    );
    let list = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("{w}?with_content=1"),
        Value::Null,
    )
    .await;
    let slugs: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["slug"].as_str().unwrap())
        .collect();
    assert_eq!(slugs, ["docs/deep-page", "Getting-started", "Pushed"]);
    // Smart HTTP on `<path>.wiki.git`.
    let t = pat(&e, &e.bob).await;
    let (s, body) = basic(
        &e,
        "bob",
        &t,
        Method::GET,
        &format!("/{path}.wiki.git/info/refs?service=git-upload-pack"),
        vec![],
        "text/plain",
    )
    .await;
    assert_eq!(s, 200);
    assert!(String::from_utf8_lossy(&body).contains("refs/heads/main"));
    let (s, _) = basic(
        &e,
        "bob",
        &t,
        Method::GET,
        &format!("/{path}.wiki.git/info/refs?service=git-receive-pack"),
        vec![],
        "text/plain",
    )
    .await;
    assert_eq!(s, 403, "Reporters don't push to the wiki");
    // Rename, history, search, delete.
    let r = ok(
        &e.app,
        &e.alice,
        Method::PUT,
        &format!("{w}/Getting-started"),
        json!({"title": "Intro"}),
    )
    .await;
    assert_eq!(r["slug"], "Intro");
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::GET,
            &format!("{w}/Getting-started"),
            Value::Null
        )
        .await
        .status,
        404
    );
    let h = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/-/projects/{pid}/wikis/Intro/history"),
        Value::Null,
    )
    .await;
    assert!(!h.as_array().unwrap().is_empty());
    let s = ok(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/projects/{pid}/search?scope=wiki_blobs&search=needle"),
        Value::Null,
    )
    .await;
    assert_eq!(s[0]["path"], "Intro.md", "{s}");
    ok(
        &e.app,
        &e.alice,
        Method::DELETE,
        &format!("{w}/Pushed"),
        Value::Null,
    )
    .await;
    assert_eq!(
        ok(&e.app, &e.alice, Method::GET, &w, Value::Null)
            .await
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn e6_5_snippets() {
    let e = env().await;
    // Personal: several files, private to the author.
    let s = ok(&e.app, &e.alice, Method::POST, "/api/v4/snippets", json!({"title": "notes", "visibility": "private",
        "files": [{"file_path": "a.md", "content": "# A"}, {"file_path": "b.rs", "content": "fn main() {}"}]})).await;
    let sid = s["id"].as_i64().unwrap();
    assert_eq!(s["files"].as_array().unwrap().len(), 2);
    assert!(s["http_url_to_repo"].is_null());
    assert_eq!(
        call(
            &e.app,
            &e.bob,
            Method::GET,
            &format!("/api/v4/snippets/{sid}"),
            Value::Null
        )
        .await
        .status,
        404
    );
    let raw = call(
        &e.app,
        &e.alice,
        Method::GET,
        &format!("/api/v4/snippets/{sid}/files/main/b.rs/raw"),
        Value::Null,
    )
    .await;
    assert_eq!(raw.status, 200);
    assert_eq!(raw.headers["x-content-type-options"], "nosniff");
    ok(&e.app, &e.alice, Method::PUT, &format!("/api/v4/snippets/{sid}"), json!({"visibility": "internal",
        "files": [{"action": "delete", "file_path": "a.md"}, {"action": "move", "previous_path": "b.rs", "file_path": "main.rs"}]})).await;
    let s2 = ok(
        &e.app,
        &e.bob,
        Method::GET,
        &format!("/api/v4/snippets/{sid}"),
        Value::Null,
    )
    .await;
    assert_eq!(s2["file_name"], "main.rs");
    assert_eq!(
        call(
            &e.app,
            &e.bob,
            Method::PUT,
            &format!("/api/v4/snippets/{sid}"),
            json!({"title": "x"})
        )
        .await
        .status,
        403
    );
    // Limits: 10 files, 1 MiB each.
    let many: Vec<Value> = (0..11)
        .map(|i| json!({"file_path": format!("f{i}"), "content": "x"}))
        .collect();
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::POST,
            "/api/v4/snippets",
            json!({"title": "t", "files": many})
        )
        .await
        .status,
        400
    );
    let big = "x".repeat((1 << 20) + 1);
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::POST,
            "/api/v4/snippets",
            json!({"title": "t", "files": [{"file_path": "big", "content": big}]})
        )
        .await
        .status,
        400
    );
    // Project snippets: not more visible than the project; private ones for members.
    let pid = project(&e, &e.alice, "internal", true).await;
    assert_eq!(
        call(
            &e.app,
            &e.alice,
            Method::POST,
            &format!("/api/v4/projects/{pid}/snippets"),
            json!({"title": "t", "visibility": "public", "file_name": "x", "content": "y"})
        )
        .await
        .status,
        400
    );
    let ps = ok(
        &e.app,
        &e.alice,
        Method::POST,
        &format!("/api/v4/projects/{pid}/snippets"),
        json!({"title": "t", "visibility": "private", "file_name": "x.txt", "content": "y"}),
    )
    .await;
    assert_eq!(
        call(
            &e.app,
            &e.bob,
            Method::GET,
            &format!("/api/v4/projects/{pid}/snippets/{}", ps["id"]),
            Value::Null
        )
        .await
        .status,
        404
    );
    assert_eq!(
        call(
            &e.app,
            &e.bob,
            Method::GET,
            &format!("/api/v4/projects/{pid}/snippets"),
            Value::Null
        )
        .await
        .total,
        Some(0)
    );
    member(&e, &e.alice, pid, &e.bob, 20).await;
    assert_eq!(
        ok(
            &e.app,
            &e.bob,
            Method::GET,
            &format!("/api/v4/projects/{pid}/snippets"),
            Value::Null
        )
        .await
        .as_array()
        .unwrap()
        .len(),
        1
    );
    let r = call(
        &e.app,
        &e.bob,
        Method::GET,
        &format!("/api/v4/projects/{pid}/snippets/{}/raw", ps["id"]),
        Value::Null,
    )
    .await;
    assert_eq!(r.status, 200);
}
