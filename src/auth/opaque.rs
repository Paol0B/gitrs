//! OPAQUE (RFC 9807) server side, parameters identical to @serenity-kit/opaque 1.1.0:
//! Ristretto255 OPRF, TripleDH(Ristretto255, SHA-512), base64url without padding, no context,
//! no custom identifiers. Argon2id stretching runs only in the browser.

use opaque_ke::ciphersuite::CipherSuite;
use opaque_ke::{
    CredentialFinalization, CredentialRequest, Identifiers, RegistrationRequest,
    RegistrationUpload, Ristretto255, ServerLogin, ServerLoginParameters, ServerRegistration,
    ServerSetup, TripleDh,
};
use rand::rngs::OsRng;

use crate::crypto::{b64url, b64url_decode};
use crate::db::Db;

pub struct Suite;

impl CipherSuite for Suite {
    type OprfCs = Ristretto255;
    type KeyExchange = TripleDh<Ristretto255, sha2::Sha512>;
    // The key-stretching function is only evaluated by the client; the server never calls it.
    type Ksf = opaque_ke::ksf::Identity;
}

pub struct OpaqueServer {
    setup: ServerSetup<Suite>,
}

pub struct PendingLogin {
    pub state: ServerLogin<Suite>,
    /// The user and the password record the login was started against.
    pub user: Option<(i64, Vec<u8>)>,
    pub username: String,
}

fn params() -> ServerLoginParameters<'static, 'static> {
    ServerLoginParameters {
        context: None,
        identifiers: Identifiers {
            client: None,
            server: None,
        },
    }
}

impl OpaqueServer {
    /// Loads the persisted server setup (encrypted with the master key) or creates it.
    pub async fn load(db: &Db, key: &crate::crypto::MasterKey) -> Result<Self, String> {
        let row: Option<(Vec<u8>,)> = sqlx::query_as(
            "SELECT value_enc FROM server_secrets WHERE name = 'opaque_server_setup'",
        )
        .fetch_optional(db)
        .await
        .map_err(|e| e.to_string())?;
        if let Some((enc,)) = row {
            let bytes = key
                .decrypt(&enc)
                .ok_or("cannot decrypt OPAQUE server setup: wrong master.key?")?;
            let setup = ServerSetup::<Suite>::deserialize(&bytes)
                .map_err(|e| format!("OPAQUE server setup: {e:?}"))?;
            return Ok(Self { setup });
        }
        let setup = ServerSetup::<Suite>::new(&mut OsRng);
        sqlx::query(
            "INSERT INTO server_secrets (name, value_enc) VALUES ('opaque_server_setup', ?)",
        )
        .bind(key.encrypt(&setup.serialize()))
        .execute(db)
        .await
        .map_err(|e| e.to_string())?;
        Ok(Self { setup })
    }

    /// Registration step 1: returns the base64url registration response.
    pub fn register_start(
        &self,
        user_identifier: &str,
        request_b64: &str,
    ) -> Result<String, String> {
        let req = b64url_decode(request_b64).ok_or("invalid registrationRequest")?;
        let req = RegistrationRequest::<Suite>::deserialize(&req)
            .map_err(|_| "invalid registrationRequest")?;
        let res = ServerRegistration::<Suite>::start(&self.setup, req, user_identifier.as_bytes())
            .map_err(|_| "registration failed")?;
        Ok(b64url(&res.message.serialize()))
    }

    /// Registration step 2: validates the upload and returns the record bytes to store.
    pub fn register_finish(&self, record_b64: &str) -> Result<Vec<u8>, String> {
        let bytes = b64url_decode(record_b64).ok_or("invalid registrationRecord")?;
        let upload = RegistrationUpload::<Suite>::deserialize(&bytes)
            .map_err(|_| "invalid registrationRecord")?;
        Ok(ServerRegistration::<Suite>::finish(upload)
            .serialize()
            .to_vec())
    }

    /// Login step 1. `record = None` produces a fake response indistinguishable from a real one.
    pub fn login_start(
        &self,
        user_identifier: &str,
        record: Option<&[u8]>,
        request_b64: &str,
    ) -> Result<(ServerLogin<Suite>, String), String> {
        let req = b64url_decode(request_b64).ok_or("invalid startLoginRequest")?;
        let req = CredentialRequest::<Suite>::deserialize(&req)
            .map_err(|_| "invalid startLoginRequest")?;
        let record = record.and_then(|r| ServerRegistration::<Suite>::deserialize(r).ok());
        let res = ServerLogin::start(
            &mut OsRng,
            &self.setup,
            record,
            req,
            user_identifier.as_bytes(),
            params(),
        )
        .map_err(|_| "login failed")?;
        Ok((res.state, b64url(&res.message.serialize())))
    }

    /// Login step 2: returns the session key on success.
    pub fn login_finish(state: ServerLogin<Suite>, finish_b64: &str) -> Result<Vec<u8>, String> {
        let bytes = b64url_decode(finish_b64).ok_or("invalid finishLoginRequest")?;
        let fin = CredentialFinalization::<Suite>::deserialize(&bytes)
            .map_err(|_| "invalid finishLoginRequest")?;
        let res = state.finish(fin, params()).map_err(|_| "login failed")?;
        Ok(res.session_key.to_vec())
    }
}

/// Key confirmation sent back to the browser: HMAC-SHA256(session_key, label).
pub fn server_confirmation(session_key: &[u8]) -> String {
    b64url(&crate::crypto::hmac_sha256(
        session_key,
        b"gitrs-login-confirmation",
    ))
}
