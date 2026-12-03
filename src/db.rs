//! SQLite pool, migrations and small helpers.

use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

pub type Db = SqlitePool;

pub const POOL_SIZE: u32 = 4;

pub async fn open(path: &Path) -> Result<Db, String> {
    let opts = SqliteConnectOptions::from_str(&format!("sqlite://{}", path.display()))
        .map_err(|e| e.to_string())?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(10))
        // 8 MB page cache in total, split across the pool (cache_size is per connection).
        .pragma("cache_size", format!("-{}", 8 * 1024 / POOL_SIZE))
        .pragma("temp_store", "memory");
    let pool = SqlitePoolOptions::new()
        .max_connections(POOL_SIZE)
        .min_connections(1)
        .idle_timeout(Duration::from_secs(120))
        .connect_with(opts)
        .await
        .map_err(|e| format!("opening database: {e}"))?;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .map_err(|e| format!("migrating database: {e}"))?;
    Ok(pool)
}

pub fn fmt_time(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn now() -> String {
    fmt_time(Utc::now())
}

pub fn in_secs(secs: i64) -> String {
    fmt_time(Utc::now() + chrono::Duration::seconds(secs))
}

pub fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

pub fn today() -> String {
    Utc::now().format("%Y-%m-%d").to_string()
}

/// Seconds between two stored timestamps (None if either is missing).
pub fn secs_between(a: Option<&str>, b: Option<&str>) -> Option<f64> {
    let a = parse_time(a?)?;
    let b = parse_time(b?)?;
    Some((b - a).num_milliseconds() as f64 / 1000.0)
}

/// Escapes `%`, `_` and `\` for `LIKE ... ESCAPE '\'`.
pub fn like_pattern(s: &str) -> String {
    let mut out = String::from("%");
    for c in s.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// `VACUUM INTO` a consistent copy of the database.
pub async fn backup(db: &Db, target: &Path) -> Result<(), String> {
    sqlx::query("VACUUM INTO ?")
        .bind(target.to_string_lossy().to_string())
        .execute(db)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}
