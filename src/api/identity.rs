//! Identity (SPEC-EVOLUTIVA §7): commit emails, SSH and GPG signing keys, commit signatures,
//! user status.

use std::sync::atomic::Ordering;

use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::{created, no_content};
use crate::auth::Auth;
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::models::User;
use crate::params::Params;
use crate::perm;
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v4/user/emails", get(list_emails).post(add_email))
        .route(
            "/api/v4/user/emails/{id}",
            get(get_email).delete(delete_email),
        )
        .route("/-/admin/users/{id}/emails", get(admin_emails))
        .route(
            "/-/admin/users/{id}/emails/{email_id}/confirm",
            post(admin_confirm),
        )
        .route("/api/v4/user/keys", get(my_ssh_keys).post(add_ssh_key))
        .route(
            "/api/v4/user/keys/{id}",
            get(get_ssh_key).delete(delete_ssh_key),
        )
        .route("/api/v4/users/{id}/keys", get(user_ssh_keys))
        .route("/api/v4/user/gpg_keys", get(my_gpg_keys).post(add_gpg_key))
        .route(
            "/api/v4/user/gpg_keys/{id}",
            get(get_gpg_key).delete(delete_gpg_key),
        )
        .route("/api/v4/users/{id}/gpg_keys", get(user_gpg_keys))
        .route(
            "/api/v4/user/status",
            get(my_status).put(set_status).patch(set_status),
        )
        .route("/api/v4/users/{id}/status", get(user_status))
        .route("/-/users/{id}/member_projects", get(member_projects))
        .route(
            "/api/v4/projects/{id}/repository/commits/{sha}/signature",
            get(signature),
        )
        .route("/-/projects/{id}/commit_signatures", get(signatures))
}

/// Verification results depend on keys and emails: any change drops the whole cache. The epoch tells
/// a verification already running not to store what it read before the change.
pub async fn drop_signature_cache(app: &App) -> ApiResult<()> {
    app.signature_epoch.fetch_add(1, Ordering::SeqCst);
    sqlx::query("DELETE FROM commit_signatures")
        .execute(&app.db)
        .await?;
    Ok(())
}

// ---- Emails (E2.1) ----

#[derive(sqlx::FromRow)]
struct EmailRow {
    id: i64,
    email: String,
    confirmed_at: Option<String>,
}

fn email_json(e: &EmailRow) -> Value {
    json!({"id": e.id, "email": e.email, "confirmed_at": e.confirmed_at})
}

async fn emails_of(app: &App, uid: i64) -> ApiResult<Vec<EmailRow>> {
    Ok(sqlx::query_as(
        "SELECT id, email, confirmed_at FROM user_emails WHERE user_id = ? ORDER BY id",
    )
    .bind(uid)
    .fetch_all(&app.db)
    .await?)
}

async fn list_emails(State(app): State<AppState>, auth: Auth) -> ApiResult<Json<Value>> {
    let u = auth.user()?;
    Ok(Json(Value::Array(
        emails_of(&app, u.id)
            .await?
            .iter()
            .map(email_json)
            .collect(),
    )))
}

async fn get_email(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let u = auth.user()?;
    let e = emails_of(&app, u.id)
        .await?
        .into_iter()
        .find(|e| e.id == id)
        .ok_or_else(|| ApiError::not_found("Email"))?;
    Ok(Json(email_json(&e)))
}

/// Once a user confirmed an address, nobody else can still claim it.
async fn drop_rival_claims(app: &App, uid: i64) -> ApiResult<()> {
    sqlx::query(
        "DELETE FROM user_emails WHERE user_id != ?1 AND confirmed_at IS NULL \
         AND email IN (SELECT email FROM user_emails WHERE user_id = ?1 AND confirmed_at IS NOT NULL)",
    )
    .bind(uid)
    .execute(&app.db)
    .await?;
    Ok(())
}

/// Confirms the user's emails that match a verified email claim of one of their OIDC identities,
/// unless another user already confirmed them.
pub async fn confirm_from_oidc(app: &App, uid: i64) -> ApiResult<()> {
    let n = sqlx::query(
        "UPDATE OR IGNORE user_emails SET confirmed_at = ?2 WHERE user_id = ?1 AND confirmed_at IS NULL \
         AND email IN (SELECT email FROM oidc_identities WHERE user_id = ?1 AND email IS NOT NULL) \
         AND lower(substr(email, -length(?3))) != ?3",
    )
    .bind(uid)
    .bind(db::now())
    .bind(entities::noreply_suffix(app))
    .execute(&app.db)
    .await?;
    if n.rows_affected() > 0 {
        drop_rival_claims(app, uid).await?;
        drop_signature_cache(app).await?;
    }
    Ok(())
}

async fn add_email(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    let u = auth.user()?;
    let email = p.req("email")?.trim().to_string();
    if !email.contains('@') || email.len() > 255 || email.chars().any(char::is_whitespace) {
        return Err(ApiError::validation("email", "is invalid"));
    }
    if entities::is_noreply(&app, &email) {
        return Err(ApiError::validation("email", "is reserved"));
    }
    let confirmed = app.cfg.auto_confirm_emails.then(db::now);
    // Only a confirmed address is taken: anyone may claim one, whoever confirms it has it. Adding an
    // unconfirmed address again confirms it where addresses need no confirmation.
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO user_emails (user_id, email, confirmed_at, created_at) SELECT ?1, ?2, ?3, ?4 \
         WHERE NOT EXISTS (SELECT 1 FROM user_emails WHERE email = ?2 AND confirmed_at IS NOT NULL) \
         ON CONFLICT (user_id, email) DO UPDATE SET confirmed_at = excluded.confirmed_at WHERE excluded.confirmed_at IS NOT NULL RETURNING id",
    )
    .bind(u.id)
    .bind(&email)
    .bind(&confirmed)
    .bind(db::now())
    .fetch_optional(&app.db)
    .await?;
    let id = id.ok_or_else(|| ApiError::validation("email", "has already been taken"))?;
    confirm_from_oidc(&app, u.id).await?;
    drop_rival_claims(&app, u.id).await?;
    drop_signature_cache(&app).await?;
    let e = emails_of(&app, u.id)
        .await?
        .into_iter()
        .find(|e| e.id == id)
        .expect("inserted");
    Ok(created(email_json(&e)))
}

async fn delete_email(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let u = auth.user()?;
    let e: EmailRow = sqlx::query_as(
        "SELECT id, email, confirmed_at FROM user_emails WHERE id = ? AND user_id = ?",
    )
    .bind(id)
    .bind(u.id)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found("Email"))?;
    let mut tx = app.db.begin().await?;
    sqlx::query("DELETE FROM user_emails WHERE id = ?")
        .bind(e.id)
        .execute(&mut *tx)
        .await?;
    // The address is no longer the user's: stop using it for web commits and as public email.
    sqlx::query(
        "UPDATE users SET commit_email_id = CASE WHEN commit_email_id = ?1 THEN NULL ELSE commit_email_id END, \
         public_email = CASE WHEN public_email = ?2 COLLATE NOCASE THEN NULL ELSE public_email END WHERE id = ?3",
    )
    .bind(e.id)
    .bind(&e.email)
    .bind(u.id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    drop_signature_cache(&app).await?;
    Ok(no_content())
}

async fn admin_emails(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    crate::internal::session_only(&auth)?;
    auth.admin()?;
    Ok(Json(Value::Array(
        emails_of(&app, id).await?.iter().map(email_json).collect(),
    )))
}

/// `POST /-/admin/users/:id/emails/:email_id/confirm`: an administrator vouches for the address.
async fn admin_confirm(
    State(app): State<AppState>,
    headers: axum::http::HeaderMap,
    Path((uid, eid)): Path<(i64, i64)>,
) -> ApiResult<Json<Value>> {
    crate::internal::admin_session(&app, &headers).await?;
    let claimed: Option<String> =
        sqlx::query_scalar("SELECT email FROM user_emails WHERE id = ? AND user_id = ?")
            .bind(eid)
            .bind(uid)
            .fetch_optional(&app.db)
            .await?;
    if claimed.is_some_and(|e| entities::is_noreply(&app, &e)) {
        return Err(ApiError::validation("email", "is reserved"));
    }
    let n = sqlx::query("UPDATE user_emails SET confirmed_at = COALESCE(confirmed_at, ?) WHERE id = ? AND user_id = ?")
        .bind(db::now())
        .bind(eid)
        .bind(uid)
        .execute(&app.db)
        .await
        .map_err(|e| match ApiError::from(e) {
            e if e.status == axum::http::StatusCode::CONFLICT => {
                ApiError::validation("email", "is confirmed by another user")
            }
            e => e,
        })?;
    if n.rows_affected() == 0 {
        return Err(ApiError::not_found("Email"));
    }
    drop_rival_claims(&app, uid).await?;
    drop_signature_cache(&app).await?;
    let e = emails_of(&app, uid)
        .await?
        .into_iter()
        .find(|e| e.id == eid)
        .expect("exists");
    Ok(Json(email_json(&e)))
}

/// Confirmed addresses of a user, plus the noreply address gitrs writes in web commits.
pub async fn own_emails(app: &App, u: &User) -> ApiResult<Vec<String>> {
    let mut v: Vec<String> = sqlx::query_scalar(
        "SELECT lower(email) FROM user_emails WHERE user_id = ? AND confirmed_at IS NOT NULL",
    )
    .bind(u.id)
    .fetch_all(&app.db)
    .await?;
    v.retain(|e| !entities::is_noreply(app, e));
    v.push(format!("{}@users.noreply.{}", u.username, app.cfg.host).to_lowercase());
    Ok(v)
}

/// Is `email` a confirmed address of a user other than `uid`?
async fn confirmed_by_other(app: &App, email: &str, uid: i64) -> ApiResult<bool> {
    let other = entities::users_by_emails(
        app,
        &std::collections::BTreeSet::from([email.to_lowercase()]),
    )
    .await?;
    Ok(other.values().any(|u| u.id != uid))
}

// ---- SSH keys (E2.3) ----

#[derive(sqlx::FromRow)]
struct SshKeyRow {
    id: i64,
    user_id: i64,
    title: String,
    key: String,
    fingerprint: String,
    usage_type: String,
    expires_at: Option<String>,
    created_at: String,
    last_used_at: Option<String>,
}

const SSH_COLS: &str =
    "id, user_id, title, key, fingerprint, usage_type, expires_at, created_at, last_used_at";

fn ssh_json(k: &SshKeyRow) -> Value {
    json!({
        "id": k.id, "title": k.title, "key": k.key, "created_at": k.created_at, "expires_at": k.expires_at,
        "usage_type": k.usage_type, "last_used_at": k.last_used_at, "fingerprint_sha256": k.fingerprint,
    })
}

async fn ssh_keys_of(app: &App, uid: i64) -> ApiResult<Vec<SshKeyRow>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {SSH_COLS} FROM user_ssh_keys WHERE user_id = ? ORDER BY id"
    )))
    .bind(uid)
    .fetch_all(&app.db)
    .await?)
}

async fn my_ssh_keys(State(app): State<AppState>, auth: Auth) -> ApiResult<Json<Value>> {
    let u = auth.user()?;
    Ok(Json(Value::Array(
        ssh_keys_of(&app, u.id)
            .await?
            .iter()
            .map(ssh_json)
            .collect(),
    )))
}

async fn user_ssh_keys(
    State(app): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let u = super::find_user(&app, &id).await?;
    Ok(Json(Value::Array(
        ssh_keys_of(&app, u.id)
            .await?
            .iter()
            .map(ssh_json)
            .collect(),
    )))
}

async fn get_ssh_key(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let u = auth.user()?;
    let k = ssh_keys_of(&app, u.id)
        .await?
        .into_iter()
        .find(|k| k.id == id)
        .ok_or_else(|| ApiError::not_found("Key"))?;
    Ok(Json(ssh_json(&k)))
}

async fn add_ssh_key(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    let u = auth.user()?;
    // SSH serves only to verify commit signatures here: gitrs has no SSH access (spec §3).
    let usage = p.str("usage_type").unwrap_or_else(|| "signing".into());
    if usage != "signing" {
        return Err(ApiError::bad_request(
            "usage_type: only signing keys are supported (gitrs has no SSH access)",
        ));
    }
    let text = p.req("key")?;
    let key = ssh_key::PublicKey::from_openssh(text.trim())
        .map_err(|_| ApiError::validation("key", "is invalid"))?;
    let fp = key.fingerprint(ssh_key::HashAlg::Sha256).to_string();
    let title = p.text("title").unwrap_or_else(|| key.comment().to_string());
    let expires = p.text("expires_at");
    if expires.as_deref().is_some_and(|e| {
        db::parse_time(e).is_none() && chrono::NaiveDate::parse_from_str(e, "%Y-%m-%d").is_err()
    }) {
        return Err(ApiError::param("expires_at is invalid"));
    }
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO user_ssh_keys (user_id, title, key, fingerprint, usage_type, expires_at, created_at) VALUES (?,?,?,?,?,?,?) \
         ON CONFLICT DO NOTHING RETURNING id",
    )
    .bind(u.id)
    .bind(if title.is_empty() { fp.clone() } else { title })
    .bind(key.to_openssh().map_err(ApiError::internal)?)
    .bind(&fp)
    .bind(&usage)
    .bind(&expires)
    .bind(db::now())
    .fetch_optional(&app.db)
    .await?;
    let id =
        id.ok_or_else(|| ApiError::validation("fingerprint_sha256", "has already been taken"))?;
    drop_signature_cache(&app).await?;
    let k = ssh_keys_of(&app, u.id)
        .await?
        .into_iter()
        .find(|k| k.id == id)
        .expect("inserted");
    Ok(created(ssh_json(&k)))
}

async fn delete_ssh_key(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let u = auth.user()?;
    let n = sqlx::query("DELETE FROM user_ssh_keys WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(u.id)
        .execute(&app.db)
        .await?;
    if n.rows_affected() == 0 {
        return Err(ApiError::not_found("Key"));
    }
    drop_signature_cache(&app).await?;
    Ok(no_content())
}

// ---- GPG keys (E2.3) ----

#[derive(sqlx::FromRow)]
struct GpgKeyRow {
    id: i64,
    user_id: i64,
    key: String,
    primary_keyid: String,
    emails: String,
    created_at: String,
}

fn gpg_json(k: &GpgKeyRow) -> Value {
    json!({"id": k.id, "key": k.key, "created_at": k.created_at})
}

async fn gpg_keys_of(app: &App, uid: i64) -> ApiResult<Vec<GpgKeyRow>> {
    Ok(sqlx::query_as("SELECT id, user_id, key, primary_keyid, emails, created_at FROM user_gpg_keys WHERE user_id = ? ORDER BY id")
        .bind(uid)
        .fetch_all(&app.db)
        .await?)
}

async fn my_gpg_keys(State(app): State<AppState>, auth: Auth) -> ApiResult<Json<Value>> {
    let u = auth.user()?;
    Ok(Json(Value::Array(
        gpg_keys_of(&app, u.id)
            .await?
            .iter()
            .map(gpg_json)
            .collect(),
    )))
}

async fn user_gpg_keys(
    State(app): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let u = super::find_user(&app, &id).await?;
    Ok(Json(Value::Array(
        gpg_keys_of(&app, u.id)
            .await?
            .iter()
            .map(gpg_json)
            .collect(),
    )))
}

async fn get_gpg_key(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let u = auth.user()?;
    let k = gpg_keys_of(&app, u.id)
        .await?
        .into_iter()
        .find(|k| k.id == id)
        .ok_or_else(|| ApiError::not_found("GPG Key"))?;
    Ok(Json(gpg_json(&k)))
}

async fn add_gpg_key(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    let u = auth.user()?;
    let text = p.req("key")?;
    let info = crate::git::signature::gpg_key_info(&text)
        .ok_or_else(|| ApiError::validation("key", "is invalid"))?;
    let mut tx = app.db.begin().await?;
    // A newer block of a stored key replaces it (new end date, subkey or revocation), but never
    // takes a revocation back.
    let stored: Option<String> =
        sqlx::query_scalar("SELECT key FROM user_gpg_keys WHERE user_id = ? AND fingerprint = ?")
            .bind(u.id)
            .bind(&info.fingerprint)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(s) = &stored
        && (s == text.trim()
            || (crate::git::signature::gpg_key_info(s).is_some_and(|o| o.revoked) && !info.revoked))
    {
        return Err(ApiError::validation(
            "fingerprint",
            "has already been taken",
        ));
    }
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO user_gpg_keys (user_id, key, primary_keyid, fingerprint, emails, created_at) VALUES (?,?,?,?,?,?) \
         ON CONFLICT (fingerprint, user_id) DO UPDATE SET key = excluded.key, emails = excluded.emails RETURNING id",
    )
    .bind(u.id)
    .bind(text.trim())
    .bind(&info.primary_keyid)
    .bind(&info.fingerprint)
    .bind(json!(info.emails).to_string())
    .bind(db::now())
    .fetch_optional(&mut *tx)
    .await?;
    let id = id.ok_or_else(|| ApiError::validation("fingerprint", "has already been taken"))?;
    sqlx::query("DELETE FROM gpg_key_ids WHERE gpg_key_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for (kid, sub) in std::iter::once((info.primary_keyid.clone(), false))
        .chain(info.subkeys.iter().map(|s| (s.clone(), true)))
    {
        sqlx::query(
            "INSERT OR IGNORE INTO gpg_key_ids (key_id, gpg_key_id, subkey) VALUES (?,?,?)",
        )
        .bind(kid)
        .bind(id)
        .bind(sub)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    drop_signature_cache(&app).await?;
    let k = gpg_keys_of(&app, u.id)
        .await?
        .into_iter()
        .find(|k| k.id == id)
        .expect("inserted");
    Ok(created(gpg_json(&k)))
}

async fn delete_gpg_key(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let u = auth.user()?;
    let n = sqlx::query("DELETE FROM user_gpg_keys WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(u.id)
        .execute(&app.db)
        .await?;
    if n.rows_affected() == 0 {
        return Err(ApiError::not_found("GPG Key"));
    }
    drop_signature_cache(&app).await?;
    Ok(no_content())
}

// ---- Signatures (E2.3) ----

#[derive(sqlx::FromRow)]
struct SigRow {
    signature_type: String,
    verification_status: String,
    user_id: Option<i64>,
    ssh_key_id: Option<i64>,
    gpg_key_id: Option<i64>,
    key_id: Option<String>,
    valid_until: Option<String>,
}

/// `ORDER BY` for the keys (`k`) that could have made a signature: several users may have registered
/// the same public key, so the one whose email the commit carries comes first. Binds ?1 (the
/// committer's email) and ?2 (the noreply suffix).
const OWNER_FIRST: &str = "(EXISTS (SELECT 1 FROM user_emails e WHERE e.user_id = k.user_id AND e.confirmed_at IS NOT NULL AND e.email = ?1 AND substr(?1, -length(?2)) != ?2) \
    OR EXISTS (SELECT 1 FROM users u WHERE u.id = k.user_id AND lower(u.username) || ?2 = ?1)) DESC, k.id";

/// The verification result of a commit (None: unsigned), cached in `commit_signatures`.
async fn verify(app: &App, project_id: i64, sha: &str) -> ApiResult<Option<SigRow>> {
    let epoch = app.signature_epoch.load(Ordering::SeqCst);
    let cached: Option<SigRow> = sqlx::query_as(
        "SELECT signature_type, verification_status, user_id, ssh_key_id, gpg_key_id, key_id, valid_until FROM commit_signatures WHERE project_id = ? AND sha = ?",
    )
    .bind(project_id)
    .bind(sha)
    .fetch_optional(&app.db)
    .await?;
    if let Some(c) = cached
        && c.valid_until
            .as_deref()
            .is_none_or(|v| v > db::now().as_str())
    {
        return Ok(Some(c));
    }
    let oid = gix::ObjectId::from_hex(sha.as_bytes()).map_err(|_| ApiError::not_found("Commit"))?;
    // The committer is the one every page shows, so that the badge vouches for that name.
    let (raw, committer) = app
        .repos
        .with(app.cfg.repo_path(project_id), move |r| {
            let o = r
                .find_object(oid)
                .map_err(|_| ApiError::not_found("Commit"))?;
            let shown = crate::git::repo::commit_info(r, oid)?.committer.email;
            Ok((o.data.clone(), shown.to_lowercase()))
        })
        .await?;
    let Some(parsed) = crate::git::signature::parse_commit(&raw) else {
        return Ok(None);
    };
    let now = db::now();
    let noreply = entities::noreply_suffix(app);
    let mut row = SigRow {
        signature_type: parsed.kind().into(),
        verification_status: "unverified".into(),
        user_id: None,
        ssh_key_id: None,
        gpg_key_id: None,
        key_id: None,
        valid_until: None,
    };
    // (key's user, key emails for GPG) when a stored, unexpired key made a valid signature.
    let mut signer: Option<(User, Option<Vec<String>>)> = None;
    match &parsed.signature {
        crate::git::signature::Signature::Ssh(sig) => {
            let fp = crate::git::signature::ssh_fingerprint(sig);
            row.key_id = Some(fp.clone());
            let k: Option<SshKeyRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT {SSH_COLS} FROM user_ssh_keys k WHERE fingerprint = ?3 AND (expires_at IS NULL OR expires_at > ?4) ORDER BY {OWNER_FIRST} LIMIT 1"
            )))
            .bind(&committer)
            .bind(&noreply)
            .bind(&fp)
            .bind(&now)
            .fetch_optional(&app.db)
            .await?;
            match k {
                None => row.verification_status = "unknown_key".into(),
                Some(k) => {
                    row.ssh_key_id = Some(k.id);
                    row.valid_until = k.expires_at.clone();
                    let (key, sig, payload) = (k.key.clone(), sig.clone(), parsed.payload.clone());
                    let ok = tokio::task::spawn_blocking(move || {
                        crate::git::signature::verify_ssh(&key, &sig, &payload)
                    })
                    .await
                    .unwrap_or(false);
                    if ok {
                        signer = crate::auth::user_by_id(app, k.user_id)
                            .await?
                            .map(|u| (u, None));
                    }
                }
            }
        }
        crate::git::signature::Signature::Pgp(sig) => {
            let issuers = crate::git::signature::pgp_issuers(sig);
            row.key_id = issuers.first().cloned();
            let mut found = None;
            for kid in &issuers {
                let k: Option<GpgKeyRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                    "SELECT k.id, k.user_id, k.key, k.primary_keyid, k.emails, k.created_at FROM user_gpg_keys k \
                     JOIN gpg_key_ids i ON i.gpg_key_id = k.id WHERE i.key_id = ?3 ORDER BY {OWNER_FIRST} LIMIT 1"
                )))
                .bind(&committer)
                .bind(&noreply)
                .bind(kid)
                .fetch_optional(&app.db)
                .await?;
                if let Some(k) = k {
                    found = Some((k, kid.clone()));
                    break;
                }
            }
            match found {
                None => row.verification_status = "unknown_key".into(),
                Some((k, kid)) => {
                    row.gpg_key_id = Some(k.id);
                    row.key_id = Some(kid);
                    let (key, sig, payload) = (k.key.clone(), sig.clone(), parsed.payload.clone());
                    let end = tokio::task::spawn_blocking(move || {
                        crate::git::signature::verify_pgp(&key, &sig, &payload)
                    })
                    .await
                    .unwrap_or(None);
                    if let Some(end) = end {
                        row.valid_until = end
                            .and_then(|e| chrono::DateTime::from_timestamp(e, 0))
                            .map(db::fmt_time);
                        let emails: Vec<String> =
                            serde_json::from_str(&k.emails).unwrap_or_default();
                        signer = crate::auth::user_by_id(app, k.user_id)
                            .await?
                            .map(|u| (u, Some(emails)));
                    }
                }
            }
        }
    }
    if let Some((u, key_emails)) = signer {
        row.user_id = Some(u.id);
        let mine = own_emails(app, &u).await?.contains(&committer)
            && key_emails.is_none_or(|e| e.iter().any(|x| x.eq_ignore_ascii_case(&committer)));
        row.verification_status = if mine {
            "verified"
        } else if confirmed_by_other(app, &committer, u.id).await? {
            "other_user"
        } else {
            "same_user_different_email"
        }
        .into();
    }
    if app.signature_epoch.load(Ordering::SeqCst) != epoch {
        return Ok(Some(row));
    }
    sqlx::query(
        "INSERT OR REPLACE INTO commit_signatures (project_id, sha, signature_type, verification_status, user_id, ssh_key_id, gpg_key_id, key_id, valid_until, created_at) \
         VALUES (?,?,?,?,?,?,?,?,?,?)",
    )
    .bind(project_id)
    .bind(sha)
    .bind(&row.signature_type)
    .bind(&row.verification_status)
    .bind(row.user_id)
    .bind(row.ssh_key_id)
    .bind(row.gpg_key_id)
    .bind(&row.key_id)
    .bind(&row.valid_until)
    .bind(&now)
    .execute(&app.db)
    .await?;
    // Keys or emails changed while the row was being written: the drop may have come first.
    if app.signature_epoch.load(Ordering::SeqCst) != epoch {
        sqlx::query("DELETE FROM commit_signatures WHERE project_id = ? AND sha = ?")
            .bind(project_id)
            .bind(sha)
            .execute(&app.db)
            .await?;
    }
    Ok(Some(row))
}

async fn sig_json(app: &App, s: &SigRow) -> ApiResult<Value> {
    if s.signature_type == "SSH" {
        let key: Option<SshKeyRow> = match s.ssh_key_id {
            Some(id) => {
                sqlx::query_as(sqlx::AssertSqlSafe(format!(
                    "SELECT {SSH_COLS} FROM user_ssh_keys WHERE id = ?"
                )))
                .bind(id)
                .fetch_optional(&app.db)
                .await?
            }
            None => None,
        };
        return Ok(json!({
            "signature_type": "SSH", "verification_status": s.verification_status,
            "key": key.as_ref().map(ssh_json), "commit_source": "gitaly", "key_fingerprint_sha256": s.key_id,
        }));
    }
    let key: Option<GpgKeyRow> = match s.gpg_key_id {
        Some(id) => sqlx::query_as("SELECT id, user_id, key, primary_keyid, emails, created_at FROM user_gpg_keys WHERE id = ?")
            .bind(id)
            .fetch_optional(&app.db)
            .await?,
        None => None,
    };
    let user = match &key {
        Some(k) => crate::auth::user_by_id(app, k.user_id).await?,
        None => None,
    };
    let subkey = key
        .as_ref()
        .zip(s.key_id.as_ref())
        .filter(|(k, kid)| k.primary_keyid != **kid)
        .map(|(_, kid)| kid.clone());
    Ok(json!({
        "signature_type": "PGP", "verification_status": s.verification_status, "gpg_key_id": s.gpg_key_id,
        "gpg_key_primary_keyid": key.as_ref().map(|k| k.primary_keyid.clone()).or(s.key_id.clone()),
        "gpg_key_user_name": user.as_ref().map(|u| u.name.clone()),
        "gpg_key_user_email": key.as_ref().and_then(|k| serde_json::from_str::<Vec<String>>(&k.emails).ok()?.into_iter().next()),
        "gpg_key_subkey_id": subkey, "commit_source": "gitaly",
    }))
}

/// `GET P/repository/commits/:sha/signature` (404 for unsigned commits, like GitLab).
async fn signature(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, sha)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    let cid = super::repository::resolve(&app, &ctx, Some(sha)).await?;
    let s = verify(&app, ctx.id(), &cid.to_string())
        .await?
        .ok_or_else(|| ApiError::not_found("Signature"))?;
    Ok(Json(sig_json(&app, &s).await?))
}

/// `GET /-/projects/:id/commit_signatures?shas[]=…`: badges for a page of commits in one call
/// (`{sha: {verification_status, signature_type, user}}`, unsigned commits left out).
async fn signatures(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Json<Value>> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require_code()?;
    let mut out = serde_json::Map::new();
    for sha in p.list("shas").unwrap_or_default().into_iter().take(100) {
        if sha.len() != 40 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        if let Ok(Some(s)) = verify(&app, ctx.id(), &sha).await {
            let user = match s.user_id {
                Some(u) => {
                    entities::user_opt(&app, crate::auth::user_by_id(&app, u).await?.as_ref())
                }
                None => Value::Null,
            };
            let mut v = sig_json(&app, &s).await?;
            v["user"] = user;
            out.insert(sha, v);
        }
    }
    Ok(Json(Value::Object(out)))
}

// ---- Status and profile (E2.4) ----

/// The status if set and not expired.
pub fn status_json(app: &App, u: &User) -> Value {
    let live = u
        .status_clear_at
        .as_deref()
        .is_none_or(|c| c > db::now().as_str());
    let (emoji, message, busy) = if live {
        (
            u.status_emoji.clone(),
            u.status_message.clone(),
            u.status_availability.as_deref() == Some("busy"),
        )
    } else {
        (None, None, false)
    };
    let _ = app;
    json!({
        "emoji": emoji, "message": message, "availability": if busy { "busy" } else { "not_set" },
        "message_html": message.as_deref().map(|m| crate::markdown::render(m, None)).unwrap_or_default(),
        "clear_status_at": if live { json!(u.status_clear_at) } else { Value::Null },
    })
}

async fn my_status(State(app): State<AppState>, auth: Auth) -> ApiResult<Json<Value>> {
    Ok(Json(status_json(&app, auth.user()?)))
}

async fn user_status(
    State(app): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let u = super::find_user(&app, &id).await?;
    Ok(Json(status_json(&app, &u)))
}

/// `PUT` replaces the status (missing fields are cleared), `PATCH` changes only the given fields.
async fn set_status(
    State(app): State<AppState>,
    auth: Auth,
    method: axum::http::Method,
    p: Params,
) -> ApiResult<Json<Value>> {
    let u = auth.user()?.clone();
    let patch = method == axum::http::Method::PATCH;
    let keep = |k: &str| patch && !p.has(k);
    let emoji = if keep("emoji") {
        u.status_emoji.clone()
    } else {
        p.text("emoji")
    };
    if emoji
        .as_deref()
        .is_some_and(|e| !super::awards::valid_name(e))
    {
        return Err(ApiError::validation("emoji", "does not exist"));
    }
    let message = if keep("message") {
        u.status_message.clone()
    } else {
        p.text("message")
    };
    if message.as_deref().is_some_and(|m| m.chars().count() > 100) {
        return Err(ApiError::validation(
            "message",
            "is too long (maximum is 100 characters)",
        ));
    }
    let availability = if keep("availability") {
        u.status_availability.clone()
    } else {
        match p.str("availability").as_deref() {
            Some("busy") => Some("busy".to_string()),
            None | Some("not_set") => None,
            Some(_) => return Err(ApiError::param("availability does not have a valid value")),
        }
    };
    let clear_at = if keep("clear_status_after") {
        u.status_clear_at.clone()
    } else {
        let secs = match p.str("clear_status_after").as_deref() {
            None => None,
            Some("30_minutes") => Some(1800),
            Some("3_hours") => Some(3 * 3600),
            Some("8_hours") => Some(8 * 3600),
            Some("1_day") => Some(86400),
            Some("3_days") => Some(3 * 86400),
            Some("7_days") => Some(7 * 86400),
            Some("30_days") => Some(30 * 86400),
            Some(_) => {
                return Err(ApiError::param(
                    "clear_status_after does not have a valid value",
                ));
            }
        };
        secs.map(db::in_secs)
    };
    sqlx::query("UPDATE users SET status_emoji = ?, status_message = ?, status_availability = ?, status_clear_at = ?, updated_at = ? WHERE id = ?")
        .bind(&emoji)
        .bind(&message)
        .bind(&availability)
        .bind(&clear_at)
        .bind(db::now())
        .bind(u.id)
        .execute(&app.db)
        .await?;
    let u = crate::auth::user_by_id(&app, u.id)
        .await?
        .ok_or_else(ApiError::unauthorized)?;
    Ok(Json(status_json(&app, &u)))
}

/// `GET /-/users/:id/member_projects`: projects the user is a member of (not their own),
/// among those the caller can see.
async fn member_projects(
    State(app): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    p: Params,
) -> ApiResult<Response> {
    let u = super::find_user(&app, &id).await?;
    let mut map = p.map.clone();
    map.insert("__member_of".into(), json!(u.id));
    super::project_list(&app, &auth, &Params::from_map(map), None).await
}
