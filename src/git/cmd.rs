//! Running the `git` binary: clean environment, bounded concurrency, pack memory limits.

use std::future::Future;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::io::ReaderStream;

use crate::error::{ApiError, ApiResult};
use crate::state::App;

pub const ZERO_SHA: &str = "0000000000000000000000000000000000000000";

pub async fn permit(app: &App) -> ApiResult<OwnedSemaphorePermit> {
    acquire(app.git_sem.clone()).await
}

async fn acquire(sem: Arc<Semaphore>) -> ApiResult<OwnedSemaphorePermit> {
    tokio::time::timeout(Duration::from_secs(60), sem.acquire_owned())
        .await
        .map_err(|_| {
            ApiError::new(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "Too many git operations in progress",
            )
        })?
        .map_err(ApiError::internal)
}

/// The client a git process works for, for `client_permit`.
pub fn client_key(user_id: Option<i64>, ip: std::net::IpAddr) -> String {
    match user_id {
        Some(id) => format!("user:{id}"),
        None => format!("ip:{}", crate::state::client_net(ip)),
    }
}

/// A `permit` for a process whose pace the client decides (clones, pushes, downloads): one client
/// never holds them all, so a slow or hostile one leaves git to the others.
pub struct ClientPermit {
    _git: OwnedSemaphorePermit,
    _slot: OwnedSemaphorePermit,
}

pub async fn client_permit(app: &App, client: &str) -> ApiResult<ClientPermit> {
    let slots = {
        let mut m = app.git_clients.lock().unwrap();
        m.retain(|_, s| Arc::strong_count(s) > 1);
        let max = (app.cfg.max_git_processes - 1).max(1);
        m.entry(client.to_string())
            .or_insert_with(|| Arc::new(Semaphore::new(max)))
            .clone()
    };
    let slot = acquire(slots).await?;
    Ok(ClientPermit {
        _git: permit(app).await?,
        _slot: slot,
    })
}

/// A `permit` for a long pass over history: they share half of the git processes.
pub async fn scan_permit(app: &App) -> ApiResult<(OwnedSemaphorePermit, OwnedSemaphorePermit)> {
    let scan = acquire(app.scan_sem.clone()).await?;
    Ok((scan, permit(app).await?))
}

/// Patience with a client that git waits for: it may pause for `IDLE`, and in all it may keep git
/// waiting for `PATIENCE` plus the time its data takes at `MIN_RATE`.
#[derive(Default)]
pub struct Pace {
    waited: Duration,
    bytes: u64,
}

const IDLE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 120 });
const PATIENCE: Duration = Duration::from_secs(600);
const MIN_RATE: u64 = 8 << 10; // bytes per second

impl Pace {
    /// Waits for something the client does; None once it takes too long.
    pub async fn wait<T>(&mut self, f: impl Future<Output = T>) -> Option<T> {
        let left =
            (PATIENCE + Duration::from_secs(self.bytes / MIN_RATE)).saturating_sub(self.waited);
        let start = Instant::now();
        let out = tokio::time::timeout(IDLE.min(left), f).await.ok();
        self.waited += start.elapsed();
        out
    }
    pub fn moved(&mut self, bytes: usize) {
        self.bytes += bytes as u64;
    }
}

/// The output of a git process (stdout piped) as a response body. The process ends with the client:
/// it is killed when the client goes away or stalls, in which case the body ends with an error;
/// with `finish` (pushes) it is left to finish its work instead. `hold` (permits) is dropped when
/// the process has ended.
pub fn stream_output(
    mut child: Child,
    finish: bool,
    hold: impl Send + 'static,
) -> impl Stream<Item = std::io::Result<Bytes>> + Send + 'static {
    let stdout = child.stdout.take().expect("stdout piped");
    let mut out = ReaderStream::with_capacity(stdout, 64 * 1024);
    let (tx, mut rx) = tokio::sync::mpsc::channel(2);
    let stalled = Arc::new(AtomicBool::new(false));
    let cut = stalled.clone();
    tokio::spawn(async move {
        let mut pace = Pace::default();
        let mut gone = false;
        loop {
            let chunk = tokio::select! {
                c = out.next() => c,
                _ = tx.closed(), if !gone && !finish => None,
            };
            let Some(chunk) = chunk else { break };
            if gone {
                continue;
            }
            let n = chunk.as_ref().map_or(0, Bytes::len);
            match pace.wait(tx.send(chunk)).await {
                Some(Ok(())) => pace.moved(n),
                sent => {
                    cut.store(sent.is_none(), Ordering::SeqCst);
                    gone = true;
                    if !finish {
                        break;
                    }
                }
            }
        }
        if !finish && (gone || tx.is_closed()) {
            let _ = child.start_kill();
        }
        drop(tx);
        // Git may still work after its output (post-receive hooks); hard cap at 1 h.
        if tokio::time::timeout(Duration::from_secs(3600), child.wait())
            .await
            .is_err()
        {
            let _ = child.kill().await;
        }
        drop(hold);
    });
    futures_util::stream::poll_fn(move |cx| match rx.poll_recv(cx) {
        Poll::Ready(None) if stalled.swap(false, Ordering::SeqCst) => {
            Poll::Ready(Some(Err(std::io::ErrorKind::TimedOut.into())))
        }
        r => r,
    })
}

/// A `git` command with a scrubbed environment and gitrs' global settings.
pub fn command(app: &App, git_dir: Option<&Path>) -> Command {
    let mut c = Command::new("git");
    c.env_clear()
        .env(
            "PATH",
            std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".into()),
        )
        .env("HOME", &app.cfg.data_dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .arg("-c")
        .arg("pack.threads=1")
        .arg("-c")
        .arg("pack.windowMemory=32m")
        .arg("-c")
        .arg("core.packedGitLimit=64m")
        .arg("-c")
        .arg("core.bigFileThreshold=8m")
        .arg("-c")
        .arg(format!("core.hooksPath={}", app.cfg.hooks_dir().display()))
        .arg("-c")
        .arg(format!("receive.maxInputSize={}", app.cfg.max_push_size))
        .arg("-c")
        .arg("uploadpack.allowFilter=true")
        .arg("-c")
        .arg("uploadpack.allowAnySHA1InWant=false")
        .arg("-c")
        .arg("core.quotePath=false")
        .kill_on_drop(true)
        .stdin(Stdio::null());
    if let Some(d) = git_dir {
        c.env("GIT_DIR", d);
    }
    c
}

pub struct GitOutput {
    pub status: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl GitOutput {
    pub fn ok(&self) -> bool {
        self.status == 0
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).trim_end().to_string()
    }
}

/// Runs git to completion (bounded output is expected), with a timeout.
pub async fn run(
    app: &App,
    git_dir: &Path,
    args: &[&str],
    stdin: Option<&[u8]>,
    env: &[(&str, String)],
) -> ApiResult<GitOutput> {
    run_inner(app, git_dir, args, stdin, env, 300).await
}

/// `run` with a longer time limit (mirrors).
pub async fn run_timeout(
    app: &App,
    git_dir: &Path,
    args: &[&str],
    env: &[(&str, String)],
    secs: u64,
) -> ApiResult<GitOutput> {
    run_inner(app, git_dir, args, None, env, secs).await
}

async fn run_inner(
    app: &App,
    git_dir: &Path,
    args: &[&str],
    stdin: Option<&[u8]>,
    env: &[(&str, String)],
    secs: u64,
) -> ApiResult<GitOutput> {
    let _p = permit(app).await?;
    let mut c = command(app, Some(git_dir));
    c.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in env {
        c.env(k, v);
    }
    if stdin.is_some() {
        c.stdin(Stdio::piped());
    }
    let mut child = c
        .spawn()
        .map_err(|e| ApiError::internal(format!("spawning git: {e}")))?;
    if let Some(data) = stdin {
        let mut si = child.stdin.take().expect("stdin piped");
        let data = data.to_vec();
        tokio::spawn(async move {
            let _ = si.write_all(&data).await;
        });
    }
    let out = tokio::time::timeout(Duration::from_secs(secs), child.wait_with_output())
        .await
        .map_err(|_| ApiError::internal(format!("git {} timed out", args.first().unwrap_or(&""))))?
        .map_err(ApiError::internal)?;
    Ok(GitOutput {
        status: out.status.code().unwrap_or(-1),
        stdout: out.stdout,
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
    })
}

/// Runs git and fails on non-zero exit.
pub async fn run_ok(
    app: &App,
    git_dir: &Path,
    args: &[&str],
    stdin: Option<&[u8]>,
    env: &[(&str, String)],
) -> ApiResult<GitOutput> {
    let out = run(app, git_dir, args, stdin, env).await?;
    if !out.ok() {
        return Err(ApiError::internal(format!(
            "git {:?} failed: {}",
            args,
            out.stderr.trim()
        )));
    }
    Ok(out)
}

/// Identity env for commits the server writes (merges, tags, README init).
pub fn identity_env(name: &str, email: &str) -> Vec<(&'static str, String)> {
    vec![
        ("GIT_AUTHOR_NAME", name.to_string()),
        ("GIT_AUTHOR_EMAIL", email.to_string()),
        ("GIT_COMMITTER_NAME", name.to_string()),
        ("GIT_COMMITTER_EMAIL", email.to_string()),
    ]
}

/// The address of the user's web commits (E2.1): the chosen confirmed email, the noreply
/// address (`commit_email_id = 0`), or by default the public email if confirmed, else the noreply
/// address.
pub async fn user_email(app: &App, u: &crate::models::User) -> String {
    let noreply = format!("{}@users.noreply.{}", u.username, app.cfg.host);
    if u.commit_email_id == Some(0) {
        return noreply;
    }
    sqlx::query_scalar(
        "SELECT email FROM user_emails WHERE user_id = ?1 AND confirmed_at IS NOT NULL AND CASE WHEN ?2 IS NULL THEN email = ?3 ELSE id = ?2 END",
    )
    .bind(u.id)
    .bind(u.commit_email_id)
    .bind(&u.public_email)
    .fetch_optional(&app.db)
    .await
    .ok()
    .flatten()
    .unwrap_or(noreply)
}

/// `git update-ref`, optionally with an expected old value (atomic compare-and-swap;
/// `Some(ZERO_SHA)` means "must not exist").
pub async fn update_ref(
    app: &App,
    git_dir: &Path,
    refname: &str,
    new: &str,
    old: Option<&str>,
) -> ApiResult<bool> {
    let mut args = vec!["update-ref"];
    if new == ZERO_SHA {
        args.extend(["-d", refname]);
    } else {
        args.extend([refname, new]);
    }
    if let Some(o) = old {
        args.push(o);
    }
    Ok(run(app, git_dir, &args, None, &[]).await?.ok())
}

pub async fn init_bare(app: &App, git_dir: &Path, default_branch: &str) -> ApiResult<()> {
    let _p = permit(app).await?;
    let out = command(app, None)
        .args([
            "init",
            "--bare",
            "--quiet",
            &format!("--initial-branch={default_branch}"),
        ])
        .arg(git_dir)
        .output()
        .await
        .map_err(ApiError::internal)?;
    if !out.status.success() {
        return Err(ApiError::internal(format!(
            "git init failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    // Repository-local settings that must hold whatever the client does.
    for (k, v) in [
        ("receive.fsckObjects", "true"),
        ("receive.denyDeleteCurrent", "false"),
        ("core.logAllRefUpdates", "false"),
        ("receive.autogc", "false"),
        ("maintenance.auto", "false"),
    ] {
        run_ok(app, git_dir, &["config", k, v], None, &[]).await?;
    }
    Ok(())
}
