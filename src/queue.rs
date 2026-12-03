//! Persistent background job queue (SQLite) with a single sequential executor,
//! plus periodic housekeeping.

use std::time::Duration;

use serde_json::Value;

use crate::db;
use crate::error::ApiResult;
use crate::state::{App, AppState};

pub async fn enqueue(app: &App, kind: &str, payload: Value, delay_secs: i64) -> ApiResult<()> {
    sqlx::query("INSERT INTO background_jobs (kind, payload, run_at, created_at) VALUES (?,?,?,?)")
        .bind(kind)
        .bind(payload.to_string())
        .bind(db::in_secs(delay_secs))
        .bind(db::now())
        .execute(&app.db)
        .await?;
    app.queue_wake.notify_one();
    Ok(())
}

/// Enqueues unless an identical job is already waiting (debounce).
pub async fn enqueue_unique(
    app: &App,
    kind: &str,
    payload: Value,
    delay_secs: i64,
) -> ApiResult<()> {
    let exists: Option<(i64,)> =
        sqlx::query_as("SELECT id FROM background_jobs WHERE kind = ? AND payload = ? LIMIT 1")
            .bind(kind)
            .bind(payload.to_string())
            .fetch_optional(&app.db)
            .await?;
    if exists.is_none() {
        enqueue(app, kind, payload, delay_secs).await?;
    }
    Ok(())
}

#[derive(sqlx::FromRow)]
struct Job {
    id: i64,
    kind: String,
    payload: String,
    attempts: i64,
}

/// Retry delays for failed jobs (seconds); after the last one the job is dropped.
const BACKOFF: &[i64] = &[60, 300, 1800];

pub fn start(app: AppState) {
    let worker = app.clone();
    tokio::spawn(async move {
        loop {
            match next(&worker).await {
                Ok(Some(job)) => run_one(&worker, job).await,
                Ok(None) => {
                    let _ =
                        tokio::time::timeout(Duration::from_secs(5), worker.queue_wake.notified())
                            .await;
                }
                Err(e) => {
                    tracing::error!(error = ?e.body, "queue poll failed");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    });
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(30));
        let mut n: u64 = 0;
        loop {
            tick.tick().await;
            n += 1;
            app.repos.sweep();
            app.ephemeral.opaque_login.sweep();
            app.ephemeral.webauthn.sweep();
            app.ephemeral.oidc.sweep();
            app.limiter.sweep();
            app.mcp_calls.sweep();
            if n.is_multiple_of(2)
                && let Err(e) = housekeeping(&app).await
            {
                tracing::error!(error = ?e.body, "housekeeping failed");
            }
        }
    });
}

async fn next(app: &App) -> ApiResult<Option<Job>> {
    Ok(sqlx::query_as("SELECT id, kind, payload, attempts FROM background_jobs WHERE run_at <= ? ORDER BY run_at, id LIMIT 1")
        .bind(db::now())
        .fetch_optional(&app.db)
        .await?)
}

async fn run_one(app: &App, job: Job) {
    let payload: Value = serde_json::from_str(&job.payload).unwrap_or(Value::Null);
    let res = match job.kind.as_str() {
        "webhook" => crate::webhooks::deliver(app, &payload, job.attempts + 1).await,
        "maintenance" => maintenance(app, &payload).await,
        "delete_project" => {
            crate::api::projects::purge(app, payload["project_id"].as_i64().unwrap_or(0))
                .await
                .map_err(|e| format!("{:?}", e.body))
        }
        other => Err(format!("unknown job kind {other}")),
    };
    let done = match res {
        Ok(()) => true,
        Err(e) => {
            let attempt = job.attempts as usize;
            if attempt < BACKOFF.len() {
                tracing::warn!(kind = %job.kind, error = %e, attempt = attempt + 1, "background job failed, will retry");
                let _ = sqlx::query("UPDATE background_jobs SET attempts = attempts + 1, last_error = ?, run_at = ? WHERE id = ?")
                    .bind(&e)
                    .bind(db::in_secs(BACKOFF[attempt]))
                    .bind(job.id)
                    .execute(&app.db)
                    .await;
                false
            } else {
                tracing::error!(kind = %job.kind, error = %e, "background job failed permanently");
                true
            }
        }
    };
    if done {
        let _ = sqlx::query("DELETE FROM background_jobs WHERE id = ?")
            .bind(job.id)
            .execute(&app.db)
            .await;
    }
}

async fn maintenance(app: &App, payload: &Value) -> Result<(), String> {
    let id = payload["project_id"].as_i64().ok_or("bad payload")?;
    let path = app.cfg.repo_path(id);
    if !path.exists() {
        return Ok(());
    }
    let out = crate::git::cmd::run(app, &path, &["maintenance", "run", "--auto"], None, &[])
        .await
        .map_err(|e| format!("{:?}", e.body))?;
    if !out.ok() {
        return Err(out.stderr);
    }
    app.repos.forget(&path);
    Ok(())
}

/// Periodic cleanups: sessions, links, signup leftovers, artifacts, stuck jobs, delivery history.
async fn housekeeping(app: &App) -> ApiResult<()> {
    let now = db::now();
    sqlx::query("DELETE FROM sessions WHERE expires_at < ?")
        .bind(&now)
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM enrollment_links WHERE expires_at < ? AND purpose != 'first_admin'")
        .bind(db::in_secs(-7 * 86400))
        .execute(&app.db)
        .await?;
    // Self sign-ups that never set a password.
    sqlx::query(
        "DELETE FROM users WHERE state = 'pending' AND created_at < ? AND id IN (SELECT user_id FROM enrollment_links WHERE purpose = 'signup') \
         AND NOT EXISTS (SELECT 1 FROM enrollment_links l WHERE l.user_id = users.id AND l.used_at IS NULL AND l.expires_at > ?)",
    )
    .bind(db::in_secs(-86400))
    .bind(&now)
    .execute(&app.db)
    .await?;
    sqlx::query("DELETE FROM webhook_deliveries WHERE created_at < ?")
        .bind(db::in_secs(-7 * 86400))
        .execute(&app.db)
        .await?;
    crate::ci::pipeline::expire_artifacts(app).await?;
    crate::ci::pipeline::fail_stuck_jobs(app).await?;
    crate::mcp::audit::expire(app).await?;
    Ok(())
}
