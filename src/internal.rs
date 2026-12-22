//! Internal endpoints used only by the web UI (`/-/profile`, `/-/admin`, webhook history),
//! plus uploaded files and release download redirects.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::auth::routes::{
    ClientIp, check_code, check_password, enroll_url, insert_user, new_enrollment_link,
    session_user, sudo_user, user_brief,
};
use crate::auth::{Auth, totp, webauthn};
use crate::crypto;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::models::{MAINTAINER, User};
use crate::params::{Params, paginated};
use crate::perm;
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/-/profile", put(update_profile))
        .route("/-/profile/tokens", get(list_tokens).post(create_token))
        .route("/-/profile/tokens/{id}", delete(revoke_token))
        .route("/-/profile/security", get(security))
        .route("/-/profile/reauth", post(reauth))
        .route(
            "/-/profile/reauth/webauthn/start",
            post(reauth_passkey_start),
        )
        .route("/-/profile/totp/setup", post(totp_setup))
        .route("/-/profile/totp/enable", post(totp_enable))
        .route("/-/profile/totp/disable", post(totp_disable))
        .route("/-/profile/recovery_codes", post(recovery_codes))
        .route("/-/profile/passkeys/start", post(passkey_start))
        .route("/-/profile/passkeys/finish", post(passkey_finish))
        .route("/-/profile/passkeys/{id}", delete(passkey_delete))
        .route("/-/profile/oidc/{id}", delete(oidc_unlink))
        .route("/-/profile/password/start", post(password_start))
        .route("/-/profile/password/finish", post(password_finish))
        .route("/-/admin/users", get(admin_users).post(admin_create_user))
        .route(
            "/-/admin/users/{id}",
            put(admin_update_user).delete(admin_delete_user),
        )
        .route("/-/admin/users/{id}/reset_link", post(admin_reset_link))
        .route(
            "/-/admin/settings",
            get(admin_settings).put(admin_update_settings),
        )
        .route(
            "/-/project/{id}/hooks/{hook_id}/deliveries",
            get(deliveries),
        )
        .route("/-/project/{id}/hooks/{hook_id}/test", post(test_hook))
        .route(
            "/-/project/{id}/uploads/{secret}/{filename}",
            get(upload_by_id),
        )
        .route(
            "/{ns}/{project}/uploads/{secret}/{filename}",
            get(upload_by_path),
        )
        .route(
            "/{ns}/{project}/-/releases/{tag}/downloads/{*path}",
            get(release_download),
        )
}

/// GET endpoints accept the session cookie without CSRF (via the normal Auth extractor).
pub(crate) fn session_only(auth: &Auth) -> ApiResult<&User> {
    match auth.via {
        crate::auth::Via::Session => auth.user(),
        _ => Err(ApiError::forbidden_msg(
            "This endpoint is only available to the web UI",
        )),
    }
}

async fn update_profile(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let (_, u) = session_user(&app, &headers).await?;
    let p = Params::from_map(b.as_object().cloned().unwrap_or_default());
    let name = p.text("name").unwrap_or(u.name.clone());
    let email = if p.has("public_email") {
        p.text("public_email")
    } else {
        u.public_email.clone()
    };
    if email
        .as_deref()
        .is_some_and(|e| !e.contains('@') || e.len() > 255)
    {
        return Err(ApiError::validation("public_email", "is invalid"));
    }
    // Like GitLab, the public email must be one of the user's confirmed emails (E2.1); one kept
    // from before that rule may stay.
    if p.has("public_email")
        && email != u.public_email
        && let Some(e) = email.as_deref()
    {
        let ok: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM user_emails WHERE user_id = ? AND email = ? COLLATE NOCASE AND confirmed_at IS NOT NULL",
        )
        .bind(u.id)
        .bind(e)
        .fetch_optional(&app.db)
        .await?;
        if ok.is_none() {
            return Err(ApiError::validation(
                "public_email",
                "must be one of your confirmed emails",
            ));
        }
    }
    // Web commit email: `null` = default, `0` = noreply, otherwise a confirmed email of the user.
    let commit_email = if p.has("commit_email_id") {
        match p.i64("commit_email_id")? {
            None | Some(0) => p.i64("commit_email_id")?,
            Some(id) => {
                let ok: Option<i64> = sqlx::query_scalar(
                    "SELECT id FROM user_emails WHERE id = ? AND user_id = ? AND confirmed_at IS NOT NULL",
                )
                .bind(id)
                .bind(u.id)
                .fetch_optional(&app.db)
                .await?;
                Some(ok.ok_or_else(|| {
                    ApiError::validation("commit_email_id", "must be one of your confirmed emails")
                })?)
            }
        }
    } else {
        u.commit_email_id
    };
    let field = |k: &str, cur: &str| -> ApiResult<String> {
        match p.str(k) {
            Some(v) if v.chars().count() > 255 => Err(ApiError::validation(
                k,
                "is too long (maximum is 255 characters)",
            )),
            Some(v) => Ok(v.trim().to_string()),
            None => Ok(cur.to_string()),
        }
    };
    let (location, organization, job_title, website_url, pronouns) = (
        field("location", &u.location)?,
        field("organization", &u.organization)?,
        field("job_title", &u.job_title)?,
        field("website_url", &u.website_url)?,
        field("pronouns", &u.pronouns)?,
    );
    if !website_url.is_empty()
        && !(website_url.starts_with("https://") || website_url.starts_with("http://"))
    {
        return Err(ApiError::validation("website_url", "is not a valid URL"));
    }
    let pick = |k: &str, allowed: &[i64], cur: i64| -> ApiResult<i64> {
        match p.i64(k)? {
            Some(v) if allowed.contains(&v) => Ok(v),
            Some(_) => Err(ApiError::validation(k, "is not a valid value")),
            None => Ok(cur),
        }
    };
    let theme = pick("theme_id", crate::models::THEME_IDS, u.theme_id)?;
    let scheme = pick(
        "color_scheme_id",
        crate::models::COLOR_SCHEME_IDS,
        u.color_scheme_id,
    )?;
    let mode = pick(
        "color_mode_id",
        crate::models::COLOR_MODE_IDS,
        u.color_mode_id,
    )?;
    let ui_prefs = match p.value("ui_prefs") {
        Some(v) => crate::models::ui_prefs(v)
            .ok_or_else(|| ApiError::validation("ui_prefs", "is invalid"))?,
        None => u.ui_prefs.clone(),
    };
    sqlx::query(
        "UPDATE users SET name = ?, public_email = ?, bio = ?, theme_id = ?, color_scheme_id = ?, color_mode_id = ?, ui_prefs = ?, \
         commit_email_id = ?, location = ?, organization = ?, job_title = ?, website_url = ?, pronouns = ?, updated_at = ? WHERE id = ?",
    )
    .bind(name.chars().take(255).collect::<String>())
    .bind(email)
    .bind(p.str("bio").unwrap_or(u.bio.clone()))
    .bind(theme)
    .bind(scheme)
    .bind(mode)
    .bind(ui_prefs)
    .bind(commit_email)
    .bind(location)
    .bind(organization)
    .bind(job_title)
    .bind(website_url)
    .bind(pronouns)
    .bind(db::now())
    .bind(u.id)
    .execute(&app.db)
    .await?;
    sqlx::query(
        "UPDATE namespaces SET name = (SELECT name FROM users WHERE id = ?1) WHERE user_id = ?1",
    )
    .bind(u.id)
    .execute(&app.db)
    .await?;
    let u = crate::auth::user_by_id(&app, u.id)
        .await?
        .ok_or_else(ApiError::unauthorized)?;
    let mut v = crate::entities::user_self(&app, &u).await?;
    // Internal endpoint: also echo the color mode, which GitLab's user entity has no field for.
    v["color_mode_id"] = serde_json::json!(u.color_mode_id);
    v["commit_email_id"] = serde_json::json!(u.commit_email_id);
    v["ui_prefs"] = crate::auth::routes::ui_prefs_json(&u);
    Ok(Json(v))
}

async fn list_tokens(State(app): State<AppState>, auth: Auth) -> ApiResult<Json<Value>> {
    let u = session_only(&auth)?;
    let rows: Vec<crate::api::TokenRow> = sqlx::query_as(
        "SELECT id, user_id, name, scopes, revoked, expires_at, created_at, last_used_at FROM personal_access_tokens WHERE user_id = ? ORDER BY id DESC",
    )
    .bind(u.id)
    .fetch_all(&app.db)
    .await?;
    Ok(Json(json!(
        rows.iter().map(crate::api::token_json).collect::<Vec<_>>()
    )))
}

const SCOPES: &[&str] = &[
    "api",
    "read_api",
    "read_repository",
    "write_repository",
    "read_registry",
    "write_registry",
];

async fn create_token(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> ApiResult<Response> {
    let (_, u) = sudo_user(&app, &headers).await?;
    let p = Params::from_map(b.as_object().cloned().unwrap_or_default());
    let name = p.req("name")?;
    let scopes = p.list("scopes").unwrap_or_default();
    if scopes.is_empty() || scopes.iter().any(|s| !SCOPES.contains(&s.as_str())) {
        return Err(ApiError::validation(
            "scopes",
            format!("must be one or more of {}", SCOPES.join(", ")),
        ));
    }
    let expires = p.text("expires_at");
    if let Some(e) = &expires
        && (chrono::NaiveDate::parse_from_str(e, "%Y-%m-%d").is_err()
            || e.as_str() <= db::today().as_str())
    {
        return Err(ApiError::validation(
            "expires_at",
            "must be a future date (YYYY-MM-DD)",
        ));
    }
    let token = crypto::new_token("glpat-");
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO personal_access_tokens (user_id, name, token_hash, scopes, expires_at, created_at) VALUES (?,?,?,?,?,?) RETURNING id",
    )
    .bind(u.id)
    .bind(name.chars().take(255).collect::<String>())
    .bind(crypto::hash_token(&token))
    .bind(serde_json::to_string(&scopes).unwrap())
    .bind(&expires)
    .bind(db::now())
    .fetch_one(&app.db)
    .await?;
    let row: crate::api::TokenRow = sqlx::query_as(
        "SELECT id, user_id, name, scopes, revoked, expires_at, created_at, last_used_at FROM personal_access_tokens WHERE id = ?",
    )
    .bind(id)
    .fetch_one(&app.db)
    .await?;
    let mut v = crate::api::token_json(&row);
    v["token"] = json!(token);
    Ok((StatusCode::CREATED, Json(v)).into_response())
}

async fn revoke_token(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let (_, u) = session_user(&app, &headers).await?;
    let res =
        sqlx::query("UPDATE personal_access_tokens SET revoked = 1 WHERE id = ? AND user_id = ?")
            .bind(id)
            .bind(u.id)
            .execute(&app.db)
            .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("Token"));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn security(State(app): State<AppState>, auth: Auth) -> ApiResult<Json<Value>> {
    let u = session_only(&auth)?;
    let has_password: Option<(i64,)> =
        sqlx::query_as("SELECT user_id FROM opaque_records WHERE user_id = ?")
            .bind(u.id)
            .fetch_optional(&app.db)
            .await?;
    let left: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM recovery_codes WHERE user_id = ? AND used_at IS NULL",
    )
    .bind(u.id)
    .fetch_one(&app.db)
    .await?;
    let passkeys: Vec<(i64, String, String, Option<String>)> =
        sqlx::query_as("SELECT id, name, created_at, last_used_at FROM webauthn_credentials WHERE user_id = ? ORDER BY id").bind(u.id).fetch_all(&app.db).await?;
    let ids: Vec<(i64, String, String, String)> = sqlx::query_as(
        "SELECT id, provider, issuer, subject FROM oidc_identities WHERE user_id = ? ORDER BY id",
    )
    .bind(u.id)
    .fetch_all(&app.db)
    .await?;
    Ok(Json(json!({
        "has_password": has_password.is_some(), "totp_enabled": totp::is_enabled(&app, u.id).await?, "recovery_codes_left": left,
        "passkeys": passkeys.iter().map(|p| json!({"id": p.0, "name": p.1, "created_at": p.2, "last_used_at": p.3})).collect::<Vec<_>>(),
        "oidc_identities": ids.iter().map(|i| json!({"id": i.0, "provider": i.1, "issuer": i.2, "subject": i.3})).collect::<Vec<_>>(),
    })))
}

/// `POST /-/profile/reauth`: proves again who is at the keyboard, with the password
/// (`login_id`, `finishLoginRequest`, after `/-/auth/opaque/login/start`), a two-factor code
/// (`code`) or a passkey (`credential`). Accounts with none of them sign in again.
async fn reauth(
    State(app): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> ApiResult<Response> {
    let (sid, u) = session_user(&app, &headers).await?;
    let failed = || ApiError::new(StatusCode::UNAUTHORIZED, "Verification failed");
    if let Some(code) = b["code"].as_str() {
        check_code(&app, ip, &u, code).await?;
    } else if b["credential"].is_object() {
        if !webauthn::mfa_finish(&app, u.id, b["credential"].clone()).await? {
            return Err(failed());
        }
    } else {
        let (login, finish) = (
            b["login_id"].as_str().unwrap_or(""),
            b["finishLoginRequest"].as_str().unwrap_or(""),
        );
        let (who, _, _) = check_password(&app, ip, login, finish).await?;
        if who.id != u.id {
            return Err(failed());
        }
    }
    sqlx::query("UPDATE sessions SET reauth_at = ? WHERE id = ?")
        .bind(db::now())
        .bind(sid)
        .execute(&app.db)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn reauth_passkey_start(
    State(app): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let (_, u) = session_user(&app, &headers).await?;
    Ok(Json(webauthn::mfa_start(&app, u.id).await?))
}

async fn totp_setup(State(app): State<AppState>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let (_, u) = sudo_user(&app, &headers).await?;
    let secret = totp::setup(&app, u.id).await?;
    Ok(Json(
        json!({"secret": totp::base32(&secret), "otpauth_url": totp::otpauth_url(&app, &u.username, &secret)}),
    ))
}

async fn totp_enable(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let (_, u) = sudo_user(&app, &headers).await?;
    let enabled: Option<bool> =
        sqlx::query_scalar("SELECT enabled FROM totp_secrets WHERE user_id = ?")
            .bind(u.id)
            .fetch_optional(&app.db)
            .await?;
    if enabled == Some(true) {
        return Err(ApiError::conflict(
            "Two-factor authentication is already enabled",
        ));
    }
    let code = b["code"].as_str().unwrap_or("");
    if !totp::verify(&app, u.id, code, false).await? {
        return Err(ApiError::validation("code", "is invalid"));
    }
    sqlx::query("UPDATE totp_secrets SET enabled = 1 WHERE user_id = ?")
        .bind(u.id)
        .execute(&app.db)
        .await?;
    Ok(Json(
        json!({"recovery_codes": totp::new_recovery_codes(&app, u.id).await?}),
    ))
}

async fn totp_disable(State(app): State<AppState>, headers: HeaderMap) -> ApiResult<Response> {
    let (_, u) = sudo_user(&app, &headers).await?;
    sqlx::query("DELETE FROM totp_secrets WHERE user_id = ?")
        .bind(u.id)
        .execute(&app.db)
        .await?;
    drop_unused_recovery_codes(&app, u.id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Recovery codes end with the last second factor.
async fn drop_unused_recovery_codes(app: &App, user_id: i64) -> ApiResult<()> {
    if crate::auth::routes::mfa_methods(app, user_id)
        .await?
        .is_empty()
    {
        sqlx::query("DELETE FROM recovery_codes WHERE user_id = ?")
            .bind(user_id)
            .execute(&app.db)
            .await?;
    }
    Ok(())
}

async fn recovery_codes(State(app): State<AppState>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let (_, u) = sudo_user(&app, &headers).await?;
    Ok(Json(
        json!({"recovery_codes": totp::new_recovery_codes(&app, u.id).await?}),
    ))
}

async fn passkey_start(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let (_, u) = sudo_user(&app, &headers).await?;
    Ok(Json(
        webauthn::register_start(
            &app,
            &u,
            b["name"].as_str().unwrap_or("Passkey").to_string(),
        )
        .await?,
    ))
}

async fn passkey_finish(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let (_, u) = session_user(&app, &headers).await?;
    let v = webauthn::register_finish(&app, &u, b["credential"].clone()).await?;
    // Registering the first second factor issues recovery codes if the user has none.
    let left: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM recovery_codes WHERE user_id = ? AND used_at IS NULL",
    )
    .bind(u.id)
    .fetch_one(&app.db)
    .await?;
    let mut v = v;
    if left == 0 {
        v["recovery_codes"] = json!(totp::new_recovery_codes(&app, u.id).await?);
    }
    Ok(Json(v))
}

async fn passkey_delete(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let (_, u) = sudo_user(&app, &headers).await?;
    let res = sqlx::query("DELETE FROM webauthn_credentials WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(u.id)
        .execute(&app.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("Passkey"));
    }
    drop_unused_recovery_codes(&app, u.id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn oidc_unlink(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let (_, u) = sudo_user(&app, &headers).await?;
    // Never leave an account without any way to sign in.
    let has_password: Option<(i64,)> =
        sqlx::query_as("SELECT user_id FROM opaque_records WHERE user_id = ?")
            .bind(u.id)
            .fetch_optional(&app.db)
            .await?;
    let others: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM oidc_identities WHERE user_id = ? AND id != ?")
            .bind(u.id)
            .bind(id)
            .fetch_one(&app.db)
            .await?;
    if has_password.is_none() && others == 0 && !webauthn::has_passkeys(&app, u.id).await? {
        return Err(ApiError::bad_request(
            "Set a password or add a passkey before removing your last sign-in method",
        ));
    }
    let res = sqlx::query("DELETE FROM oidc_identities WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(u.id)
        .execute(&app.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("Identity"));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn password_start(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let (_, u) = sudo_user(&app, &headers).await?;
    let req = b["registrationRequest"]
        .as_str()
        .ok_or_else(|| ApiError::param("registrationRequest is missing"))?;
    let resp = app
        .opaque
        .register_start(&u.id.to_string(), req)
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({"registrationResponse": resp})))
}

async fn password_finish(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> ApiResult<Response> {
    let (sid, u) = sudo_user(&app, &headers).await?;
    let rec = b["registrationRecord"]
        .as_str()
        .ok_or_else(|| ApiError::param("registrationRecord is missing"))?;
    let record = app
        .opaque
        .register_finish(rec)
        .map_err(ApiError::bad_request)?;
    let mut tx = app.db.begin().await?;
    sqlx::query("INSERT INTO opaque_records (user_id, record, created_at) VALUES (?,?,?) ON CONFLICT(user_id) DO UPDATE SET record = excluded.record, created_at = excluded.created_at")
        .bind(u.id)
        .bind(record)
        .bind(db::now())
        .execute(&mut *tx)
        .await?;
    // Other sessions are signed out after a password change; tokens are revoked if asked, because
    // scripts of the same user may depend on them.
    sqlx::query("DELETE FROM sessions WHERE user_id = ? AND id != ?")
        .bind(u.id)
        .bind(sid)
        .execute(&mut *tx)
        .await?;
    if b["revoke_tokens"].as_bool() == Some(true) {
        crate::auth::routes::revoke_tokens(&mut tx, u.id).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---- Admin ----

async fn admin_user_json(app: &App, u: &User) -> ApiResult<Value> {
    let mut v = user_brief(app, u);
    let has_password: Option<(i64,)> =
        sqlx::query_as("SELECT user_id FROM opaque_records WHERE user_id = ?")
            .bind(u.id)
            .fetch_optional(&app.db)
            .await?;
    let passkeys: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM webauthn_credentials WHERE user_id = ?")
            .bind(u.id)
            .fetch_one(&app.db)
            .await?;
    let o = v.as_object_mut().unwrap();
    o.insert("created_at".into(), json!(u.created_at));
    o.insert("last_activity_on".into(), json!(u.last_activity_on));
    o.insert("has_password".into(), json!(has_password.is_some()));
    o.insert(
        "totp_enabled".into(),
        json!(totp::is_enabled(app, u.id).await?),
    );
    o.insert("passkeys".into(), json!(passkeys));
    Ok(v)
}

async fn admin_users(State(app): State<AppState>, auth: Auth, p: Params) -> ApiResult<Response> {
    session_only(&auth)?;
    auth.admin()?;
    let page = p.page()?;
    let search = p.text("search").map(|s| db::like_pattern(&s));
    let users: Vec<User> = sqlx::query_as(
        "SELECT * FROM users WHERE (? IS NULL OR username LIKE ? ESCAPE '\\' OR name LIKE ? ESCAPE '\\') ORDER BY id LIMIT ? OFFSET ?",
    )
    .bind(&search)
    .bind(&search)
    .bind(&search)
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE (? IS NULL OR username LIKE ? ESCAPE '\\' OR name LIKE ? ESCAPE '\\')")
        .bind(&search)
        .bind(&search)
        .bind(&search)
        .fetch_one(&app.db)
        .await?;
    let mut items = vec![];
    for u in &users {
        items.push(admin_user_json(&app, u).await?);
    }
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

/// Administration needs a recent sign-in too: a reset link replaces anyone's credentials.
pub(crate) async fn admin_session(app: &App, headers: &HeaderMap) -> ApiResult<User> {
    let (_, u) = sudo_user(app, headers).await?;
    if !u.is_admin {
        return Err(ApiError::forbidden());
    }
    Ok(u)
}

async fn admin_create_user(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> ApiResult<Response> {
    admin_session(&app, &headers).await?;
    let p = Params::from_map(b.as_object().cloned().unwrap_or_default());
    let user = insert_user(
        &app,
        &p.req("username")?,
        &p.str("name").unwrap_or_default(),
        p.flag("is_admin")?,
        "pending",
    )
    .await?;
    let token = new_enrollment_link(&app, user.id, "invite").await?;
    Ok((StatusCode::CREATED, Json(json!({"user": admin_user_json(&app, &user).await?, "enroll_url": enroll_url(&app, &token)}))).into_response())
}

async fn admin_update_user(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let admin = admin_session(&app, &headers).await?;
    let p = Params::from_map(b.as_object().cloned().unwrap_or_default());
    let u = crate::auth::user_by_id(&app, id)
        .await?
        .ok_or_else(|| ApiError::not_found("User"))?;
    let is_admin = p.bool("is_admin")?.unwrap_or(u.is_admin);
    let state = p.str("state").unwrap_or(u.state.clone());
    if !matches!(state.as_str(), "active" | "blocked" | "pending")
        || (state == "pending" && u.state != "pending")
    {
        return Err(ApiError::param("state does not have a valid value"));
    }
    if u.id == admin.id && (!is_admin || state == "blocked") {
        return Err(ApiError::bad_request(
            "You cannot remove your own administrator access or block yourself",
        ));
    }
    sqlx::query("UPDATE users SET name = ?, is_admin = ?, state = ?, updated_at = ? WHERE id = ?")
        .bind(p.text("name").unwrap_or(u.name.clone()))
        .bind(is_admin)
        .bind(&state)
        .bind(db::now())
        .bind(id)
        .execute(&app.db)
        .await?;
    sqlx::query(
        "UPDATE namespaces SET name = (SELECT name FROM users WHERE id = ?1) WHERE user_id = ?1",
    )
    .bind(id)
    .execute(&app.db)
    .await?;
    if state == "blocked" {
        sqlx::query("DELETE FROM sessions WHERE user_id = ?")
            .bind(id)
            .execute(&app.db)
            .await?;
        crate::ci::pipeline::cancel_revoked_jobs(&app).await?;
    }
    let u = crate::auth::user_by_id(&app, id)
        .await?
        .ok_or_else(|| ApiError::not_found("User"))?;
    Ok(Json(admin_user_json(&app, &u).await?))
}

async fn admin_reset_link(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    admin_session(&app, &headers).await?;
    let u = crate::auth::user_by_id(&app, id)
        .await?
        .ok_or_else(|| ApiError::not_found("User"))?;
    let purpose = if u.state == "pending" {
        "invite"
    } else {
        "reset"
    };
    let token = new_enrollment_link(&app, u.id, purpose).await?;
    Ok(Json(json!({"enroll_url": enroll_url(&app, &token)})))
}

async fn admin_delete_user(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let admin = admin_session(&app, &headers).await?;
    if admin.id == id {
        return Err(ApiError::bad_request("You cannot delete yourself"));
    }
    let owned: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM projects p JOIN namespaces n ON n.id = p.namespace_id WHERE n.user_id = ?")
        .bind(id)
        .fetch_one(&app.db)
        .await?;
    if owned > 0 {
        return Err(ApiError::conflict(
            "The user owns projects; delete or transfer them first",
        ));
    }
    // Authored content would lose its author: keep it consistent by refusing.
    let authored: i64 = sqlx::query_scalar(
        "SELECT (SELECT COUNT(*) FROM issues WHERE author_id = ?1) + (SELECT COUNT(*) FROM merge_requests WHERE author_id = ?1) + (SELECT COUNT(*) FROM notes WHERE author_id = ?1 AND system = 0)",
    )
    .bind(id)
    .fetch_one(&app.db)
    .await?;
    if authored > 0 {
        return Err(ApiError::conflict(
            "The user authored issues, merge requests or comments; block the account instead",
        ));
    }
    sqlx::query("DELETE FROM notes WHERE author_id = ?")
        .bind(id)
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM todos WHERE author_id = ?")
        .bind(id)
        .execute(&app.db)
        .await?;
    crate::ci::pipeline::cancel_user_jobs(&app, id).await?;
    let mut tx = app.db.begin().await?;
    let name: Option<String> =
        sqlx::query_scalar("DELETE FROM users WHERE id = ? RETURNING username")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let name = name.ok_or_else(|| ApiError::not_found("User"))?;
    // Web commits name their author by username: a stranger who signs up must not inherit them.
    sqlx::query("INSERT OR IGNORE INTO deleted_usernames (username, deleted_at) VALUES (?,?)")
        .bind(name)
        .bind(db::now())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    crate::api::identity::drop_signature_cache(&app).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn admin_settings(State(app): State<AppState>, auth: Auth) -> ApiResult<Json<Value>> {
    session_only(&auth)?;
    auth.admin()?;
    Ok(Json(json!({
        "registration_open": crate::auth::routes::registration_open(&app).await, "version": format!("{} (GitLab API {})", crate::REVISION, crate::VERSION),
        "external_url": app.cfg.external_url, "limits": crate::config::describe(&app.cfg),
        "ci": {"default_job_timeout": app.cfg.default_job_timeout, "default_artifact_expiry": app.cfg.default_artifact_expiry},
        "oidc_providers": app.cfg.oidc.iter().map(|p| json!({"name": p.name, "issuer": p.issuer, "auto_create": p.auto_create})).collect::<Vec<_>>(),
    })))
}

async fn admin_update_settings(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    admin_session(&app, &headers).await?;
    if let Some(open) = b["registration_open"].as_bool() {
        sqlx::query("INSERT INTO instance_settings (key, value) VALUES ('registration_open', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
            .bind(open.to_string())
            .execute(&app.db)
            .await?;
    }
    Ok(Json(
        json!({"registration_open": crate::auth::routes::registration_open(&app).await}),
    ))
}

// ---- Webhook history ----

async fn deliveries(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, hook_id)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    crate::api::projects::load_hook(&app, ctx.id(), hook_id).await?;
    let page = p.page()?;
    type Delivery = (
        i64,
        String,
        String,
        Option<i64>,
        Option<String>,
        Option<i64>,
        String,
        String,
        Option<String>,
    );
    let rows: Vec<Delivery> = sqlx::query_as(
        "SELECT id, event, url, response_status, error, duration_ms, created_at, request_body, response_body FROM webhook_deliveries WHERE webhook_id = ? ORDER BY id DESC LIMIT ? OFFSET ?",
    )
    .bind(hook_id)
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM webhook_deliveries WHERE webhook_id = ?")
            .bind(hook_id)
            .fetch_one(&app.db)
            .await?;
    let items = rows
        .into_iter()
        .map(|r| {
            json!({"id": r.0, "event": r.1, "url": r.2, "response_status": r.3, "error": r.4, "duration_ms": r.5, "created_at": r.6,
                   "request_body": r.7, "response_body": r.8})
        })
        .collect();
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

async fn test_hook(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, hook_id)): Path<(String, i64)>,
    p: Params,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &id).await?;
    ctx.require(MAINTAINER)?;
    let user = ctx.user()?.clone();
    crate::api::projects::load_hook(&app, ctx.id(), hook_id).await?;
    let trigger = p.str("trigger").unwrap_or_else(|| "push_events".into());
    let (event, body) = match trigger.as_str() {
        "push_events" | "tag_push_events" => {
            let tag = trigger == "tag_push_events";
            let (refname, sha) = {
                let b = ctx.project.default_branch.clone().unwrap_or_default();
                let r = app
                    .repos
                    .with(app.cfg.repo_path(ctx.id()), move |r| {
                        if tag {
                            Ok(crate::git::repo::tags(r)?
                                .into_iter()
                                .last()
                                .map(|t| (format!("refs/tags/{}", t.name), t.target)))
                        } else {
                            Ok(
                                crate::git::repo::resolve_commit(r, &format!("refs/heads/{b}"))
                                    .map(|c| (format!("refs/heads/{b}"), c.to_string())),
                            )
                        }
                    })
                    .await?;
                r.ok_or_else(|| {
                    ApiError::bad_request(
                        "Ensure the project has at least one commit (and a tag for tag events)",
                    )
                })?
            };
            let u = crate::git::hooks::RefUpdate {
                old: crate::git::cmd::ZERO_SHA.into(),
                new: sha,
                refname,
                force: false,
            };
            (
                if tag { "Tag Push Hook" } else { "Push Hook" },
                crate::webhooks::push_payload(&app, &ctx.project, Some(&user), &u).await?,
            )
        }
        "issues_events" => {
            let id: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM issues WHERE project_id = ? ORDER BY id DESC LIMIT 1",
            )
            .bind(ctx.id())
            .fetch_optional(&app.db)
            .await?;
            let id = id.ok_or_else(|| ApiError::bad_request("Ensure the project has issues"))?;
            (
                "Issue Hook",
                crate::webhooks::issue_payload(&app, &ctx.project, id, Some(&user), "open")
                    .await?
                    .unwrap_or(Value::Null),
            )
        }
        "merge_requests_events" => {
            let id: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM merge_requests WHERE project_id = ? ORDER BY id DESC LIMIT 1",
            )
            .bind(ctx.id())
            .fetch_optional(&app.db)
            .await?;
            let id =
                id.ok_or_else(|| ApiError::bad_request("Ensure the project has merge requests"))?;
            (
                "Merge Request Hook",
                crate::webhooks::mr_payload(&app, &ctx.project, id, Some(&user), "open")
                    .await?
                    .unwrap_or(Value::Null),
            )
        }
        "note_events" | "pipeline_events" | "job_events" | "releases_events"
        | "deployment_events" | "wiki_page_events" => {
            return Err(ApiError::bad_request(format!(
                "A test {trigger} delivery needs a real event: trigger one in the project"
            )));
        }
        _ => return Err(ApiError::param("trigger does not have a valid value")),
    };
    crate::queue::enqueue(
        &app,
        "webhook",
        json!({"hook_id": hook_id, "project_id": ctx.id(), "event": event, "body": body}),
        0,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(json!({"message": "201 Created"}))).into_response())
}

// ---- Uploaded files ----

async fn serve_upload(
    app: &App,
    auth: &Auth,
    project_id_or_path: &str,
    secret: &str,
    filename: &str,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(app, auth, project_id_or_path).await?;
    if !secret.chars().all(|c| c.is_ascii_hexdigit())
        || filename.contains('/')
        || filename.starts_with('.')
    {
        return Err(ApiError::not_found("File"));
    }
    let row: Option<(String, i64)> =
        sqlx::query_as("SELECT filename, size FROM uploads WHERE project_id = ? AND secret = ?")
            .bind(ctx.id())
            .bind(secret)
            .fetch_optional(&app.db)
            .await?;
    let Some((name, size)) = row.filter(|r| r.0 == filename) else {
        return Err(ApiError::not_found("File"));
    };
    let path = crate::api::projects::upload_dir(app, ctx.id(), secret).join(&name);
    let f = tokio::fs::File::open(&path)
        .await
        .map_err(|_| ApiError::not_found("File"))?;
    let mime = mime_guess::from_path(&name).first();
    let image = mime
        .as_ref()
        .is_some_and(|m| m.type_() == "image" && m.subtype() != "svg");
    let mut r = Response::new(Body::from_stream(tokio_util::io::ReaderStream::new(f)));
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&if image {
            mime.unwrap().to_string()
        } else {
            "application/octet-stream".into()
        })
        .unwrap(),
    );
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(size as u64));
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox; default-src 'none'"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!(
        "{}; filename=\"{name}\"",
        if image { "inline" } else { "attachment" }
    )) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(r)
}

async fn upload_by_id(
    State(app): State<AppState>,
    auth: Auth,
    Path((id, secret, filename)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    serve_upload(&app, &auth, &id, &secret, &filename).await
}

async fn upload_by_path(
    State(app): State<AppState>,
    auth: Auth,
    Path((ns, project, secret, filename)): Path<(String, String, String, String)>,
) -> ApiResult<Response> {
    serve_upload(&app, &auth, &format!("{ns}/{project}"), &secret, &filename).await
}

async fn release_download(
    State(app): State<AppState>,
    auth: Auth,
    Path((ns, project, tag, path)): Path<(String, String, String, String)>,
) -> ApiResult<Response> {
    let ctx = perm::project_ctx(&app, &auth, &format!("{ns}/{project}")).await?;
    let url: Option<String> = sqlx::query_scalar(
        "SELECT l.url FROM release_links l JOIN releases r ON r.id = l.release_id WHERE r.project_id = ? AND r.tag_name = ? AND l.filepath = ?",
    )
    .bind(ctx.id())
    .bind(&tag)
    .bind(format!("/{path}"))
    .fetch_optional(&app.db)
    .await?;
    let url = url.ok_or_else(|| ApiError::not_found("Link"))?;
    Ok(Redirect::to(&url).into_response())
}
