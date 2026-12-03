//! TOTP second factor (RFC 6238: SHA-1, 6 digits, 30 s, ±1 step) and recovery codes.

use totp_rs::{Builder, Totp};

use crate::crypto;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::state::App;

fn totp(secret: &[u8]) -> ApiResult<Totp> {
    Builder::new()
        .with_secret(secret.to_vec())
        .build()
        .map_err(|e| ApiError::internal(format!("totp: {e:?}")))
}

pub fn base32(secret: &[u8]) -> String {
    totp_rs::Secret::from(secret.to_vec()).to_base32()
}

pub fn otpauth_url(app: &App, username: &str, secret: &[u8]) -> String {
    let enc = |s: &str| {
        percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
    };
    let issuer = format!("gitrs {}", app.cfg.host);
    format!(
        "otpauth://totp/{}:{}?secret={}&issuer={}&algorithm=SHA1&digits=6&period=30",
        enc(&issuer),
        enc(username),
        base32(secret),
        enc(&issuer)
    )
}

/// Creates (or replaces) a not-yet-enabled TOTP secret for the user.
pub async fn setup(app: &App, user_id: i64) -> ApiResult<Vec<u8>> {
    let secret = crypto::random_bytes::<20>().to_vec();
    sqlx::query(
        "INSERT INTO totp_secrets (user_id, secret_enc, enabled, last_used_step, created_at) VALUES (?,?,0,0,?) \
         ON CONFLICT(user_id) DO UPDATE SET secret_enc = excluded.secret_enc, enabled = 0, last_used_step = 0, created_at = excluded.created_at \
         WHERE totp_secrets.enabled = 0",
    )
    .bind(user_id)
    .bind(app.key.encrypt(&secret))
    .bind(db::now())
    .execute(&app.db)
    .await?;
    let (enabled,): (bool,) = sqlx::query_as("SELECT enabled FROM totp_secrets WHERE user_id = ?")
        .bind(user_id)
        .fetch_one(&app.db)
        .await?;
    if enabled {
        return Err(ApiError::conflict(
            "Two-factor authentication is already enabled",
        ));
    }
    Ok(secret)
}

pub async fn is_enabled(app: &App, user_id: i64) -> ApiResult<bool> {
    let r: Option<(bool,)> = sqlx::query_as("SELECT enabled FROM totp_secrets WHERE user_id = ?")
        .bind(user_id)
        .fetch_optional(&app.db)
        .await?;
    Ok(r.is_some_and(|r| r.0))
}

/// Verifies a code; each step is accepted once (replay protection).
/// `require_enabled = false` is used while confirming a fresh secret.
pub async fn verify(app: &App, user_id: i64, code: &str, require_enabled: bool) -> ApiResult<bool> {
    let row: Option<(Vec<u8>, bool, i64)> = sqlx::query_as(
        "SELECT secret_enc, enabled, last_used_step FROM totp_secrets WHERE user_id = ?",
    )
    .bind(user_id)
    .fetch_optional(&app.db)
    .await?;
    let Some((enc, enabled, last_step)) = row else {
        return Ok(false);
    };
    if require_enabled && !enabled {
        return Ok(false);
    }
    let secret = app
        .key
        .decrypt(&enc)
        .ok_or_else(|| ApiError::internal("cannot decrypt TOTP secret"))?;
    let code: String = code.chars().filter(|c| c.is_ascii_digit()).collect();
    if code.len() != 6 {
        return Ok(false);
    }
    let now = chrono::Utc::now().timestamp() as u64;
    let Some(step) = totp(&secret)?.check(&code, now) else {
        return Ok(false);
    };
    if step as i64 <= last_step {
        return Ok(false);
    }
    let res = sqlx::query(
        "UPDATE totp_secrets SET last_used_step = ? WHERE user_id = ? AND last_used_step < ?",
    )
    .bind(step as i64)
    .bind(user_id)
    .bind(step as i64)
    .execute(&app.db)
    .await?;
    Ok(res.rows_affected() == 1)
}

fn normalize_code(c: &str) -> String {
    c.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Replaces recovery codes with 10 fresh ones and returns them in clear (shown once).
pub async fn new_recovery_codes(app: &App, user_id: i64) -> ApiResult<Vec<String>> {
    let mut tx = app.db.begin().await?;
    sqlx::query("DELETE FROM recovery_codes WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    let mut codes = vec![];
    for _ in 0..10 {
        let raw = crypto::random_alnum(10).to_ascii_lowercase();
        let shown = format!("{}-{}", &raw[..5], &raw[5..]);
        sqlx::query("INSERT INTO recovery_codes (user_id, code_hash) VALUES (?,?)")
            .bind(user_id)
            .bind(crypto::sha256(normalize_code(&shown).as_bytes()))
            .execute(&mut *tx)
            .await?;
        codes.push(shown);
    }
    tx.commit().await?;
    Ok(codes)
}

pub async fn use_recovery_code(app: &App, user_id: i64, code: &str) -> ApiResult<bool> {
    let res = sqlx::query("UPDATE recovery_codes SET used_at = ? WHERE user_id = ? AND code_hash = ? AND used_at IS NULL")
        .bind(db::now())
        .bind(user_id)
        .bind(crypto::sha256(normalize_code(code).as_bytes()))
        .execute(&app.db)
        .await?;
    Ok(res.rows_affected() == 1)
}

#[cfg(test)]
mod tests {
    #[test]
    fn code_generation_matches_check() {
        let secret = [3u8; 20];
        let t = super::totp(&secret).unwrap();
        let now = 1_700_000_000u64;
        let code = t.generate(now).to_string();
        assert_eq!(t.check(&code, now), Some(now / 30));
        assert!(super::base32(&secret).len() == 32);
    }
}
