//! gitrs: self-hosted GitLab-style git provider for personal use.
#![recursion_limit = "512"]

mod api;
mod auth;
mod avatars;
mod ci;
mod config;
mod crypto;
mod db;
mod entities;
mod error;
mod events;
mod git;
mod internal;
mod markdown;
mod mcp;
mod models;
mod params;
mod perm;
mod queue;
mod registry;
mod server;
mod state;
mod web;
mod webhooks;

use clap::{Parser, Subcommand};

pub const VERSION: &str = "19.6.0-gitrs";
pub const REVISION: &str = env!("CARGO_PKG_VERSION");

#[derive(Parser)]
#[command(
    name = "gitrs",
    version,
    about = "Self-hosted git provider compatible with the GitLab API"
)]
struct Cli {
    /// Path of the TOML configuration file (default: $GITRS_CONFIG, else environment only).
    #[arg(long, global = true)]
    config: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the server.
    Serve,
    /// Administrative tasks.
    Admin {
        #[command(subcommand)]
        cmd: AdminCmd,
    },
    /// Write a consistent copy of the database into <dir> (the rest of the data dir can be copied live).
    Backup { dir: std::path::PathBuf },
    /// Git hook entry point (internal use).
    #[command(hide = true)]
    Hook { name: String },
}

#[derive(Subcommand)]
enum AdminCmd {
    /// Print a one-time credential registration link for <user> (password reset).
    ResetLink { username: String },
}

fn main() {
    let cli = Cli::parse();
    if let Cmd::Hook { name } = &cli.cmd {
        std::process::exit(git::hooks::run_hook(name));
    }
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,sqlx=warn".into()),
        )
        .init();
    let cfg = match config::Config::load(cli.config.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("configuration error: {e}");
            std::process::exit(2);
        }
    };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(cfg.workers)
        .max_blocking_threads(16)
        .thread_stack_size(1 << 20)
        .enable_all()
        .build()
        .expect("tokio runtime");
    let res = rt.block_on(async move {
        match cli.cmd {
            Cmd::Serve => server::serve(cfg).await,
            Cmd::Admin {
                cmd: AdminCmd::ResetLink { username },
            } => server::reset_link(cfg, &username).await,
            Cmd::Backup { dir } => server::backup(cfg, &dir).await,
            Cmd::Hook { .. } => unreachable!(),
        }
    });
    if let Err(e) = res {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
