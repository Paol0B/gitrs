//! Passkeys / WebAuthn: second factor and passwordless (discoverable) login.

use serde_json::{Value, json};
use webauthn_rs::prelude::*;

use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::models::User;
use crate::state::App;

pub enum Pending {
    Register {
        user_id: i64,
        name: String,
        state: PasskeyRegistration,
    },
    Mfa {
        user_id: i64,
        state: PasskeyAuthentication,
    },
    Login {
        state: DiscoverableAuthentication,
    },
}

pub fn build(cfg: &crate::config::Config) -> Result<Webauthn, String> {
    let origin = Url::parse(&cfg.external_url).map_err(|e| e.to_string())?;
    WebauthnBuilder::new(cfg.rp_id(), &origin)
        .map_err(|e| format!("webauthn: {e:?}"))?
        .rp_name("gitrs")
        .build()
        .map_err(|e| format!("webauthn: {e:?}"))
}

#[derive(sqlx::FromRow)]
struct CredRow {
    id: i64,
    passkey: String,
}

async fn passkeys(app: &App, user_id: i64) -> ApiResult<Vec<(i64, Passkey)>> {
    let rows: Vec<CredRow> =
        sqlx::query_as("SELECT id, passkey FROM webauthn_credentials WHERE user_id = ?")
            .bind(user_id)
            .fetch_all(&app.db)
            .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| serde_json::from_str(&r.passkey).ok().map(|p| (r.id, p)))
        .collect())
}

pub async fn has_passkeys(app: &App, user_id: i64) -> ApiResult<bool> {
    let (n,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM webauthn_credentials WHERE user_id = ?")
            .bind(user_id)
            .fetch_one(&app.db)
            .await?;
    Ok(n > 0)
}

fn uuid_of(user: &User) -> ApiResult<Uuid> {
    Uuid::parse_str(&user.webauthn_uuid).map_err(ApiError::internal)
}

fn wa_err(e: WebauthnError) -> ApiError {
    ApiError::bad_request(format!("WebAuthn: {e}"))
}

/// Ceremony state is keyed per user (`reg:<id>`, `mfa:<id>`): one ceremony at a time per user.
pub async fn register_start(app: &App, user: &User, name: String) -> ApiResult<Value> {
    let existing: Vec<CredentialID> = passkeys(app, user.id)
        .await?
        .iter()
        .map(|(_, p)| p.cred_id().clone())
        .collect();
    let (ccr, state) = app
        .webauthn
        .start_passkey_registration(uuid_of(user)?, &user.username, &user.name, Some(existing))
        .map_err(wa_err)?;
    app.ephemeral.webauthn.insert(
        format!("reg:{}", user.id),
        Pending::Register {
            user_id: user.id,
            name,
            state,
        },
        std::time::Duration::from_secs(300),
    );
    let mut v = serde_json::to_value(ccr).map_err(ApiError::internal)?;
    // Ask for a discoverable credential so it can be used for passwordless login.
    if let Some(sel) = v
        .pointer_mut("/publicKey/authenticatorSelection")
        .and_then(Value::as_object_mut)
    {
        sel.insert("residentKey".into(), json!("required"));
        sel.insert("requireResidentKey".into(), json!(true));
    }
    Ok(v)
}

pub async fn register_finish(app: &App, user: &User, cred: Value) -> ApiResult<Value> {
    let Some(Pending::Register {
        user_id,
        name,
        state,
    }) = app.ephemeral.webauthn.take(&format!("reg:{}", user.id))
    else {
        return Err(ApiError::bad_request("WebAuthn ceremony expired"));
    };
    if user_id != user.id {
        return Err(ApiError::forbidden());
    }
    let cred: RegisterPublicKeyCredential =
        serde_json::from_value(cred).map_err(|_| ApiError::bad_request("invalid credential"))?;
    let pk = app
        .webauthn
        .finish_passkey_registration(&cred, &state)
        .map_err(wa_err)?;
    let now = db::now();
    let name = if name.trim().is_empty() {
        "Passkey".to_string()
    } else {
        name.trim().chars().take(100).collect()
    };
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO webauthn_credentials (user_id, cred_id, name, passkey, created_at) VALUES (?,?,?,?,?) RETURNING id",
    )
    .bind(user.id)
    .bind(AsRef::<[u8]>::as_ref(pk.cred_id()).to_vec())
    .bind(&name)
    .bind(serde_json::to_string(&pk).map_err(ApiError::internal)?)
    .bind(&now)
    .fetch_one(&app.db)
    .await?;
    Ok(json!({"id": id, "name": name, "created_at": now, "last_used_at": null}))
}

pub async fn mfa_start(app: &App, user_id: i64) -> ApiResult<Value> {
    let creds: Vec<Passkey> = passkeys(app, user_id)
        .await?
        .into_iter()
        .map(|(_, p)| p)
        .collect();
    if creds.is_empty() {
        return Err(ApiError::bad_request("No passkeys registered"));
    }
    let (rcr, state) = app
        .webauthn
        .start_passkey_authentication(&creds)
        .map_err(wa_err)?;
    app.ephemeral.webauthn.insert(
        format!("mfa:{user_id}"),
        Pending::Mfa { user_id, state },
        std::time::Duration::from_secs(300),
    );
    serde_json::to_value(rcr).map_err(ApiError::internal)
}

pub async fn mfa_finish(app: &App, user_id: i64, cred: Value) -> ApiResult<bool> {
    let Some(Pending::Mfa {
        user_id: uid,
        state,
    }) = app.ephemeral.webauthn.take(&format!("mfa:{user_id}"))
    else {
        return Ok(false);
    };
    if uid != user_id {
        return Ok(false);
    }
    let cred: PublicKeyCredential =
        serde_json::from_value(cred).map_err(|_| ApiError::bad_request("invalid credential"))?;
    let Ok(res) = app.webauthn.finish_passkey_authentication(&cred, &state) else {
        return Ok(false);
    };
    update_used(app, user_id, &res).await?;
    Ok(true)
}

async fn update_used(app: &App, user_id: i64, res: &AuthenticationResult) -> ApiResult<()> {
    for (id, mut pk) in passkeys(app, user_id).await? {
        if pk.cred_id() == res.cred_id() {
            pk.update_credential(res);
            sqlx::query(
                "UPDATE webauthn_credentials SET passkey = ?, last_used_at = ? WHERE id = ?",
            )
            .bind(serde_json::to_string(&pk).map_err(ApiError::internal)?)
            .bind(db::now())
            .bind(id)
            .execute(&app.db)
            .await?;
        }
    }
    Ok(())
}

pub fn login_start(app: &App) -> ApiResult<(String, Value)> {
    let (rcr, state) = app
        .webauthn
        .start_discoverable_authentication()
        .map_err(wa_err)?;
    let id = crate::crypto::b64url(&crate::crypto::random_bytes::<16>());
    app.ephemeral.passkey_login.insert(
        id.clone(),
        Pending::Login { state },
        std::time::Duration::from_secs(300),
    );
    Ok((id, serde_json::to_value(rcr).map_err(ApiError::internal)?))
}

/// Passwordless login: returns the authenticated user.
pub async fn login_finish(app: &App, ceremony: &str, cred: Value) -> ApiResult<Option<User>> {
    let Some(Pending::Login { state }) = app.ephemeral.passkey_login.take(&ceremony.to_string())
    else {
        return Ok(None);
    };
    let cred: PublicKeyCredential =
        serde_json::from_value(cred).map_err(|_| ApiError::bad_request("invalid credential"))?;
    let Ok((uuid, cred_id)) = app.webauthn.identify_discoverable_authentication(&cred) else {
        return Ok(None);
    };
    let user: Option<User> = sqlx::query_as("SELECT * FROM users WHERE webauthn_uuid = ?")
        .bind(uuid.to_string())
        .fetch_optional(&app.db)
        .await?;
    let Some(user) = user else { return Ok(None) };
    if !user.active() {
        return Ok(None);
    }
    let Some((_, pk)) = passkeys(app, user.id)
        .await?
        .into_iter()
        .find(|(_, p)| AsRef::<[u8]>::as_ref(p.cred_id()) == cred_id)
    else {
        return Ok(None);
    };
    let Ok(res) = app
        .webauthn
        .finish_discoverable_authentication_v2(&cred, state, &pk)
    else {
        return Ok(None);
    };
    update_used(app, user.id, &res).await?;
    Ok(Some(user))
}
