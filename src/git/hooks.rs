//! Global git hooks (`core.hooksPath`) that call `gitrs hook <name>`, which talks to the
//! server over a Unix socket. Each receive-pack gets a one-time token binding the hook
//! call to the authenticated pusher.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

use crate::git::cmd::ZERO_SHA;
use crate::state::{App, AppState, TtlMap};

#[derive(Clone)]
pub struct PushCtx {
    pub project_id: i64,
    pub user_id: i64,
    /// The personal access token of the push.
    pub token_id: Option<i64>,
    /// A push to the project's wiki repository: no protected branches, no project events.
    pub wiki: bool,
}

static PUSHES: Mutex<Option<TtlMap<String, PushCtx>>> = Mutex::new(None);

fn pushes<R>(f: impl FnOnce(&TtlMap<String, PushCtx>) -> R) -> R {
    let mut g = PUSHES.lock().unwrap();
    f(g.get_or_insert_with(TtlMap::default))
}

/// The token of a push in progress, forgotten when its git process has ended.
pub struct PushToken(pub String);

impl Drop for PushToken {
    fn drop(&mut self) {
        forget(&self.0);
    }
}

pub fn register_push(ctx: PushCtx) -> PushToken {
    let token = crate::crypto::b64url(&crate::crypto::random_bytes::<24>());
    pushes(|m| m.insert(token.clone(), ctx, Duration::from_secs(3600)));
    PushToken(token)
}

pub fn lookup(token: &str) -> Option<PushCtx> {
    pushes(|m| {
        let v = m.take(&token.to_string());
        if let Some(v) = &v {
            // Keep it for the post-receive call of the same push.
            m.insert(token.to_string(), v.clone(), Duration::from_secs(3600));
        }
        v
    })
}

fn forget(token: &str) {
    pushes(|m| {
        m.take(&token.to_string());
    });
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefUpdate {
    pub old: String,
    pub new: String,
    #[serde(rename = "ref")]
    pub refname: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Serialize, Deserialize)]
struct HookRequest {
    hook: String,
    token: String,
    updates: Vec<RefUpdate>,
}

#[derive(Serialize, Deserialize)]
struct HookResponse {
    ok: bool,
    message: String,
}

pub fn install(app: &App) -> Result<(), String> {
    let dir = app.cfg.hooks_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.to_string_lossy().replace('\'', "'\\''");
    for name in ["pre-receive", "post-receive"] {
        let path = dir.join(name);
        let script = format!("#!/bin/sh\nexec '{exe}' hook {name}\n");
        if std::fs::read_to_string(&path).ok().as_deref() != Some(script.as_str()) {
            std::fs::write(&path, script)
                .map_err(|e| format!("writing {}: {e}", path.display()))?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Client side, run by git as `gitrs hook <name>`: reads ref updates on stdin, asks the server.
pub fn run_hook(name: &str) -> i32 {
    let (Ok(token), Ok(sock)) = (
        std::env::var("GITRS_HOOK_TOKEN"),
        std::env::var("GITRS_SOCKET"),
    ) else {
        eprintln!("gitrs: pushes are only accepted through the gitrs server");
        return 1;
    };
    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        return 1;
    }
    let mut updates = vec![];
    for line in input.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() != 3 {
            continue;
        }
        let (old, new, r) = (parts[0], parts[1], parts[2]);
        // Force push = the old tip is not an ancestor of the new one. Checked here because the
        // pushed objects are still in the quarantine directory only this process can see.
        let force = name == "pre-receive"
            && old != ZERO_SHA
            && new != ZERO_SHA
            && r.starts_with("refs/heads/")
            && !std::process::Command::new("git")
                .args(["merge-base", "--is-ancestor", old, new])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
        updates.push(RefUpdate {
            old: old.into(),
            new: new.into(),
            refname: r.into(),
            force,
        });
    }
    let req = HookRequest {
        hook: name.into(),
        token,
        updates,
    };
    let resp = (|| -> std::io::Result<HookResponse> {
        let mut s = std::os::unix::net::UnixStream::connect(&sock)?;
        s.set_read_timeout(Some(Duration::from_secs(120)))?;
        let mut line = serde_json::to_vec(&req)?;
        line.push(b'\n');
        s.write_all(&line)?;
        let mut out = String::new();
        BufReader::new(s).read_line(&mut out)?;
        serde_json::from_str(&out).map_err(std::io::Error::other)
    })();
    match resp {
        Ok(r) => {
            if !r.message.is_empty() {
                eprintln!("{}", r.message);
            }
            if r.ok { 0 } else { 1 }
        }
        Err(e) => {
            eprintln!("gitrs: internal error contacting the server: {e}");
            1
        }
    }
}

/// Server side: accept hook connections on the Unix socket.
pub async fn serve(app: AppState) -> Result<(), String> {
    let path = app.cfg.socket.clone();
    if let Some(dir) = app.cfg.socket_dir() {
        use std::os::unix::fs::DirBuilderExt;
        // Fails if it exists: it must be ours alone.
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(dir)
            .map_err(|e| format!("creating {}: {e}", dir.display()))?;
    }
    let _ = std::fs::remove_file(&path);
    let listener = tokio::net::UnixListener::bind(&path)
        .map_err(|e| format!("binding {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| e.to_string())?;
    }
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                continue;
            };
            let app = app.clone();
            tokio::spawn(async move {
                let (r, mut w) = stream.into_split();
                let mut lines = tokio::io::BufReader::new(r).lines();
                let Ok(Some(line)) = lines.next_line().await else {
                    return;
                };
                let resp = match serde_json::from_str::<HookRequest>(&line) {
                    Ok(req) => handle(&app, req).await,
                    Err(_) => HookResponse {
                        ok: false,
                        message: "invalid hook request".into(),
                    },
                };
                let mut out = serde_json::to_vec(&resp).unwrap_or_default();
                out.push(b'\n');
                let _ = w.write_all(&out).await;
            });
        }
    });
    Ok(())
}

async fn handle(app: &AppState, req: HookRequest) -> HookResponse {
    let Some(ctx) = lookup(&req.token) else {
        return HookResponse {
            ok: false,
            message: "gitrs: unknown push session".into(),
        };
    };
    match req.hook.as_str() {
        "post-receive" if ctx.wiki => {
            forget(&req.token);
            HookResponse {
                ok: true,
                message: String::new(),
            }
        }
        "pre-receive" => match pre_receive(app, &ctx, &req.updates).await {
            Ok(()) => HookResponse {
                ok: true,
                message: String::new(),
            },
            Err(msg) => {
                forget(&req.token);
                HookResponse {
                    ok: false,
                    message: format!("GitLab: {msg}"),
                }
            }
        },
        "post-receive" => {
            forget(&req.token);
            let app = app.clone();
            let updates = req.updates.clone();
            let msg = crate::events::post_receive_message(&app, ctx.project_id, &updates).await;
            tokio::spawn(async move {
                if let Err(e) = crate::events::on_push(
                    &app,
                    ctx.project_id,
                    Some(ctx.user_id).filter(|i| *i > 0),
                    updates,
                )
                .await
                {
                    tracing::error!(error = ?e.body, "post-receive processing failed");
                }
            });
            HookResponse {
                ok: true,
                message: msg,
            }
        }
        _ => HookResponse {
            ok: false,
            message: "unknown hook".into(),
        },
    }
}

#[derive(sqlx::FromRow, Clone)]
pub struct ProtectedBranch {
    pub id: i64,
    pub name: String,
    pub push_access_level: i64,
    pub merge_access_level: i64,
    pub allow_force_push: bool,
    pub code_owner_approval_required: bool,
}

pub async fn protected_branches(
    app: &App,
    project_id: i64,
) -> Result<Vec<ProtectedBranch>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, push_access_level, merge_access_level, allow_force_push, code_owner_approval_required FROM protected_branches WHERE project_id = ?")
        .bind(project_id)
        .fetch_all(&app.db)
        .await
}

/// The protection rule matching a branch (exact names win over wildcards).
pub fn matching_rule<'a>(
    rules: &'a [ProtectedBranch],
    branch: &str,
) -> Option<&'a ProtectedBranch> {
    rules.iter().find(|r| r.name == branch).or_else(|| {
        rules.iter().find(|r| {
            r.name.contains('*')
                && glob::Pattern::new(&r.name).is_ok_and(|p| {
                    p.matches_with(
                        branch,
                        glob::MatchOptions {
                            require_literal_separator: false,
                            ..Default::default()
                        },
                    )
                })
        })
    })
}

/// The pusher's access now: the request may have started long before, and the user may have been
/// blocked or removed, or the token revoked, while it was being sent.
async fn current_access(app: &App, ctx: &PushCtx) -> Result<i64, String> {
    let e = |e: crate::error::ApiError| format!("{:?}", e.body);
    let user = crate::auth::user_by_id(app, ctx.user_id).await.map_err(e)?;
    let Some(user) = user.filter(|u| u.active()) else {
        return Ok(0);
    };
    if let Some(id) = ctx.token_id {
        let valid: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM personal_access_tokens WHERE id = ? AND revoked = 0 AND (expires_at IS NULL OR expires_at > date('now'))",
        )
        .bind(id)
        .fetch_optional(&app.db)
        .await
        .map_err(|e| e.to_string())?;
        if valid.is_none() {
            return Ok(0);
        }
    }
    if user.is_admin {
        return Ok(crate::models::OWNER);
    }
    let Some(p) = crate::events::load_project(app, ctx.project_id)
        .await
        .map_err(e)?
    else {
        return Ok(0);
    };
    let level = crate::perm::member_level(app, &p, user.id)
        .await
        .map_err(e)?;
    Ok(level.unwrap_or(0))
}

pub async fn pre_receive(app: &App, ctx: &PushCtx, updates: &[RefUpdate]) -> Result<(), String> {
    let access = current_access(app, ctx).await?;
    if access < DEVELOPER {
        return Err("You are not allowed to push code to this project.".into());
    }
    // The wiki has no protected branches.
    if ctx.wiki {
        return Ok(());
    }
    let rules = protected_branches(app, ctx.project_id)
        .await
        .map_err(|e| e.to_string())?;
    let default_branch: Option<String> =
        sqlx::query_scalar("SELECT default_branch FROM projects WHERE id = ?")
            .bind(ctx.project_id)
            .fetch_optional(&app.db)
            .await
            .map_err(|e| e.to_string())?
            .flatten();
    for u in updates {
        // A branch called `refs/heads/main` reads like the full name of `main`.
        let short = u
            .refname
            .strip_prefix("refs/heads/")
            .or(u.refname.strip_prefix("refs/tags/"));
        if u.new != ZERO_SHA && short.is_some_and(|n| n.starts_with("refs/")) {
            return Err(format!("{} is not a valid name.", u.refname));
        }
        if let Some(branch) = u.refname.strip_prefix("refs/heads/") {
            let deleting = u.new == ZERO_SHA;
            if deleting && default_branch.as_deref() == Some(branch) {
                return Err("The default branch of a project cannot be deleted.".into());
            }
            if let Some(rule) = matching_rule(&rules, branch) {
                if deleting {
                    return Err(format!(
                        "You can only delete protected branches using the web interface. (branch {branch})"
                    ));
                }
                if u.force && !rule.allow_force_push {
                    return Err(format!(
                        "You are not allowed to force push code to a protected branch on this project. (branch {branch})"
                    ));
                }
                if rule.push_access_level == 0 || access < rule.push_access_level {
                    return Err(format!(
                        "You are not allowed to push code to protected branches on this project. (branch {branch})"
                    ));
                }
            }
        } else if !u.refname.starts_with("refs/tags/") {
            return Err(format!("You are not allowed to push to {}.", u.refname));
        }
    }
    Ok(())
}

use crate::models::DEVELOPER;
