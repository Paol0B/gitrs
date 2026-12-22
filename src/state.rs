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
    /// Git processes whose pace a client decides, per client (see `git::cmd::client_permit`).
    pub git_clients: Mutex<HashMap<String, Arc<Semaphore>>>,
    /// Long history scans, so that they never take every git process.
    pub scan_sem: Arc<Semaphore>,
    pub repos: Arc<crate::git::repo::RepoCache>,
    pub http: reqwest::Client,
    pub queue_wake: Notify,
    pub trace_lock: tokio::sync::Mutex<()>,
    /// Bumped whenever keys or emails change: see `api::identity::verify`.
    pub signature_epoch: std::sync::atomic::AtomicU64,
    pub mcp_calls: crate::mcp::CallLimiter,
}

impl App {
    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.cfg.external_url, path)
    }
}

/// Short-lived protocol state (OPAQUE logins, WebAuthn ceremonies, OIDC redirects). What anonymous
/// visitors can start is kept apart from the ceremonies of users (`webauthn`, keyed by user).
#[derive(Default)]
pub struct Ephemeral {
    pub opaque_login: TtlMap<String, crate::auth::opaque::PendingLogin>,
    pub webauthn: TtlMap<String, crate::auth::webauthn::Pending>,
    pub passkey_login: TtlMap<String, crate::auth::webauthn::Pending>,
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
        if m.len() >= self.cap {
            m.retain(|_, (exp, _)| *exp > now);
        }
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

/// Attempt limiter, in memory, bounded. Guesses of a password are counted per address and per
/// (account, address), so that nobody can lock an account for its owner; guesses of a second
/// factor, which need the password first, are counted per account.
#[derive(Default)]
pub struct RateLimiter {
    hits: Mutex<HashMap<Key, (Instant, u32)>>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Ip(IpAddr),
    Login(String, IpAddr),
    Mfa(i64),
    Start(IpAddr),
}

/// Whose secret an attempt guesses.
#[derive(Clone, Copy)]
pub enum Guess<'a> {
    Password(&'a str),
    SecondFactor(i64),
}

impl Guess<'_> {
    fn key(self, ip: IpAddr) -> Key {
        match self {
            Guess::Password(username) => Key::Login(username.to_lowercase(), ip),
            Guess::SecondFactor(user_id) => Key::Mfa(user_id),
        }
    }
}

const WINDOW: Duration = Duration::from_secs(600);
const MAX_PER_IP: u32 = 30;
const MAX_PER_ACCOUNT: u32 = 10;
/// Sign-in ceremonies started per address (every view of the sign-in page starts one).
const MAX_STARTS: u32 = 300;
const MAX_KEYS: usize = 50_000;

/// One client: an IPv4 address or an IPv6 /64, the smallest block a subscriber gets.
pub fn client_net(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let [a, b, c, d, ..] = v6.segments();
                IpAddr::from([a, b, c, d, 0, 0, 0, 0])
            }
        },
        v4 => v4,
    }
}

fn count(m: &HashMap<Key, (Instant, u32)>, k: &Key) -> u32 {
    match m.get(k) {
        Some((start, n)) if start.elapsed() < WINDOW => *n,
        _ => 0,
    }
}

fn bump(m: &mut HashMap<Key, (Instant, u32)>, k: Key) {
    if m.len() >= MAX_KEYS && !m.contains_key(&k) {
        m.retain(|_, (s, _)| s.elapsed() < WINDOW);
        // Still full: forget the older half, but never second-factor counters (one per user).
        if m.len() >= MAX_KEYS {
            let mut starts: Vec<Instant> = m.values().map(|(s, _)| *s).collect();
            let mid = starts.len() / 2;
            let median = *starts.select_nth_unstable(mid).1;
            m.retain(|k, (s, _)| *s > median || matches!(k, Key::Mfa(_)));
        }
    }
    let e = m.entry(k).or_insert((Instant::now(), 0));
    if e.0.elapsed() >= WINDOW {
        *e = (Instant::now(), 0);
    }
    e.1 += 1;
}

impl RateLimiter {
    /// Too many failures from this address?
    pub fn blocked(&self, ip: IpAddr) -> bool {
        count(&self.hits.lock().unwrap(), &Key::Ip(client_net(ip))) >= MAX_PER_IP
    }
    pub fn fail(&self, ip: IpAddr) {
        bump(&mut self.hits.lock().unwrap(), Key::Ip(client_net(ip)));
    }
    /// Counts a guess before it is checked, so that parallel guesses cannot pass the limit; false
    /// if the limit is reached. `success` takes it back.
    pub fn attempt(&self, ip: IpAddr, guess: Guess) -> bool {
        let ip = client_net(ip);
        let (by_ip, by_account) = (Key::Ip(ip), guess.key(ip));
        let mut m = self.hits.lock().unwrap();
        if count(&m, &by_ip) >= MAX_PER_IP || count(&m, &by_account) >= MAX_PER_ACCOUNT {
            return false;
        }
        bump(&mut m, by_ip);
        bump(&mut m, by_account);
        true
    }
    pub fn success(&self, ip: IpAddr, guess: Guess) {
        let ip = client_net(ip);
        let mut m = self.hits.lock().unwrap();
        m.remove(&guess.key(ip));
        if let Some((_, n)) = m.get_mut(&Key::Ip(ip)) {
            *n = n.saturating_sub(1);
        }
    }
    /// Would `attempt` be refused right now?
    #[cfg(test)]
    pub fn exhausted(&self, ip: IpAddr, guess: Guess) -> bool {
        let ip = client_net(ip);
        let m = self.hits.lock().unwrap();
        count(&m, &Key::Ip(ip)) >= MAX_PER_IP || count(&m, &guess.key(ip)) >= MAX_PER_ACCOUNT
    }
    /// Counts the start of a sign-in ceremony; false if this address started too many.
    pub fn start(&self, ip: IpAddr) -> bool {
        let k = Key::Start(client_net(ip));
        let mut m = self.hits.lock().unwrap();
        if count(&m, &k) >= MAX_STARTS {
            return false;
        }
        bump(&mut m, k);
        true
    }
    pub fn sweep(&self) {
        self.hits
            .lock()
            .unwrap()
            .retain(|_, (s, _)| s.elapsed() < WINDOW);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn limiter_counts_guesses_before_they_are_checked() {
        let l = RateLimiter::default();
        let (a, b) = (ip("192.0.2.1"), ip("192.0.2.2"));
        for _ in 0..MAX_PER_ACCOUNT {
            assert!(l.attempt(a, Guess::Password("Alice")));
        }
        assert!(!l.attempt(a, Guess::Password("alice")));
        assert!(
            l.attempt(b, Guess::Password("alice")),
            "a third party does not lock the owner out"
        );
        // The second factor is limited per user whatever the address, and a correct password
        // does not reset it.
        for i in 0..MAX_PER_ACCOUNT {
            assert!(l.attempt(ip(&format!("198.51.100.{i}")), Guess::SecondFactor(7)));
        }
        l.success(b, Guess::Password("alice"));
        assert!(!l.attempt(b, Guess::SecondFactor(7)));
        l.success(b, Guess::SecondFactor(7));
        assert!(l.attempt(b, Guess::SecondFactor(7)));
    }

    #[test]
    fn limiter_groups_ipv6_and_gives_back_successes() {
        let l = RateLimiter::default();
        for i in 0..MAX_PER_IP {
            assert!(!l.blocked(ip("2001:db8::1")));
            l.fail(ip(&format!("2001:db8::{i:x}:1")));
        }
        assert!(l.blocked(ip("2001:db8::ffff")), "one /64 is one client");
        assert!(!l.blocked(ip("2001:db8:0:1::1")));
        assert_eq!(client_net(ip("::ffff:192.0.2.1")), ip("192.0.2.1"));
        let nat = ip("203.0.113.1");
        for _ in 0..100 {
            assert!(l.attempt(nat, Guess::Password("u")));
            l.success(nat, Guess::Password("u"));
        }
    }

    #[test]
    fn a_full_limiter_keeps_second_factor_counters() {
        let l = RateLimiter::default();
        let a = ip("192.0.2.1");
        for _ in 0..MAX_PER_ACCOUNT {
            l.attempt(a, Guess::SecondFactor(1));
        }
        for i in 0..(MAX_KEYS as u32 + 10) {
            l.fail(IpAddr::from(i.to_be_bytes()));
        }
        assert!(l.exhausted(ip("198.51.100.1"), Guess::SecondFactor(1)));
        assert!(l.hits.lock().unwrap().len() <= MAX_KEYS);
    }
}
