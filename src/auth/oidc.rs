//! External OIDC login: authorization code + PKCE (+ nonce), identities matched on (iss, sub).

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use openidconnect::core::{CoreAuthenticationFlow, CoreClient, CoreProviderMetadata};
use openidconnect::{
    AsyncHttpClient, AuthorizationCode, ClientId, ClientSecret, CsrfToken, HttpRequest,
    HttpResponse, IssuerUrl, Nonce, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope,
    TokenResponse,
};

use crate::config::OidcProvider;
use crate::state::App;

/// Ties a sign-in to the browser that started it, so that nobody can make another browser finish
/// theirs.
pub const BROWSER_COOKIE: &str = "_gitrs_oidc";
pub const PENDING_SECS: u64 = 600;
pub const EXPIRED: &str = "login expired, try again";

pub struct PendingAuth {
    pub provider: String,
    pub verifier: PkceCodeVerifier,
    pub nonce: Nonce,
    pub redirect: String,
    pub link_user_id: Option<i64>,
    /// The browser that started the flow (`BROWSER_COOKIE`): only it may finish it.
    pub browser: String,
}

pub struct Claims {
    pub issuer: String,
    pub subject: String,
    pub preferred_username: Option<String>,
    pub name: Option<String>,
    pub email: Option<String>,
    pub email_verified: bool,
}

#[derive(Default)]
pub struct Registry {
    metadata: Mutex<HashMap<String, (Instant, CoreProviderMetadata)>>,
}

/// openidconnect HTTP client on top of our reqwest (no redirects, short timeouts).
pub struct Http(pub reqwest::Client);

#[derive(Debug)]
pub struct HttpError(String);
impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for HttpError {}

impl<'c> AsyncHttpClient<'c> for Http {
    type Error = HttpError;
    type Future = Pin<Box<dyn Future<Output = Result<HttpResponse, HttpError>> + Send + 'c>>;

    fn call(&'c self, request: HttpRequest) -> Self::Future {
        Box::pin(async move {
            let (parts, body) = request.into_parts();
            let mut req = self
                .0
                .request(parts.method, parts.uri.to_string())
                .body(body);
            for (k, v) in parts.headers.iter() {
                req = req.header(k, v);
            }
            let resp = req.send().await.map_err(|e| HttpError(e.to_string()))?;
            let status = resp.status();
            let headers = resp.headers().clone();
            let body = resp.bytes().await.map_err(|e| HttpError(e.to_string()))?;
            if body.len() > 1 << 20 {
                return Err(HttpError("response too large".into()));
            }
            let mut out = axum::http::Response::builder().status(status);
            for (k, v) in headers.iter() {
                out = out.header(k, v);
            }
            out.body(body.to_vec())
                .map_err(|e| HttpError(e.to_string()))
        })
    }
}

impl Registry {
    async fn metadata(&self, app: &App, p: &OidcProvider) -> Result<CoreProviderMetadata, String> {
        if let Some((t, m)) = self.metadata.lock().unwrap().get(&p.name)
            && t.elapsed() < Duration::from_secs(3600)
        {
            return Ok(m.clone());
        }
        let issuer = IssuerUrl::new(p.issuer.clone()).map_err(|e| e.to_string())?;
        let http = Http(app.http.clone());
        let meta = CoreProviderMetadata::discover_async(issuer, &http)
            .await
            .map_err(|e| format!("OIDC discovery failed: {e}"))?;
        self.metadata
            .lock()
            .unwrap()
            .insert(p.name.clone(), (Instant::now(), meta.clone()));
        Ok(meta)
    }
}

fn provider<'a>(app: &'a App, name: &str) -> Option<&'a OidcProvider> {
    app.cfg.oidc.iter().find(|p| p.name == name)
}

fn redirect_uri(app: &App, name: &str) -> String {
    app.url(&format!("/-/auth/oidc/{name}/callback"))
}

/// Returns the provider authorization URL and remembers the pending state.
pub async fn start(
    app: &App,
    name: &str,
    redirect: String,
    link_user_id: Option<i64>,
    browser: String,
) -> Result<String, String> {
    let p = provider(app, name).ok_or("unknown provider")?;
    let meta = app.oidc.metadata(app, p).await?;
    let client = CoreClient::from_provider_metadata(
        meta,
        ClientId::new(p.client_id.clone()),
        p.client_secret.clone().map(ClientSecret::new),
    )
    .set_redirect_uri(RedirectUrl::new(redirect_uri(app, name)).map_err(|e| e.to_string())?);
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let (url, csrf, nonce) = client
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            CsrfToken::new_random,
            Nonce::new_random,
        )
        .add_scope(Scope::new("openid".into()))
        .add_scope(Scope::new("profile".into()))
        .add_scope(Scope::new("email".into()))
        .set_pkce_challenge(challenge)
        .url();
    app.ephemeral.oidc.insert(
        csrf.secret().clone(),
        PendingAuth {
            provider: name.to_string(),
            verifier,
            nonce,
            redirect,
            link_user_id,
            browser,
        },
        Duration::from_secs(PENDING_SECS),
    );
    Ok(url.to_string())
}

/// Exchanges the code and validates the ID token.
pub async fn finish(
    app: &App,
    name: &str,
    state: &str,
    code: &str,
    browser: &str,
) -> Result<(PendingAuth, Claims), String> {
    let pending = app.ephemeral.oidc.take(&state.to_string()).ok_or(EXPIRED)?;
    if pending.provider != name {
        return Err("provider mismatch".into());
    }
    if pending.browser != browser {
        return Err(EXPIRED.into());
    }
    let p = provider(app, name).ok_or("unknown provider")?;
    let meta = app.oidc.metadata(app, p).await?;
    let client = CoreClient::from_provider_metadata(
        meta,
        ClientId::new(p.client_id.clone()),
        p.client_secret.clone().map(ClientSecret::new),
    )
    .set_redirect_uri(RedirectUrl::new(redirect_uri(app, name)).map_err(|e| e.to_string())?);
    let http = Http(app.http.clone());
    let verifier = PkceCodeVerifier::new(pending.verifier.secret().clone());
    let token = client
        .exchange_code(AuthorizationCode::new(code.to_string()))
        .map_err(|e| e.to_string())?
        .set_pkce_verifier(verifier)
        .request_async(&http)
        .await
        .map_err(|e| format!("token exchange failed: {e}"))?;
    let id_token = token.id_token().ok_or("provider returned no ID token")?;
    let claims = id_token
        .claims(&client.id_token_verifier(), &pending.nonce)
        .map_err(|e| format!("invalid ID token: {e}"))?;
    let out = Claims {
        issuer: claims.issuer().to_string(),
        subject: claims.subject().to_string(),
        preferred_username: claims.preferred_username().map(|u| u.to_string()),
        name: claims
            .name()
            .and_then(|n| n.get(None))
            .map(|n| n.to_string()),
        email: claims.email().map(|e| e.to_string()),
        email_verified: claims.email_verified().unwrap_or(false),
    };
    Ok((pending, out))
}

pub fn auto_create(app: &App, name: &str) -> bool {
    provider(app, name).is_some_and(|p| p.auto_create)
}
