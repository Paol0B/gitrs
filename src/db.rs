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
    // Durations may come from users: at most a century either way.
    const MAX: i64 = 100 * 366 * 86_400;
    fmt_time(Utc::now() + chrono::Duration::seconds(secs.clamp(-MAX, MAX)))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A database as version 13 left it, with rows that name others which are gone.
    const OLD: &str = "
        INSERT INTO users (id, username, name, webauthn_uuid, created_at, updated_at) VALUES (1, 'alice', 'a', 'u', '1', '1');
        INSERT INTO namespaces (id, kind, path, name, full_path, traversal, user_id, created_at, updated_at)
            VALUES (1, 'user', 'alice', 'a', 'alice', '/1/', 1, '1', '1');
        INSERT INTO projects (id, namespace_id, path, name, visibility, created_at, updated_at, last_activity_at)
            VALUES (1, 1, 'p1', 'p', 'public', '1', '1', '1'), (2, 1, 'later', 'p', 'private', '3', '3', '3'), (3, 1, 'fork', 'p', 'private', '1', '1', '1');
        INSERT INTO webhooks (id, project_id, url, token_enc, created_at) VALUES (4, 1, 'https://x', x'0102', '1');
        INSERT INTO background_jobs (kind, payload, run_at, created_at) VALUES
            ('webhook', '{\"hook_id\":7,\"event\":\"Pipeline Hook\",\"body\":{\"object_kind\":\"pipeline\",\"project\":{\"id\":1},\"object_attributes\":{\"variables\":[{\"key\":\"K\",\"value\":\"clear\"}]}}}', '1', '1'),
            ('bridge', '{\"job_id\":8}', '1', '1');
        INSERT INTO pipelines (id, project_id, iid, ref, sha, source, status, created_at, updated_at, schedule_id)
            VALUES (5, 1, 1, 'main', 'a', 'push', 'success', '1', '1', 9);
        INSERT INTO jobs (id, project_id, pipeline_id, name, stage, stage_idx, status, when_, definition, timeout, created_at, updated_at, downstream_pipeline_id)
            VALUES (4, 1, 5, 'j', 's', 0, 'success', 'on_success', '{}', 1, '1', '1', 12);
        INSERT INTO pipeline_variables (pipeline_id, key, value) VALUES (5, 'K', 'old-variable-value');
        INSERT INTO merge_requests (id, project_id, iid, author_id, title, source_branch, target_branch, created_at, updated_at, source_project_id)
            VALUES (3, 1, 1, 1, 'gone', 'a', 'b', '2', '2', 2), (4, 1, 2, 1, 'live', 'a', 'b', '2', '2', 3), (6, 1, 3, 1, 'own', 'a', 'b', '2', '2', NULL);
        INSERT INTO runners (id, token_hash, created_at, runner_type) VALUES (1, x'00', '1', 'project_type');
        INSERT INTO runner_projects (runner_id, project_id, created_at) VALUES (1, 2, '2'), (1, 1, '1');
        INSERT INTO discussions (id, project_id, noteable_type, noteable_id, created_at) VALUES ('d', 1, 'Issue', 1, '1');
        INSERT INTO notes (id, project_id, discussion_id, noteable_type, noteable_id, author_id, body, system, created_at, updated_at) VALUES
            (1, 1, 'd', 'Issue', 1, 1, 'marked this issue as related to alice/later#4', 1, '1', '1'),
            (2, 1, 'd', 'Issue', 1, 1, 'see alice/later#4', 0, '1', '1');
    ";

    #[tokio::test]
    async fn an_upgrade_leaves_no_id_to_be_reused() {
        let dir =
            std::env::temp_dir().join(format!("gitrs-db-{}", crate::crypto::random_alnum(12)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("gitrs.db");
        let old = SqlitePool::connect(&format!("sqlite://{}?mode=rwc", path.display()))
            .await
            .unwrap();
        let mut m = sqlx::migrate!("./migrations");
        m.migrations = m
            .migrations
            .iter()
            .filter(|x| x.version <= 13)
            .cloned()
            .collect::<Vec<_>>()
            .into();
        m.run(&old).await.unwrap();
        sqlx::raw_sql(OLD).execute(&old).await.unwrap();
        old.close().await;

        let db = open(&path).await.unwrap();
        let broken: Vec<(String,)> =
            sqlx::query_as("SELECT \"table\" FROM pragma_foreign_key_check")
                .fetch_all(&db)
                .await
                .unwrap();
        assert!(broken.is_empty(), "{broken:?}");
        let text = async |q: &'static str| -> String {
            sqlx::query_scalar::<_, Option<String>>(q)
                .fetch_one(&db)
                .await
                .unwrap()
                .unwrap_or_default()
        };
        assert_eq!(
            text("SELECT group_concat(name || ' ' || seq, ',' ORDER BY name) FROM sqlite_sequence WHERE name NOT IN ('users', 'namespaces')").await,
            "jobs 8,merge_requests 6,pipeline_schedules 9,pipelines 12,projects 3,remote_mirrors 0,webhooks 7"
        );
        // Rows keep what they had.
        assert_eq!(
            text("SELECT id || url || hex(token_enc) FROM webhooks").await,
            "4https://x0102"
        );
        // A merge request keeps its fork, not a project that came later.
        assert_eq!(
            text("SELECT group_concat(COALESCE(source_project_id, 'own'), ',' ORDER BY id) FROM merge_requests").await,
            "0,3,own"
        );
        assert_eq!(
            text("SELECT COALESCE(schedule_id, 'none') FROM pipelines").await,
            "none"
        );
        assert_eq!(
            text("SELECT COALESCE(downstream_pipeline_id, 'none') FROM jobs").await,
            "none"
        );
        assert_eq!(
            text("SELECT group_concat(project_id || ' via ' || via_project_id, ',' ORDER BY project_id) FROM runner_projects").await,
            "1 via 1,2 via 1"
        );
        assert_eq!(
            text("SELECT group_concat(body, '|' ORDER BY id) FROM notes").await,
            "marked this issue as related to an issue in another project|see alice/later#4"
        );
        let job = text("SELECT payload FROM background_jobs WHERE kind = 'webhook'").await;
        assert!(
            job.contains(r#""project_id":1"#) && !job.contains("clear"),
            "{job}"
        );
        // The application encrypts what SQL cannot.
        let key = crate::crypto::MasterKey::for_tests();
        crate::ci::pipeline::encrypt_variables(&db, &key)
            .await
            .unwrap();
        let (clear, enc): (Option<String>, Vec<u8>) =
            sqlx::query_as("SELECT value, value_enc FROM pipeline_variables")
                .fetch_one(&db)
                .await
                .unwrap();
        assert_eq!(
            (clear, key.decrypt_str(&enc)),
            (None, Some("old-variable-value".into()))
        );
        // Nor do the files keep it in unused pages.
        for f in ["gitrs.db", "gitrs.db-wal"] {
            let bytes = std::fs::read(dir.join(f)).unwrap_or_default();
            assert!(
                !bytes.windows(18).any(|w| w == b"old-variable-value"),
                "{f}"
            );
        }
        db.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
