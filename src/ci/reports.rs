//! Test reports, coverage and artifact browsing (SPEC-EVOLUTIVA E5.2). JUnit reports are counted
//! while they are uploaded (`quick-xml`, streaming) and read again in full only on request; zip
//! artifacts are browsed through their index (`zip`, in `spawn_blocking`) and always served as
//! attachments with `nosniff`, so an HTML artifact never runs in gitrs' origin.

use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Read};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, header};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use bytes::Bytes;
use quick_xml::events::Event;
use serde_json::{Value, json};

use super::pipeline::{self, JobRow, PipelineRow};
use crate::auth::Auth;
use crate::error::{ApiError, ApiResult};
use crate::params::Params;
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

/// Test cases read for one pipeline at most.
pub const MAX_CASES: usize = 100_000;
const MAX_OUTPUT: usize = 10 * 1024;

pub fn router() -> Router<AppState> {
    let p = "/api/v4/projects/{id}";
    Router::new()
        .route(
            &format!("{p}/pipelines/{{pid}}/test_report"),
            get(test_report),
        )
        .route(
            &format!("{p}/pipelines/{{pid}}/test_report_summary"),
            get(test_report_summary),
        )
        .route(
            "/-/projects/{id}/merge_requests/{iid}/test_reports",
            get(mr_test_reports),
        )
        .route(
            &format!("{p}/jobs/{{jid}}/artifacts/tree"),
            get(artifacts_tree),
        )
        .route(
            &format!("{p}/jobs/{{jid}}/artifacts/{{*path}}"),
            get(artifact_file),
        )
        .route(
            &format!("{p}/jobs/artifacts/{{ref_name}}/download"),
            get(ref_download),
        )
        .route(
            &format!("{p}/jobs/artifacts/{{ref_name}}/raw/{{*path}}"),
            get(ref_raw),
        )
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Summary {
    pub total: i64,
    pub success: i64,
    pub failed: i64,
    pub skipped: i64,
    pub error: i64,
    pub time: f64,
}

#[derive(Debug, Clone)]
pub struct Case {
    pub name: String,
    pub classname: String,
    pub file: Option<String>,
    pub status: &'static str,
    pub time: f64,
    pub output: String,
}

/// Reads a JUnit XML document: totals, and the cases themselves when `collect`. Fails beyond
/// `max_cases` cases.
pub fn parse_junit<R: BufRead>(
    reader: R,
    max_cases: usize,
    collect: bool,
) -> Result<(Summary, Vec<Case>), String> {
    let mut r = quick_xml::Reader::from_reader(reader);
    let mut buf = vec![];
    let mut sum = Summary::default();
    let mut cases = vec![];
    let mut cur: Option<Case> = None;
    let mut in_text = false;
    let attr = |e: &quick_xml::events::BytesStart, k: &str| -> Option<String> {
        e.attributes()
            .flatten()
            .find(|a| a.key.as_ref() == k)
            .map(|a| {
                a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                    .map(|v| v.to_string())
                    .unwrap_or_else(|_| a.value.to_string())
            })
    };
    let new_case = |e: &quick_xml::events::BytesStart| Case {
        name: attr(e, "name").unwrap_or_default(),
        classname: attr(e, "classname").unwrap_or_default(),
        file: attr(e, "file"),
        status: "success",
        time: attr(e, "time").and_then(|t| t.parse().ok()).unwrap_or(0.0),
        output: String::new(),
    };
    let finish = |c: Case, sum: &mut Summary, cases: &mut Vec<Case>| -> Result<(), String> {
        sum.total += 1;
        sum.time += c.time;
        match c.status {
            "failed" => sum.failed += 1,
            "error" => sum.error += 1,
            "skipped" => sum.skipped += 1,
            _ => sum.success += 1,
        }
        if sum.total as usize > max_cases {
            return Err(format!("more than {max_cases} test cases"));
        }
        if collect {
            cases.push(c);
        }
        Ok(())
    };
    loop {
        match r
            .read_event_into(&mut buf)
            .map_err(|e| format!("invalid XML: {e}"))?
        {
            Event::Start(e) if e.local_name().as_ref() == "testcase" => cur = Some(new_case(&e)),
            Event::Empty(e) if e.local_name().as_ref() == "testcase" => {
                finish(new_case(&e), &mut sum, &mut cases)?
            }
            Event::End(e) if e.local_name().as_ref() == "testcase" => {
                if let Some(c) = cur.take() {
                    finish(c, &mut sum, &mut cases)?;
                }
            }
            Event::Start(e) | Event::Empty(e) if cur.is_some() => {
                let c = cur.as_mut().expect("checked");
                match e.local_name().as_ref() {
                    "failure" => c.status = "failed",
                    "error" => c.status = "error",
                    "skipped" => c.status = "skipped",
                    _ => {}
                }
                if let Some(m) = attr(&e, "message")
                    .filter(|_| matches!(e.local_name().as_ref(), "failure" | "error" | "skipped"))
                {
                    push_output(&mut c.output, &m);
                }
                in_text = matches!(
                    e.local_name().as_ref(),
                    "failure" | "error" | "system-out" | "system-err"
                );
            }
            Event::Text(t) if in_text => {
                if let Some(c) = cur.as_mut() {
                    push_output(&mut c.output, t.as_ref());
                }
            }
            Event::CData(t) if in_text => {
                if let Some(c) = cur.as_mut() {
                    push_output(&mut c.output, t.as_ref());
                }
            }
            Event::End(_) => in_text = false,
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok((sum, cases))
}

fn push_output(out: &mut String, s: &str) {
    if out.len() < MAX_OUTPUT {
        if !out.is_empty() {
            out.push('\n');
        }
        out.extend(s.chars().take(MAX_OUTPUT - out.len()));
    }
}

/// Counts a stored (gzip) report: called after its upload.
pub async fn summarize(app: &App, j: &JobRow) -> ApiResult<()> {
    let path = pipeline::junit_path(app, j.project_id, j.id);
    let others: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(total), 0) FROM job_test_summaries WHERE pipeline_id = ? AND job_id != ?")
        .bind(j.pipeline_id)
        .bind(j.id)
        .fetch_one(&app.db)
        .await?;
    let left = MAX_CASES.saturating_sub(others as usize);
    let res = tokio::task::spawn_blocking(move || -> Result<Summary, String> {
        let f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        parse_junit(BufReader::new(flate2::read::GzDecoder::new(f)), left, false).map(|(s, _)| s)
    })
    .await
    .map_err(ApiError::internal)?;
    let (s, err) = match res {
        Ok(s) => (s, None),
        Err(e) => (Summary::default(), Some(e)),
    };
    sqlx::query(
        "INSERT OR REPLACE INTO job_test_summaries (job_id, pipeline_id, total, success, failed, skipped, error, time, parse_error) VALUES (?,?,?,?,?,?,?,?,?)",
    )
    .bind(j.id)
    .bind(j.pipeline_id)
    .bind(s.total)
    .bind(s.success)
    .bind(s.failed)
    .bind(s.skipped)
    .bind(s.error)
    .bind(s.time)
    .bind(err)
    .execute(&app.db)
    .await?;
    Ok(())
}

async fn pipeline_ctx(
    app: &App,
    auth: &Auth,
    id: &str,
    pid: i64,
) -> ApiResult<(ProjectCtx, PipelineRow)> {
    let ctx = perm::project_ctx(app, auth, id).await?;
    ctx.require_code()?;
    let pl = pipeline::pipeline(app, pid)
        .await?
        .filter(|p| p.project_id == ctx.id())
        .ok_or_else(|| ApiError::not_found("Pipeline"))?;
    Ok((ctx, pl))
}

/// The jobs of a pipeline that have a report, with their names (latest attempt only).
async fn report_jobs(app: &App, pipeline_id: i64) -> ApiResult<Vec<(i64, String, i64, String)>> {
    Ok(sqlx::query_as(
        "SELECT j.id, j.name, j.project_id, COALESCE(s.parse_error, '') FROM jobs j JOIN job_test_summaries s ON s.job_id = j.id \
         WHERE j.pipeline_id = ? AND j.retried = 0 ORDER BY j.name",
    )
    .bind(pipeline_id)
    .fetch_all(&app.db)
    .await?)
}

async fn read_cases(
    app: &App,
    project_id: i64,
    job_id: i64,
) -> ApiResult<Result<(Summary, Vec<Case>), String>> {
    let path = pipeline::junit_path(app, project_id, job_id);
    tokio::task::spawn_blocking(move || -> Result<(Summary, Vec<Case>), String> {
        let f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        parse_junit(
            BufReader::new(flate2::read::GzDecoder::new(f)),
            MAX_CASES,
            true,
        )
    })
    .await
    .map_err(ApiError::internal)
}

fn counts(s: &Summary) -> Value {
    json!({"total_time": s.time, "total_count": s.total, "success_count": s.success, "failed_count": s.failed,
        "skipped_count": s.skipped, "error_count": s.error})
}

/// `GET P/pipelines/:id/test_report`: one suite per job with a report, every case.
async fn test_report(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, pid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let (_ctx, pl) = pipeline_ctx(&app, &auth, &id, pid).await?;
    let mut total = Summary::default();
    let mut suites = vec![];
    for (jid, name, project, perr) in report_jobs(&app, pl.id).await? {
        let (s, cases, err) = match read_cases(&app, project, jid).await? {
            Ok((s, c)) => (s, c, if perr.is_empty() { None } else { Some(perr) }),
            Err(e) => (Summary::default(), vec![], Some(e)),
        };
        total.total += s.total;
        total.success += s.success;
        total.failed += s.failed;
        total.skipped += s.skipped;
        total.error += s.error;
        total.time += s.time;
        let mut v = counts(&s);
        v["name"] = json!(name);
        v["suite_error"] = json!(err);
        v["test_cases"] = json!(cases
            .iter()
            .map(|c| json!({"status": c.status, "name": c.name, "classname": c.classname, "file": c.file,
                "execution_time": c.time, "system_output": if c.output.is_empty() { None } else { Some(&c.output) },
                "stack_trace": null, "attachment_url": null}))
            .collect::<Vec<_>>());
        suites.push(v);
    }
    let mut v = counts(&total);
    v["test_suites"] = json!(suites);
    Ok(Json(v))
}

/// Job id, name, total, success, failed, skipped, error, time, parse error.
type SummaryRow = (i64, String, i64, i64, i64, i64, i64, f64, Option<String>);

/// `GET P/pipelines/:id/test_report_summary`: the counts computed at upload.
async fn test_report_summary(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, pid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let (_ctx, pl) = pipeline_ctx(&app, &auth, &id, pid).await?;
    let rows: Vec<SummaryRow> = sqlx::query_as(
        "SELECT j.id, j.name, s.total, s.success, s.failed, s.skipped, s.error, s.time, s.parse_error FROM jobs j \
         JOIN job_test_summaries s ON s.job_id = j.id WHERE j.pipeline_id = ? AND j.retried = 0 ORDER BY j.name",
    )
    .bind(pl.id)
    .fetch_all(&app.db)
    .await?;
    let mut t = Summary::default();
    let suites: Vec<Value> = rows
        .iter()
        .map(|(jid, name, total, success, failed, skipped, error, time, err)| {
            t.total += total;
            t.success += success;
            t.failed += failed;
            t.skipped += skipped;
            t.error += error;
            t.time += time;
            json!({"name": name, "total_time": time, "total_count": total, "success_count": success, "failed_count": failed,
                "skipped_count": skipped, "error_count": error, "build_ids": [jid], "suite_error": err})
        })
        .collect();
    Ok(Json(json!({
        "total": {"time": t.time, "count": t.total, "success": t.success, "failed": t.failed, "skipped": t.skipped, "error": t.error, "suite_error": null},
        "test_suites": suites,
    })))
}

/// Failing cases of a pipeline as (suite, classname, name).
async fn failures(app: &App, pipeline_id: i64) -> ApiResult<BTreeSet<(String, String, String)>> {
    let mut out = BTreeSet::new();
    for (jid, name, project, _) in report_jobs(app, pipeline_id).await? {
        if let Ok((_, cases)) = read_cases(app, project, jid).await? {
            for c in cases
                .into_iter()
                .filter(|c| matches!(c.status, "failed" | "error"))
            {
                out.insert((name.clone(), c.classname, c.name));
            }
        }
    }
    Ok(out)
}

/// `GET /-/projects/:id/merge_requests/:iid/test_reports`: tests failing in the MR's head
/// pipeline compared with the latest pipeline of the target branch.
async fn mr_test_reports(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, iid)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    let mr = crate::api::mrs::load(&app, &ctx, iid).await?;
    let head: Option<i64> = sqlx::query_scalar(
        "SELECT p.id FROM pipelines p WHERE p.project_id IN (?, ?) AND p.sha = ? AND EXISTS (SELECT 1 FROM jobs j JOIN job_test_summaries s ON s.job_id = j.id WHERE j.pipeline_id = p.id) ORDER BY p.id DESC LIMIT 1",
    )
    .bind(ctx.id())
    .bind(crate::api::mrs::source_project_id(&mr))
    .bind(&mr.head_sha)
    .fetch_optional(&app.db)
    .await?;
    let base: Option<i64> = sqlx::query_scalar(
        "SELECT p.id FROM pipelines p WHERE p.project_id = ? AND p.ref = ? AND p.tag = 0 AND EXISTS (SELECT 1 FROM jobs j JOIN job_test_summaries s ON s.job_id = j.id WHERE j.pipeline_id = p.id) ORDER BY p.id DESC LIMIT 1",
    )
    .bind(ctx.id())
    .bind(&mr.target_branch)
    .fetch_optional(&app.db)
    .await?;
    let Some(head) = head else {
        return Ok(Json(
            json!({"head_pipeline_id": null, "base_pipeline_id": base, "new_failures": [], "existing_failures": [], "resolved_failures": []}),
        ));
    };
    let h = failures(&app, head).await?;
    let b = match base {
        Some(b) => failures(&app, b).await?,
        None => BTreeSet::new(),
    };
    let row = |(s, c, n): &(String, String, String)| json!({"suite": s, "classname": c, "name": n});
    Ok(Json(json!({
        "head_pipeline_id": head, "base_pipeline_id": base,
        "new_failures": h.difference(&b).map(row).collect::<Vec<_>>(),
        "existing_failures": h.intersection(&b).map(row).collect::<Vec<_>>(),
        "resolved_failures": b.difference(&h).map(row).collect::<Vec<_>>(),
    })))
}

/// The job's coverage: the last match of its `coverage: '/regex/'` in the log, as a number.
pub async fn coverage(app: &App, j: &JobRow) -> Option<f64> {
    let pattern = j.def()["coverage"].as_str()?.to_string();
    let re = regex::Regex::new(pattern.strip_prefix('/')?.strip_suffix('/')?).ok()?;
    let log = tokio::fs::read(pipeline::log_path(app, j)).await.ok()?;
    let text = String::from_utf8_lossy(&log);
    let m = re.find_iter(&text).last()?;
    let num = regex::Regex::new(r"\d+(?:\.\d+)?").ok()?;
    num.find(m.as_str())?.as_str().parse().ok()
}

// ---- Artifact browsing ----

async fn job_ctx(app: &App, auth: &Auth, id: &str, jid: i64) -> ApiResult<(ProjectCtx, JobRow)> {
    let ctx = perm::project_ctx(app, auth, id).await?;
    ctx.require_code()?;
    let j = pipeline::job(app, jid)
        .await?
        .filter(|j| j.project_id == ctx.id())
        .ok_or_else(|| ApiError::not_found("Job"))?;
    Ok((ctx, j))
}

fn safe_path(p: &str) -> String {
    p.trim_matches('/').to_string()
}

/// `GET P/jobs/:id/artifacts/tree?path=&recursive=`: the archive's entries directly under `path`,
/// or every entry below it.
async fn artifacts_tree(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, jid)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let (_ctx, j) = job_ctx(&app, &auth, &id, jid).await?;
    let file = pipeline::artifact_path(&app, j.project_id, j.id);
    let dir = p
        .text("path")
        .map(|d| format!("{}/", safe_path(&d)))
        .unwrap_or_default();
    let recursive = p.flag("recursive")?;
    let entries =
        tokio::task::spawn_blocking(move || -> Result<Vec<(String, bool, u64)>, String> {
            let f = std::fs::File::open(&file).map_err(|_| "no artifacts".to_string())?;
            let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
            let mut out: HashMap<String, (bool, u64)> = HashMap::new();
            for i in 0..z.len() {
                let e = z.by_index(i).map_err(|e| e.to_string())?;
                let name = e.name().map_err(|e| e.to_string())?.to_string();
                let Some(rest) = name.strip_prefix(&dir).filter(|r| !r.is_empty()) else {
                    continue;
                };
                // Keys are paths relative to `dir`: one level, or every directory on the way.
                let parts: Vec<&str> = rest.trim_end_matches('/').split('/').collect();
                let depths = if recursive { 1..=parts.len() } else { 1..=1 };
                for k in depths {
                    let is_dir = k < parts.len() || e.is_dir();
                    let entry = out.entry(parts[..k].join("/")).or_insert((is_dir, 0));
                    entry.0 |= is_dir;
                    if !is_dir {
                        entry.1 = e.size();
                    }
                }
            }
            let mut v: Vec<(String, bool, u64)> =
                out.into_iter().map(|(n, (d, s))| (n, d, s)).collect();
            v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            Ok(v)
        })
        .await
        .map_err(ApiError::internal)?
        .map_err(|_| ApiError::not_found("Artifact"))?;
    let base = p.text("path").map(|d| safe_path(&d)).unwrap_or_default();
    Ok(Json(Value::Array(
        entries
            .iter()
            .map(|(n, d, s)| {
                let path = if base.is_empty() { n.clone() } else { format!("{base}/{n}") };
                json!({"name": n.rsplit('/').next(), "path": path, "type": if *d { "tree" } else { "blob" }, "size": if *d { None } else { Some(s) }})
            })
            .collect(),
    )))
}

/// Streams one file of a job's archive, always as an attachment.
async fn serve_entry(app: &App, j: &JobRow, path: &str) -> ApiResult<Response> {
    let file = pipeline::artifact_path(app, j.project_id, j.id);
    let name = safe_path(path);
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(4);
    let (meta_tx, meta_rx) = tokio::sync::oneshot::channel::<Result<u64, String>>();
    let n2 = name.clone();
    tokio::task::spawn_blocking(move || {
        let open = || -> Result<zip::ZipArchive<std::fs::File>, String> {
            let f = std::fs::File::open(&file).map_err(|e| e.to_string())?;
            zip::ZipArchive::new(f).map_err(|e| e.to_string())
        };
        let mut z = match open() {
            Ok(z) => z,
            Err(e) => {
                let _ = meta_tx.send(Err(e));
                return;
            }
        };
        let mut entry = match z.by_name(&n2) {
            Ok(e) if !e.is_dir() => e,
            _ => {
                let _ = meta_tx.send(Err("not found".into()));
                return;
            }
        };
        let _ = meta_tx.send(Ok(entry.size()));
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match entry.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx
                        .blocking_send(Ok(Bytes::copy_from_slice(&buf[..n])))
                        .is_err()
                    {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.blocking_send(Err(e));
                    break;
                }
            }
        }
    });
    let size = meta_rx
        .await
        .map_err(ApiError::internal)?
        .map_err(|_| ApiError::not_found("File"))?;
    let stream = futures_util::stream::poll_fn(move |cx| rx.poll_recv(cx));
    let mut r = Response::new(Body::from_stream(stream));
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    let base: String = name
        .rsplit('/')
        .next()
        .unwrap_or(&name)
        .chars()
        .filter(|c| c.is_ascii_graphic() && *c != '"' && *c != '\\')
        .collect();
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{base}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(r)
}

/// `GET P/jobs/:id/artifacts/*path`.
async fn artifact_file(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, jid, path)): Path<(String, i64, String)>,
) -> ApiResult<Response> {
    let (_ctx, j) = job_ctx(&app, &auth, &id, jid).await?;
    serve_entry(&app, &j, &path).await
}

/// The latest successful job named `job` on `ref_name` that kept artifacts.
async fn latest_job(app: &App, ctx: &ProjectCtx, ref_name: &str, job: &str) -> ApiResult<JobRow> {
    sqlx::query_as(
        "SELECT j.* FROM jobs j JOIN pipelines p ON p.id = j.pipeline_id JOIN job_artifacts a ON a.job_id = j.id AND a.file_type = 'archive' \
         WHERE j.project_id = ? AND p.ref = ? AND j.name = ? AND j.status = 'success' ORDER BY j.id DESC LIMIT 1",
    )
    .bind(ctx.id())
    .bind(ref_name)
    .bind(job)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found("Job"))
}

/// `GET P/jobs/artifacts/:ref_name/download?job=`.
async fn ref_download(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, ref_name)): Path<(String, String)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    let j = latest_job(&app, &ctx, &ref_name, &p.req("job")?).await?;
    super::runner::serve_artifact(&app, &j).await
}

/// `GET P/jobs/artifacts/:ref_name/raw/*path?job=`.
async fn ref_raw(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, ref_name, path)): Path<(String, String, String)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    let j = latest_job(&app, &ctx, &ref_name, &p.req("job")?).await?;
    serve_entry(&app, &j, &path).await
}

#[cfg(test)]
mod tests {
    #[test]
    fn junit_counts() {
        let x = br#"<testsuites><testsuite name="s"><testcase name="a" classname="c" time="0.5"/>
<testcase name="b" classname="c"><failure message="boom">trace</failure></testcase>
<testcase name="d" classname="c"><skipped/></testcase><testcase name="e" classname="c"><error/></testcase></testsuite></testsuites>"#;
        let (s, cases) = super::parse_junit(&x[..], 100, true).unwrap();
        assert_eq!(
            (s.total, s.success, s.failed, s.skipped, s.error),
            (4, 1, 1, 1, 1)
        );
        assert_eq!(cases[1].output, "boom\ntrace");
        assert!(super::parse_junit(&x[..], 3, false).is_err());
    }
}
