//! Running the `git` binary: clean environment, bounded concurrency, pack memory limits.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::OwnedSemaphorePermit;

use crate::error::{ApiError, ApiResult};
use crate::state::App;

pub const ZERO_SHA: &str = "0000000000000000000000000000000000000000";

pub async fn permit(app: &App) -> ApiResult<OwnedSemaphorePermit> {
    tokio::time::timeout(Duration::from_secs(60), app.git_sem.clone().acquire_owned())
        .await
        .map_err(|_| {
            ApiError::new(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "Too many git operations in progress",
            )
        })?
        .map_err(ApiError::internal)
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
/// address (`commit_email_id = 0`), or by default the public email, else the noreply address.
pub async fn user_email(app: &App, u: &crate::models::User) -> String {
    let noreply = format!("{}@users.noreply.{}", u.username, app.cfg.host);
    match u.commit_email_id {
        Some(0) => noreply,
        Some(id) => sqlx::query_scalar(
            "SELECT email FROM user_emails WHERE id = ? AND user_id = ? AND confirmed_at IS NOT NULL",
        )
        .bind(id)
        .bind(u.id)
        .fetch_optional(&app.db)
        .await
        .ok()
        .flatten()
        .unwrap_or(noreply),
        None => u.public_email.clone().unwrap_or(noreply),
    }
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
