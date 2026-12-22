//! Startup, routing and the non-serve CLI commands.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::routing::{any, get};
use tokio::sync::Semaphore;

use crate::config::Config;
use crate::state::{App, AppState};

pub(crate) async fn open_app(cfg: Config) -> Result<AppState, String> {
    for d in ["repos", "job-logs", "artifacts", "uploads", "tmp"] {
        std::fs::create_dir_all(cfg.data_dir.join(d))
            .map_err(|e| format!("creating {}/{d}: {e}", cfg.data_dir.display()))?;
    }
    let key = crate::crypto::MasterKey::load_or_create(&cfg.data_dir.join("master.key"))?;
    let db = crate::db::open(&cfg.data_dir.join("gitrs.db")).await?;
    crate::ci::pipeline::encrypt_variables(&db, &key).await?;
    let opaque = crate::auth::opaque::OpaqueServer::load(&db, &key).await?;
    let webauthn = crate::auth::webauthn::build(&cfg)?;
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .user_agent(format!("gitrs/{}", crate::REVISION))
        .build()
        .map_err(|e| e.to_string())?;
    let git_sem = Arc::new(Semaphore::new(cfg.max_git_processes));
    let scan_sem = Arc::new(Semaphore::new((cfg.max_git_processes / 2).max(1)));
    Ok(Arc::new(App {
        cfg,
        db,
        key,
        opaque,
        webauthn,
        oidc: Default::default(),
        ephemeral: Default::default(),
        limiter: Default::default(),
        git_sem,
        git_clients: Default::default(),
        scan_sem,
        repos: Default::default(),
        http,
        queue_wake: Default::default(),
        trace_lock: Default::default(),
        signature_epoch: Default::default(),
        mcp_calls: Default::default(),
    }))
}

/// Ensures there is a way to become administrator on a fresh instance.
async fn bootstrap_admin(app: &App) -> Result<(), String> {
    let admins: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE is_admin = 1 AND state = 'active'")
            .fetch_one(&app.db)
            .await
            .map_err(|e| e.to_string())?;
    if admins > 0 {
        return Ok(());
    }
    let root: Option<(i64, String)> =
        sqlx::query_as("SELECT id, state FROM users WHERE username = 'root'")
            .fetch_optional(&app.db)
            .await
            .map_err(|e| e.to_string())?;
    let id = match root {
        Some((id, _)) => id,
        None => {
            crate::auth::routes::insert_user(app, "root", "Administrator", true, "pending")
                .await
                .map_err(|e| format!("{:?}", e.body))?
                .id
        }
    };
    let valid: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM enrollment_links WHERE user_id = ? AND used_at IS NULL AND expires_at > ?")
        .bind(id)
        .bind(crate::db::now())
        .fetch_one(&app.db)
        .await
        .map_err(|e| e.to_string())?;
    if valid == 0 {
        let token = crate::auth::routes::new_enrollment_link(app, id, "first_admin")
            .await
            .map_err(|e| format!("{:?}", e.body))?;
        let url = crate::auth::routes::enroll_url(app, &token);
        tracing::warn!(url = %url, "no administrator yet: open this one-time link (valid 24 hours) to set the password of user 'root'");
        eprintln!(
            "\n  gitrs: set the administrator ('root') password here (valid 24 h):\n  {url}\n"
        );
    }
    Ok(())
}

pub fn router(app: AppState) -> Router {
    let inner = Router::new()
        .route("/-/health", get(|| async { "OK" }))
        .merge(crate::auth::routes::router())
        .merge(crate::avatars::router())
        .merge(crate::internal::router())
        .merge(crate::git::http::router())
        .merge(crate::git::lfs::router())
        .merge(crate::registry::router())
        .merge(crate::ci::runner::router())
        .merge(crate::api::router())
        .merge(crate::mcp::router())
        .route("/api/v4/{*rest}", any(crate::api::not_found))
        .fallback(crate::web::fallback)
        .layer(axum::middleware::from_fn(crate::web::security_headers))
        .with_state(app);
    // Git paths of projects in subgroups are rewritten before routing (E6.1).
    Router::new().fallback_service(
        tower::ServiceBuilder::new()
            .map_request(crate::git::http::nested_path)
            .service(inner),
    )
}

pub async fn serve(cfg: Config) -> Result<(), String> {
    let listen = cfg.listen;
    let app = open_app(cfg).await?;
    crate::git::hooks::install(&app)?;
    crate::git::hooks::serve(app.clone()).await?;
    bootstrap_admin(&app).await?;
    crate::queue::start(app.clone());
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .map_err(|e| format!("binding {listen}: {e}"))?;
    tracing::info!(listen = %listen, external_url = %app.cfg.external_url, version = crate::VERSION, "gitrs started");
    let db = app.db.clone();
    let socket = app.cfg.socket.clone();
    let fallback = app.cfg.socket_dir().map(std::path::Path::to_path_buf);
    axum::serve(
        listener,
        router(app).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown())
    .await
    .map_err(|e| e.to_string())?;
    db.close().await;
    let _ = std::fs::remove_file(&socket);
    if let Some(dir) = fallback {
        let _ = std::fs::remove_dir(dir);
    }
    Ok(())
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
    tracing::info!("shutting down");
}

pub async fn reset_link(cfg: Config, username: &str) -> Result<(), String> {
    let app = open_app(cfg).await?;
    let user = crate::auth::user_by_username(&app, username)
        .await
        .map_err(|e| format!("{:?}", e.body))?
        .ok_or(format!("no user named {username}"))?;
    let purpose = if user.state == "pending" {
        "invite"
    } else {
        "reset"
    };
    let token = crate::auth::routes::new_enrollment_link(&app, user.id, purpose)
        .await
        .map_err(|e| format!("{:?}", e.body))?;
    println!("{}", crate::auth::routes::enroll_url(&app, &token));
    Ok(())
}

pub async fn backup(cfg: Config, dir: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let target = dir.join(format!(
        "gitrs-{}.db",
        chrono::Utc::now().format("%Y%m%dT%H%M%SZ")
    ));
    let db = crate::db::open(&cfg.data_dir.join("gitrs.db")).await?;
    crate::db::backup(&db, &target).await?;
    println!("{}", target.display());
    Ok(())
}
