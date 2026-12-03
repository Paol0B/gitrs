//! Shared application state and small bounded in-memory stores.

use std::collections::HashMap;
use std::hash::Hash;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{Notify, Semaphore};

use crate::config::Config;
use crate::crypto::MasterKey;
use crate::db::Db;

pub type AppState = Arc<App>;

pub struct App {
    pub cfg: Config,
    pub db: Db,
    pub key: MasterKey,
    pub opaque: crate::auth::opaque::OpaqueServer,
    pub webauthn: webauthn_rs::Webauthn,
    pub oidc: crate::auth::oidc::Registry,
    pub ephemeral: Ephemeral,
    pub limiter: RateLimiter,
    pub git_sem: Arc<Semaphore>,
    pub repos: Arc<crate::git::repo::RepoCache>,
    pub http: reqwest::Client,
    pub queue_wake: Notify,
    pub trace_lock: tokio::sync::Mutex<()>,
    pub mcp_calls: crate::mcp::CallLimiter,
}

impl App {
    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.cfg.external_url, path)
    }
}

/// Short-lived protocol state (OPAQUE logins, WebAuthn ceremonies, OIDC redirects).
#[derive(Default)]
pub struct Ephemeral {
    pub opaque_login: TtlMap<String, crate::auth::opaque::PendingLogin>,
    pub webauthn: TtlMap<String, crate::auth::webauthn::Pending>,
    pub oidc: TtlMap<String, crate::auth::oidc::PendingAuth>,
}

/// A HashMap with per-entry expiry and a hard size cap (oldest entries evicted).
pub struct TtlMap<K, V> {
    inner: Mutex<HashMap<K, (Instant, V)>>,
    cap: usize,
}

impl<K, V> Default for TtlMap<K, V> {
    fn default() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
            cap: 10_000,
        }
    }
}

impl<K: Eq + Hash + Clone, V> TtlMap<K, V> {
    pub fn insert(&self, k: K, v: V, ttl: Duration) {
        let mut m = self.inner.lock().unwrap();
        let now = Instant::now();
        m.retain(|_, (exp, _)| *exp > now);
        if m.len() >= self.cap
            && let Some(oldest) = m
                .iter()
                .min_by_key(|(_, (e, _))| *e)
                .map(|(k, _)| k.clone())
        {
            m.remove(&oldest);
        }
        m.insert(k, (now + ttl, v));
    }
    /// Removes and returns the entry if it has not expired (one-shot use).
    pub fn take(&self, k: &K) -> Option<V> {
        let mut m = self.inner.lock().unwrap();
        match m.remove(k) {
            Some((exp, v)) if exp > Instant::now() => Some(v),
            _ => None,
        }
    }
    pub fn sweep(&self) {
        let now = Instant::now();
        self.inner.lock().unwrap().retain(|_, (exp, _)| *exp > now);
    }
}

/// Failed-attempt limiter per IP and per account, in memory, bounded.
pub struct RateLimiter {
    hits: Mutex<HashMap<String, (Instant, u32)>>,
}

const WINDOW: Duration = Duration::from_secs(600);
const MAX_PER_IP: u32 = 30;
const MAX_PER_ACCOUNT: u32 = 10;

impl Default for RateLimiter {
    fn default() -> Self {
        Self {
            hits: Mutex::new(HashMap::new()),
        }
    }
}

impl RateLimiter {
    fn count(&self, key: &str) -> u32 {
        let m = self.hits.lock().unwrap();
        match m.get(key) {
            Some((start, n)) if start.elapsed() < WINDOW => *n,
            _ => 0,
        }
    }
    pub fn blocked(&self, ip: IpAddr, account: Option<&str>) -> bool {
        self.count(&format!("ip:{ip}")) >= MAX_PER_IP
            || account.is_some_and(|a| {
                self.count(&format!("acct:{}", a.to_lowercase())) >= MAX_PER_ACCOUNT
            })
    }
    pub fn fail(&self, ip: IpAddr, account: Option<&str>) {
        let mut m = self.hits.lock().unwrap();
        if m.len() > 50_000 {
            m.retain(|_, (s, _)| s.elapsed() < WINDOW);
            if m.len() > 50_000 {
                m.clear();
            }
        }
        let mut bump = |k: String| {
            let e = m.entry(k).or_insert((Instant::now(), 0));
            if e.0.elapsed() >= WINDOW {
                *e = (Instant::now(), 0);
            }
            e.1 += 1;
        };
        bump(format!("ip:{ip}"));
        if let Some(a) = account {
            bump(format!("acct:{}", a.to_lowercase()));
        }
    }
    pub fn success(&self, account: &str) {
        self.hits
            .lock()
            .unwrap()
            .remove(&format!("acct:{}", account.to_lowercase()));
    }
    pub fn sweep(&self) {
        self.hits
            .lock()
            .unwrap()
            .retain(|_, (s, _)| s.elapsed() < WINDOW);
    }
}
