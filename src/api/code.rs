//! Code browsing extras (SPEC-EVOLUTIVA E4.1, E4.2): project search (code, commits, issues, MRs),
//! last commit per tree entry, commit graph data, contributors. Every pass over history is one
//! streaming `git` process inside the git semaphore, with a time and size bound.

use std::collections::{BTreeMap, HashMap};
use std::process::Stdio;
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::auth::Auth;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::git::{cmd, repo};
use crate::params::{Params, paginated};
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

/// Code search bounds (spec E4.1).
const MAX_RESULTS: i64 = 1000;
const MAX_LINE: usize = 2000;
/// Last commit per tree entry: give up after this many commits or this long.
const LOGS_TREE_COMMITS: usize = 5000;
const LOGS_TREE_SECS: u64 = 2;
const NETWORK_PAGE: i64 = 300;
const CONTRIBUTORS_SECS: u64 = 20;
/// Contributions calendar: the days it covers (53 weeks), the projects it reads and for how long.
const CALENDAR_DAYS: i64 = 371;
const CALENDAR_PROJECTS: i64 = 100;
const CALENDAR_SECS: u64 = 8;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v4/projects/{id}/search", get(search))
        .route(
            "/api/v4/projects/{id}/repository/contributors",
            get(contributors),
        )
        .route("/-/projects/{id}/contributors", get(contributors))
        .route("/-/projects/{id}/logs_tree", get(logs_tree))
        .route("/-/projects/{id}/network", get(network))
        .route("/-/users/{id}/contributions", get(contributions))
}

async fn code_ctx(app: &App, auth: &Auth, id: &str) -> ApiResult<ProjectCtx> {
    let ctx = perm::project_ctx(app, auth, id).await?;
    ctx.require_code()?;
    Ok(ctx)
}

/// Streams the lines of a git command until `f` returns false, the deadline passes (`Err`), or the
/// output ends. The process is killed when we stop early.
async fn stream_lines(
    app: &App,
    dir: &std::path::Path,
    args: &[&str],
    deadline: Duration,
    mut f: impl FnMut(&str) -> bool,
) -> ApiResult<bool> {
    // Looking up a page of tree entries is short; the rest are long scans, which share their slots.
    let _permits = if deadline > Duration::from_secs(LOGS_TREE_SECS) {
        let (scan, git) = cmd::scan_permit(app).await?;
        (Some(scan), git)
    } else {
        (None, cmd::permit(app).await?)
    };
    let mut c = cmd::command(app, Some(dir));
    c.args(args).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = c
        .spawn()
        .map_err(|e| ApiError::internal(format!("spawning git: {e}")))?;
    let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();
    let start = Instant::now();
    loop {
        let left = deadline.saturating_sub(start.elapsed());
        match tokio::time::timeout(left, lines.next_line()).await {
            Err(_) => {
                let _ = child.kill().await;
                return Ok(false);
            }
            Ok(Ok(Some(l))) => {
                if !f(&l) {
                    let _ = child.kill().await;
                    return Ok(true);
                }
            }
            Ok(_) => break,
        }
    }
    let _ = child.wait().await;
    Ok(true)
}

/// `filename:`, `path:` and `extension:` filters of a code search, as git pathspecs.
fn parse_query(q: &str) -> (String, Vec<String>) {
    let mut terms = vec![];
    let mut specs = vec![];
    for w in q.split_whitespace() {
        if let Some(v) = w.strip_prefix("filename:") {
            specs.push(format!(":(glob,icase)**/{v}"));
        } else if let Some(v) = w.strip_prefix("path:") {
            specs.push(format!(":(glob,icase){}/**", v.trim_matches('/')));
        } else if let Some(v) = w.strip_prefix("extension:") {
            specs.push(format!(":(glob,icase)**/*.{}", v.trim_start_matches('.')));
        } else {
            terms.push(w);
        }
    }
    (terms.join(" "), specs)
}

/// `GET P/search?scope=blobs|commits|issues|merge_requests&search=…[&ref=…]`.
async fn search(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let scope = p.req("scope")?;
    let term = p.req("search")?;
    let mut p2 = p.clone();
    p2.map.remove("scope");
    match scope.as_str() {
        "issues" => {
            let ctx = perm::project_ctx(&app, &auth, &id).await?;
            super::issues::list(&app, &auth, &p2, Some(&ctx), Some(&term)).await
        }
        "merge_requests" => {
            let ctx = perm::project_ctx(&app, &auth, &id).await?;
            super::mrs::list(&app, &auth, &p2, Some(&ctx), Some(&term)).await
        }
        "blobs" => blobs(&app, &auth, &id, &term, &p, false).await,
        "wiki_blobs" => blobs(&app, &auth, &id, &term, &p, true).await,
        "commits" => commits(&app, &auth, &id, &term, &p).await,
        _ => Err(ApiError::param("scope does not have a valid value")),
    }
}

/// `blobs`, or `wiki_blobs` in the wiki repository (readable by anyone who sees the project).
async fn blobs(
    app: &App,
    auth: &Auth,
    id: &str,
    q: &str,
    p: &Params,
    wiki: bool,
) -> ApiResult<Response> {
    let ctx = if wiki {
        perm::project_ctx(app, auth, id).await?
    } else {
        code_ctx(app, auth, id).await?
    };
    let (term, specs) = parse_query(q);
    if term.chars().count() < 2 {
        return Err(ApiError::bad_request(
            "The search term must be at least 2 characters",
        ));
    }
    let page = p.page()?;
    let want = (page.offset() + page.limit()).min(MAX_RESULTS) as usize;
    let (dir, rev, r) = if wiki {
        let dir = app.cfg.wiki_path(ctx.id());
        if !dir.exists() {
            return Ok(Json(json!([])).into_response());
        }
        (dir, "HEAD".to_string(), super::wiki::BRANCH.to_string())
    } else {
        let rev = super::repository::resolve(app, &ctx, p.text("ref"))
            .await?
            .to_string();
        (
            app.cfg.repo_path(ctx.id()),
            rev,
            p.text("ref")
                .or(ctx.project.default_branch.clone())
                .unwrap_or_default(),
        )
    };
    let mut args = vec![
        "grep", "-n", "-I", "-i", "-F", "-z", "-e", &term, &rev, "--",
    ];
    args.extend(specs.iter().map(String::as_str));
    let mut hits: Vec<(String, i64, String)> = vec![];
    let finished = stream_lines(
        app,
        &dir,
        &args,
        Duration::from_secs(app.cfg.code_search_timeout),
        |l| {
            let mut parts = l.splitn(3, '\0');
            if let (Some(file), Some(n), Some(text)) = (parts.next(), parts.next(), parts.next()) {
                let path = file.split_once(':').map_or(file, |(_, p)| p).to_string();
                let text: String = text.chars().take(MAX_LINE).collect();
                hits.push((path, n.parse().unwrap_or(0), text));
            }
            hits.len() < want + 1
        },
    )
    .await?;
    if !finished {
        return Err(ApiError::new(
            StatusCode::REQUEST_TIMEOUT,
            "The search took too long; refine the search term",
        ));
    }
    let more = hits.len() > want;
    hits.truncate(want);
    let items: Vec<Value> = hits
        .iter()
        .skip(page.offset() as usize)
        .map(|(path, line, data)| {
            let basename = path.rsplit('/').next().unwrap_or(path);
            json!({"basename": basename.rsplit_once('.').map_or(basename, |(b, _)| b), "data": data, "path": path,
                "filename": path, "id": null, "ref": r, "startline": line, "project_id": ctx.id()})
        })
        .collect();
    let mut resp = Json(Value::Array(items)).into_response();
    crate::params::pagination_headers(
        resp.headers_mut(),
        &app.cfg.external_url,
        p,
        page,
        None,
        more,
    );
    Ok(resp)
}

async fn commits(app: &App, auth: &Auth, id: &str, q: &str, p: &Params) -> ApiResult<Response> {
    let ctx = code_ctx(app, auth, id).await?;
    let page = p.page()?;
    let rev = super::repository::resolve(app, &ctx, p.text("ref"))
        .await?
        .to_string();
    let want = (page.offset() + page.limit()).min(MAX_RESULTS);
    let grep = format!("--grep={q}");
    let n = format!("-n{}", want + 1);
    let mut ids: Vec<String> = vec![];
    // A hex term of at least 7 characters is also tried as a SHA.
    if q.len() >= 7 && q.len() <= 40 && q.chars().all(|c| c.is_ascii_hexdigit()) {
        let spec = format!("{q}^{{commit}}");
        let out = cmd::run(
            app,
            &app.cfg.repo_path(ctx.id()),
            &["rev-parse", "--verify", "--quiet", &spec],
            None,
            &[],
        )
        .await?;
        if out.ok() {
            ids.push(out.text());
        }
    }
    stream_lines(
        app,
        &app.cfg.repo_path(ctx.id()),
        &["log", "-i", "-F", &grep, "--format=%H", &n, &rev],
        Duration::from_secs(app.cfg.code_search_timeout),
        |l| {
            if !ids.iter().any(|i| i == l) {
                ids.push(l.to_string());
            }
            true
        },
    )
    .await?;
    let more = ids.len() as i64 > want;
    let slice: Vec<gix::ObjectId> = ids
        .iter()
        .take(want as usize)
        .skip(page.offset() as usize)
        .filter_map(|i| gix::ObjectId::from_hex(i.as_bytes()).ok())
        .collect();
    let infos = app
        .repos
        .with(app.cfg.repo_path(ctx.id()), move |r| {
            slice
                .into_iter()
                .map(|i| repo::commit_info(r, i))
                .collect::<ApiResult<Vec<_>>>()
        })
        .await?;
    let mut items: Vec<Value> = infos
        .iter()
        .map(|c| entities::commit(app, &ctx.project, c))
        .collect();
    entities::attach_commit_users(app, &mut items).await?;
    let mut resp = Json(Value::Array(items)).into_response();
    crate::params::pagination_headers(
        resp.headers_mut(),
        &app.cfg.external_url,
        p,
        page,
        None,
        more,
    );
    Ok(resp)
}

/// `GET /-/projects/:id/logs_tree?ref=&path=`: the last commit of each entry of a directory,
/// from one `git log --name-only` pass that stops when every entry has one, after 5,000 commits
/// or 2 seconds. Entries left out stay without a commit. No cache.
async fn logs_tree(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let commit = super::repository::resolve(&app, &ctx, p.text("ref")).await?;
    let dir = p
        .text("path")
        .unwrap_or_default()
        .trim_matches('/')
        .to_string();
    let d2 = dir.clone();
    let entries = app
        .repos
        .with(app.cfg.repo_path(ctx.id()), move |r| {
            repo::tree(r, commit, &d2, false)
        })
        .await?
        .ok_or_else(|| ApiError::not_found("Tree"))?;
    let mut last: HashMap<String, String> = HashMap::new();
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    let pathspec = if dir.is_empty() {
        ".".to_string()
    } else {
        dir.clone()
    };
    let rev = commit.to_string();
    let mut current = String::new();
    let mut seen = 0usize;
    let total = entries.len();
    stream_lines(
        &app,
        &app.cfg.repo_path(ctx.id()),
        &[
            "log",
            "--name-only",
            "--format=commit %H",
            &rev,
            "--",
            &pathspec,
        ],
        Duration::from_secs(LOGS_TREE_SECS),
        |l| {
            if let Some(sha) = l.strip_prefix("commit ") {
                current = sha.to_string();
                seen += 1;
                return seen <= LOGS_TREE_COMMITS && last.len() < total;
            }
            if let Some(rest) = l.strip_prefix(prefix.as_str()).filter(|r| !r.is_empty()) {
                let name = rest.split('/').next().unwrap_or(rest).to_string();
                last.entry(name).or_insert_with(|| current.clone());
            }
            last.len() < total
        },
    )
    .await?;
    let ids: Vec<gix::ObjectId> = last
        .values()
        .filter_map(|s| gix::ObjectId::from_hex(s.as_bytes()).ok())
        .collect();
    let infos = app
        .repos
        .with(app.cfg.repo_path(ctx.id()), move |r| {
            ids.into_iter()
                .map(|i| repo::commit_info(r, i))
                .collect::<ApiResult<Vec<_>>>()
        })
        .await?;
    let mut by_sha: HashMap<String, Value> = HashMap::new();
    let mut commits: Vec<Value> = infos
        .iter()
        .map(|c| entities::commit(&app, &ctx.project, c))
        .collect();
    entities::attach_commit_users(&app, &mut commits).await?;
    for c in commits {
        by_sha.insert(c["id"].as_str().unwrap_or_default().to_string(), c);
    }
    Ok(Json(Value::Array(
        entries
            .iter()
            .map(|e| {
                json!({"file_name": e.name, "type": e.kind, "commit": last.get(&e.name).and_then(|s| by_sha.get(s)).cloned()})
            })
            .collect(),
    )))
}

/// `GET /-/projects/:id/network?page=`: 300 commits per page of all branches and tags, newest
/// first, with parents and the refs pointing at them; lanes are drawn by the browser.
async fn network(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let page = p.i64("page")?.unwrap_or(1).max(1);
    let dir = app.cfg.repo_path(ctx.id());
    let refs_out = cmd::run_ok(
        &app,
        &dir,
        &[
            "for-each-ref",
            "--format=%(objectname) %(*objectname) %(refname)",
            "refs/heads",
            "refs/tags",
        ],
        None,
        &[],
    )
    .await?;
    let mut refs: HashMap<String, Vec<String>> = HashMap::new();
    for l in refs_out.text().lines() {
        let mut it = l.split(' ');
        let (obj, peeled, name) = (
            it.next().unwrap_or(""),
            it.next().unwrap_or(""),
            it.next().unwrap_or(""),
        );
        let target = if peeled.is_empty() { obj } else { peeled };
        let short = name
            .strip_prefix("refs/heads/")
            .or_else(|| name.strip_prefix("refs/tags/"))
            .unwrap_or(name);
        refs.entry(target.to_string())
            .or_default()
            .push(short.to_string());
    }
    let skip = format!("--skip={}", (page - 1) * NETWORK_PAGE);
    let n = format!("-n{}", NETWORK_PAGE + 1);
    let mut commits = vec![];
    stream_lines(&app, &app.cfg.repo_path(ctx.id()), &["log", "--branches", "--tags", "--date-order", "--format=%H%x00%P%x00%an%x00%ae%x00%aI%x00%s", &skip, &n], Duration::from_secs(10), |l| {
        let f: Vec<&str> = l.split('\0').collect();
        if f.len() == 6 {
            commits.push(json!({
                "id": f[0], "short_id": &f[0][..f[0].len().min(8)], "parent_ids": f[1].split_whitespace().collect::<Vec<_>>(),
                "author_name": f[2], "author_email": f[3], "authored_date": f[4], "title": f[5],
                "refs": refs.get(f[0]).cloned().unwrap_or_default(),
            }));
        }
        true
    })
    .await?;
    let more = commits.len() as i64 > NETWORK_PAGE;
    commits.truncate(NETWORK_PAGE as usize);
    Ok(Json(
        json!({"commits": commits, "next_page": if more { Some(page + 1) } else { None }}),
    ))
}

/// `GET /-/users/:id/contributions`: what the user did on each of the last 371 days, among what the
/// caller can see. Commits count like on GitHub: on the default branch, by one of the user's
/// confirmed emails, on the day the author wrote them; they are read from the projects the user is
/// a member of. Issues and merge requests count on the UTC day they were opened. `partial` when
/// not every project could be read in time.
async fn contributions(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let u = super::find_user(&app, &id).await?;
    let viewer = auth.user.as_ref();
    let mut scope = String::from("1=1");
    if let crate::auth::Via::Mcp {
        projects: Some(ids),
        ..
    } = &auth.via
    {
        let ids: Vec<String> = ids.iter().map(i64::to_string).collect();
        scope = format!("p.id IN ({})", ids.join(","));
    }
    let since = (chrono::Utc::now() - chrono::Duration::days(CALENDAR_DAYS))
        .format("%Y-%m-%d")
        .to_string();
    let mut days: BTreeMap<String, i64> = BTreeMap::new();
    let mut opened = [0i64; 2];
    for (n, (table, filter)) in [
        ("issues", perm::visibility_filter(viewer)),
        ("merge_requests", perm::code_filter(viewer)),
    ]
    .into_iter()
    .enumerate()
    {
        let rows: Vec<(String, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
            "SELECT substr(t.created_at, 1, 10), COUNT(*) FROM {table} t JOIN projects p ON p.id = t.project_id \
             WHERE t.author_id = ? AND t.created_at >= ? AND {filter} AND {scope} GROUP BY 1"
        )))
        .bind(u.id)
        .bind(&since)
        .fetch_all(&app.db)
        .await?;
        for (day, count) in rows {
            *days.entry(day).or_default() += count;
            opened[n] += count;
        }
    }

    let mut emails: Vec<String> = sqlx::query_scalar(
        "SELECT lower(email) FROM user_emails WHERE user_id = ? AND confirmed_at IS NOT NULL",
    )
    .bind(u.id)
    .fetch_all(&app.db)
    .await?;
    emails.push(format!(
        "{}@users.noreply.{}",
        u.username.to_lowercase(),
        app.cfg.host.to_lowercase()
    ));
    // shortcut: the 100 most recently active projects, read one after the other on every request;
    // cache the counts per project and head commit when profiles get slow.
    let projects: Vec<(i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(&*format!(
        "SELECT p.id, p.default_branch FROM projects p WHERE p.default_branch IS NOT NULL AND {} AND {} AND {scope} \
         ORDER BY p.last_activity_at DESC LIMIT {CALENDAR_PROJECTS}",
        perm::code_filter(viewer),
        perm::membership_filter(u.id)
    )))
    .fetch_all(&app.db)
    .await?;
    let mut args = vec![
        "log".to_string(),
        "--fixed-strings".into(),
        "--regexp-ignore-case".into(),
        format!("--since={since}"),
        "--format=%ae%x00%ad".into(),
        "--date=short".into(),
    ];
    args.extend(emails.iter().map(|e| format!("--author={e}")));
    let start = Instant::now();
    let (mut commits, mut partial) = (0i64, false);
    for (pid, branch) in projects {
        let left = Duration::from_secs(CALENDAR_SECS).saturating_sub(start.elapsed());
        if left.is_zero() {
            partial = true;
            break;
        }
        let rev = format!("refs/heads/{branch}");
        let mut argv: Vec<&str> = args.iter().map(String::as_str).collect();
        argv.extend([rev.as_str(), "--"]);
        // --author matches a substring of the author line, and --since the committer date.
        let done = stream_lines(
            &app,
            &app.cfg.repo_path(pid),
            &argv,
            left.min(Duration::from_secs(LOGS_TREE_SECS)),
            |l| {
                if let Some((email, day)) = l.split_once('\0')
                    && day >= since.as_str()
                    && emails.contains(&email.to_lowercase())
                {
                    *days.entry(day.to_string()).or_default() += 1;
                    commits += 1;
                }
                true
            },
        )
        .await?;
        partial |= !done;
    }
    Ok(Json(json!({
        "from": since, "days": days, "commits": commits,
        "issues": opened[0], "merge_requests": opened[1], "partial": partial,
    })))
}

/// `GET P/repository/contributors[?ref=&order_by=name|email|commits&sort=asc|desc]`: commits,
/// additions and deletions per author from one `git log --numstat` pass (503 after 20 s).
/// `GET /-/projects/:id/contributors` is the same list with the gitrs user of each author.
async fn contributors(
    State(app): State<AppState>,
    auth: Auth,
    uri: axum::http::Uri,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = code_ctx(&app, &auth, &id).await?;
    let rev = super::repository::resolve(&app, &ctx, p.text("ref"))
        .await?
        .to_string();
    let mut stats: BTreeMap<(String, String), (i64, i64, i64)> = BTreeMap::new();
    let mut cur: Option<(String, String)> = None;
    let done = stream_lines(
        &app,
        &app.cfg.repo_path(ctx.id()),
        &[
            "log",
            "--no-merges",
            "--numstat",
            "--format=@@%an%x00%ae",
            &rev,
        ],
        Duration::from_secs(CONTRIBUTORS_SECS),
        |l| {
            if let Some(a) = l.strip_prefix("@@") {
                let (n, e) = a.split_once('\0').unwrap_or((a, ""));
                let key = (n.to_string(), e.to_lowercase());
                stats.entry(key.clone()).or_default().0 += 1;
                cur = Some(key);
            } else if let Some(k) = &cur {
                let mut it = l.split('\t');
                if let (Some(a), Some(d)) = (it.next(), it.next()) {
                    let s = stats.entry(k.clone()).or_default();
                    s.1 += a.parse::<i64>().unwrap_or(0);
                    s.2 += d.parse::<i64>().unwrap_or(0);
                }
            }
            true
        },
    )
    .await?;
    if !done {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "The contributors could not be computed in time",
        ));
    }
    let mut list: Vec<Value> = stats
        .into_iter()
        .map(|((name, email), (c, a, d))| json!({"name": name, "email": email, "commits": c, "additions": a, "deletions": d}))
        .collect();
    let key = p.str("order_by").unwrap_or_else(|| "commits".into());
    if !matches!(key.as_str(), "name" | "email" | "commits") {
        return Err(ApiError::param("order_by does not have a valid value"));
    }
    list.sort_by(|a, b| match key.as_str() {
        "commits" => a["commits"].as_i64().cmp(&b["commits"].as_i64()),
        k => a[k].as_str().cmp(&b[k].as_str()),
    });
    let asc =
        p.str("sort").as_deref() == Some("asc") || (key != "commits" && p.str("sort").is_none());
    if !asc {
        list.reverse();
    }
    if !uri.path().starts_with("/-/") {
        let page = p.page()?;
        let total = list.len() as i64;
        let items = list
            .into_iter()
            .skip(page.offset() as usize)
            .take(page.limit() as usize)
            .collect();
        return Ok(paginated(
            &app.cfg.external_url,
            &p,
            page,
            items,
            Some(total),
        ));
    }
    // Contributors map to users like commit authors do (E2.1).
    let mut users: Vec<Value> = list
        .iter()
        .map(|c| json!({"author_email": c["email"], "committer_email": c["email"]}))
        .collect();
    entities::attach_commit_users(&app, &mut users).await?;
    for (c, u) in list.iter_mut().zip(users) {
        c["user"] = u["author"].clone();
    }
    let page = p.page()?;
    let total = list.len() as i64;
    let items = list
        .into_iter()
        .skip(page.offset() as usize)
        .take(page.limit() as usize)
        .collect();
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn query_filters() {
        let (t, s) = super::parse_query("hello world filename:main.rs path:src/ extension:.py");
        assert_eq!(t, "hello world");
        assert_eq!(
            s,
            [
                ":(glob,icase)**/main.rs",
                ":(glob,icase)src/**",
                ":(glob,icase)**/*.py"
            ]
        );
    }
}
