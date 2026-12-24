//! Test reports, coverage and artifact browsing (SPEC-EVOLUTIVA E5.2). JUnit reports are counted
//! while they are uploaded (`quick-xml`, streaming) and read again in full only on request; zip
//! artifacts are browsed through their index (`zip`, in `spawn_blocking`) and always served as
//! attachments with `nosniff`, so an HTML artifact never runs in gitrs' origin.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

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
use crate::error::{ApiError, ApiResult, with_causes};
use crate::params::Params;
use crate::perm::{self, ProjectCtx};
use crate::state::{App, AppState};

/// Test cases read for one pipeline at most.
pub const MAX_CASES: usize = 100_000;
const MAX_OUTPUT: usize = 10 * 1024;
/// Text (names and output) of the cases returned for one pipeline at most; past it outputs are cut.
const MAX_TEXT: usize = 32 << 20;
/// A report may expand to this much, and one tag or text in it to this much: the parser holds one
/// at a time.
const MAX_XML: u64 = 512 << 20;
const MAX_XML_EVENT: u64 = 32 << 20;
/// Open elements, which the XML reader keeps the names of.
const MAX_XML_DEPTH: usize = 1000;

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

impl Case {
    fn text(&self) -> usize {
        self.name.len()
            + self.classname.len()
            + self.file.as_ref().map_or(0, String::len)
            + self.output.len()
    }
}

/// A reader that fails after `total` bytes, or `left` bytes before `left` is set again.
struct Metered<R> {
    inner: R,
    total: u64,
    left: Rc<Cell<u64>>,
}

impl<R: BufRead> Read for Metered<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut data = self.fill_buf()?;
        let n = data.read(buf)?;
        self.consume(n);
        Ok(n)
    }
}

impl<R: BufRead> BufRead for Metered<R> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        if self.left.get() == 0 || self.total == 0 {
            return Err(std::io::Error::other("the report is too large"));
        }
        self.inner.fill_buf()
    }
    fn consume(&mut self, n: usize) {
        self.total = self.total.saturating_sub(n as u64);
        self.left.set(self.left.get().saturating_sub(n as u64));
        self.inner.consume(n);
    }
}

/// Reads a JUnit XML document: totals, and the cases themselves with at most `text` bytes of names
/// and output when given. Fails beyond `max_cases` cases.
pub fn parse_junit<R: BufRead>(
    reader: R,
    max_cases: usize,
    text: Option<usize>,
) -> Result<(Summary, Vec<Case>), String> {
    let left = Rc::new(Cell::new(0));
    let mut r = quick_xml::Reader::from_reader(Metered {
        inner: reader,
        total: MAX_XML,
        left: left.clone(),
    });
    let mut text_left = text.unwrap_or(0);
    let mut buf = vec![];
    let mut sum = Summary::default();
    let mut cases = vec![];
    let mut cur: Option<Case> = None;
    let mut in_text = false;
    let mut depth: usize = 0;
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
    let mut finish =
        |mut c: Case, sum: &mut Summary, cases: &mut Vec<Case>| -> Result<(), String> {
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
            if text.is_some() {
                if c.text() > text_left {
                    c.output = String::new();
                }
                text_left = text_left
                    .checked_sub(c.text())
                    .ok_or("the names of the test cases are too long")?;
                cases.push(c);
            }
            Ok(())
        };
    loop {
        left.set(MAX_XML_EVENT);
        let event = r
            .read_event_into(&mut buf)
            .map_err(|e| format!("invalid XML: {}", with_causes(&e)))?;
        match &event {
            Event::Start(_) if depth == MAX_XML_DEPTH => {
                return Err("the report is nested too deeply".into());
            }
            Event::Start(_) => depth += 1,
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
        match event {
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

fn open_report(path: &std::path::Path) -> Result<impl BufRead + use<>, String> {
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    Ok(BufReader::new(flate2::read::GzDecoder::new(f)))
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
        parse_junit(open_report(&path)?, left, None).map(|(s, _)| s)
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

/// The cases of a job's report, within what is left of the pipeline's `MAX_CASES` and `MAX_TEXT`.
async fn read_cases(
    app: &App,
    project_id: i64,
    job_id: i64,
    left: &mut (usize, usize),
) -> ApiResult<Result<(Summary, Vec<Case>), String>> {
    let path = pipeline::junit_path(app, project_id, job_id);
    let (max_cases, text) = *left;
    let res = tokio::task::spawn_blocking(move || {
        parse_junit(open_report(&path)?, max_cases, Some(text))
    })
    .await
    .map_err(ApiError::internal)?;
    if let Ok((s, cases)) = &res {
        left.0 = left.0.saturating_sub(s.total as usize);
        left.1 = left
            .1
            .saturating_sub(cases.iter().map(Case::text).sum::<usize>());
    }
    Ok(res)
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
    let mut left = (MAX_CASES, MAX_TEXT);
    for (jid, name, project, perr) in report_jobs(&app, pl.id).await? {
        let (s, cases, err) = match read_cases(&app, project, jid, &mut left).await? {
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
    let mut left = (MAX_CASES, MAX_TEXT);
    for (jid, name, project, _) in report_jobs(app, pipeline_id).await? {
        if let Ok((_, cases)) = read_cases(app, project, jid, &mut left).await? {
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
    let source = crate::api::mrs::source_project_id(&mr);
    let source = match crate::events::load_project(&app, source).await? {
        Some(p) if p.id == ctx.id() || pipeline::reads_code(&app, &ctx, &p).await? => p.id,
        _ => ctx.id(),
    };
    let head: Option<i64> = sqlx::query_scalar(
        "SELECT p.id FROM pipelines p WHERE p.project_id IN (?, ?) AND p.sha = ? AND EXISTS (SELECT 1 FROM jobs j JOIN job_test_summaries s ON s.job_id = j.id WHERE j.pipeline_id = p.id) ORDER BY p.id DESC LIMIT 1",
    )
    .bind(ctx.id())
    .bind(source)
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

/// What a zip archive may make the server read before its first file: the index, of which every
/// entry stays in memory while the archive is open.
const MAX_ZIP_INDEX: u64 = 16 << 20;
const MAX_ENTRIES: usize = 100_000;
/// Limits of a recursive listing, whose size grows with the square of the depth.
const MAX_PATH: usize = 4096;
const MAX_LEVELS: usize = 128;
const MAX_LISTING: usize = 32 << 20;

/// A file that fails once more than `left` bytes were read from it.
pub struct ZipFile {
    inner: BufReader<std::fs::File>,
    left: Arc<AtomicU64>,
}

impl Read for ZipFile {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        let left = self.left.load(Ordering::Relaxed);
        if n as u64 > left {
            return Err(std::io::Error::other("the archive's index is too large"));
        }
        if left != u64::MAX {
            self.left.store(left - n as u64, Ordering::Relaxed);
        }
        Ok(n)
    }
}

impl Seek for ZipFile {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// Opens a zip archive someone uploaded; one with an index over `MAX_ZIP_INDEX` is refused before
/// it is in memory.
pub fn open_zip(path: &std::path::Path) -> Result<zip::ZipArchive<ZipFile>, String> {
    let left = Arc::new(AtomicU64::new(MAX_ZIP_INDEX));
    let file = ZipFile {
        inner: BufReader::new(std::fs::File::open(path).map_err(|e| e.to_string())?),
        left: left.clone(),
    };
    let z = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    if z.len() > MAX_ENTRIES {
        return Err("too many files in the archive".into());
    }
    left.store(u64::MAX, Ordering::Relaxed);
    Ok(z)
}

fn safe_path(p: &str) -> String {
    p.trim_matches('/').to_string()
}

const TOO_DEEP: &str =
    "the archive is too large to be listed recursively: list one directory at a time";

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
            let mut z = open_zip(&file)?;
            let mut out: HashMap<String, (bool, u64)> = HashMap::new();
            let mut listed = 0;
            for i in 0..z.len() {
                let e = z.by_index(i).map_err(|e| e.to_string())?;
                let name = e.name().map_err(|e| e.to_string())?.to_string();
                let Some(rest) = name.strip_prefix(&dir).filter(|r| !r.is_empty()) else {
                    continue;
                };
                // Keys are paths relative to `dir`: one level, or every directory on the way.
                let rest = rest.trim_end_matches('/');
                let ends = rest
                    .match_indices('/')
                    .map(|(i, _)| i)
                    .chain(std::iter::once(rest.len()));
                let levels = if recursive { MAX_LEVELS + 1 } else { 1 };
                if recursive && rest.len() > MAX_PATH {
                    return Err(TOO_DEEP.into());
                }
                for (k, end) in ends.take(levels).enumerate() {
                    if k == MAX_LEVELS {
                        return Err(TOO_DEEP.into());
                    }
                    let is_dir = end < rest.len() || e.is_dir();
                    let path = &rest[..end];
                    if !out.contains_key(path) {
                        listed += path.len();
                        if listed > MAX_LISTING {
                            return Err(TOO_DEEP.into());
                        }
                        out.insert(path.to_string(), (is_dir, 0));
                    }
                    let entry = out.get_mut(path).expect("inserted");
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
        .map_err(|e| {
            if e == TOO_DEEP {
                ApiError::bad_request(e)
            } else {
                ApiError::not_found("Artifact")
            }
        })?;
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

/// One file of an archive, with its size. The index is dropped once the file is found: a slow
/// download must not keep it in memory.
fn open_entry(path: &std::path::Path, name: &str) -> Result<(u64, Box<dyn Read + Send>), String> {
    let mut z = open_zip(path)?;
    let (start, compressed, size, method) = {
        let e = z.by_name(name).map_err(|e| e.to_string())?;
        if e.is_dir() {
            return Err("not a file".into());
        }
        let start = e.data_start().ok_or("the entry has no data")?;
        (start, e.compressed_size(), e.size(), e.compression())
    };
    drop(z);
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    f.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
    let data = f.take(compressed);
    let data: Box<dyn Read + Send> = match method {
        zip::CompressionMethod::Stored => Box::new(data),
        zip::CompressionMethod::Deflated => Box::new(flate2::read::DeflateDecoder::new(data)),
        other => return Err(format!("unsupported compression {other}")),
    };
    Ok((size, Box::new(data.take(size))))
}

/// Streams one file of a job's archive, always as an attachment.
async fn serve_entry(app: &App, j: &JobRow, path: &str) -> ApiResult<Response> {
    let file = pipeline::artifact_path(app, j.project_id, j.id);
    let name = safe_path(path);
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(4);
    let (meta_tx, meta_rx) = tokio::sync::oneshot::channel::<Result<u64, String>>();
    let n2 = name.clone();
    tokio::task::spawn_blocking(move || {
        let mut entry = match open_entry(&file, &n2) {
            Ok((size, e)) => {
                let _ = meta_tx.send(Ok(size));
                e
            }
            Err(e) => {
                let _ = meta_tx.send(Err(e));
                return;
            }
        };
        // Blocking threads are few: a client that stalls loses its own.
        let rt = tokio::runtime::Handle::current();
        let mut pace = crate::git::cmd::Pace::default();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match entry.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let sent = tx.send(Ok(Bytes::copy_from_slice(&buf[..n])));
                    if !matches!(rt.block_on(pace.wait(sent)), Some(Ok(()))) {
                        break;
                    }
                    pace.moved(n);
                }
                Err(e) => {
                    rt.block_on(pace.wait(tx.send(Err(e))));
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

/// Whether a ref name means a tag: a branch of the same name comes first.
pub async fn names_tag(app: &App, project_id: i64, ref_name: &str) -> ApiResult<bool> {
    let name = ref_name.to_string();
    app.repos
        .with(app.cfg.repo_path(project_id), move |r| {
            let is = |kind: &str| {
                crate::git::repo::resolve_commit(r, &format!("refs/{kind}/{name}")).is_some()
            };
            Ok(!is("heads") && is("tags"))
        })
        .await
}

/// The latest successful job named `job` on `ref_name` that kept artifacts. As when a pipeline is
/// created, the name is a branch's if there is one: a tag named like a (protected) branch must not
/// stand in for it.
async fn latest_job(app: &App, ctx: &ProjectCtx, ref_name: &str, job: &str) -> ApiResult<JobRow> {
    let tag = names_tag(app, ctx.id(), ref_name).await?;
    sqlx::query_as(
        "SELECT j.* FROM jobs j JOIN pipelines p ON p.id = j.pipeline_id JOIN job_artifacts a ON a.job_id = j.id AND a.file_type = 'archive' \
         WHERE j.project_id = ? AND p.tag = ? AND p.ref = ? AND j.name = ? AND j.status = 'success' ORDER BY j.id DESC LIMIT 1",
    )
    .bind(ctx.id())
    .bind(tag)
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
        let (s, cases) = super::parse_junit(&x[..], 100, Some(1000)).unwrap();
        assert_eq!(
            (s.total, s.success, s.failed, s.skipped, s.error),
            (4, 1, 1, 1, 1)
        );
        assert_eq!(cases[1].output, "boom\ntrace");
        assert!(super::parse_junit(&x[..], 3, None).is_err());
        // Past the text limit outputs go first, then names are an error.
        let (_, cases) = super::parse_junit(&x[..], 100, Some(10)).unwrap();
        assert_eq!(
            (cases[1].name.as_str(), cases[1].output.as_str()),
            ("b", "")
        );
        assert!(super::parse_junit(&x[..], 100, Some(3)).is_err());
    }

    #[test]
    fn a_huge_text_is_refused_while_it_is_read() {
        let x = b"<testsuite><testcase name=\"a\"><failure>"
            .chain(std::io::repeat(b'x'))
            .take(super::MAX_XML);
        use std::io::Read;
        let e = super::parse_junit(std::io::BufReader::new(x), 10, None).unwrap_err();
        assert!(e.contains("too large"), "{e}");
        let deep = "<a>".repeat(2000);
        let e = super::parse_junit(deep.as_bytes(), 10, None).unwrap_err();
        assert!(e.contains("nested"), "{e}");
        let flat = format!("<testsuite>{}</testsuite>", "<a></a>".repeat(2000));
        assert!(super::parse_junit(flat.as_bytes(), 10, None).is_ok());
    }

    fn zip_of(names: impl Iterator<Item = String>) -> std::path::PathBuf {
        use std::io::Write;
        let path =
            std::env::temp_dir().join(format!("gitrs-zip-{}.zip", crate::crypto::random_alnum(12)));
        let mut w = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let o = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for n in names {
            w.start_file(n, o).unwrap();
            w.write_all(b"x").unwrap();
        }
        w.finish().unwrap();
        path
    }

    #[test]
    fn archives_with_a_huge_index_are_not_opened() {
        let ok = zip_of((0..1000).map(|i| format!("dir/{i}.txt")));
        assert_eq!(super::open_zip(&ok).unwrap().len(), 1000);
        let (size, mut r) = super::open_entry(&ok, "dir/7.txt").unwrap();
        let mut s = String::new();
        std::io::Read::read_to_string(&mut r, &mut s).unwrap();
        assert_eq!((size, s.as_str()), (1, "x"));
        // 300 names of 60 KB make an index of 18 MB.
        let big = zip_of((0..300).map(|i| format!("{i}{}", "y".repeat(60_000))));
        assert!(super::open_zip(&big).is_err());
        let _ = std::fs::remove_file(ok);
        let _ = std::fs::remove_file(big);
    }
}
