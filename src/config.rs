//! Configuration: one TOML file, every key overridable by `GITRS_<KEY>` env vars
//! (nesting with `__`, e.g. `GITRS_LIMITS__MAX_PUSH_SIZE=2GiB`, `GITRS_OIDC__KC__ISSUER=...`).

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use anyhow_lite::{Context, Result, bail};

pub mod anyhow_lite {
    //! Tiny error helper for startup code (config/CLI), so we don't pull `anyhow`.
    pub type Result<T> = std::result::Result<T, String>;
    pub trait Context<T> {
        fn context(self, msg: impl std::fmt::Display) -> Result<T>;
    }
    impl<T, E: std::fmt::Display> Context<T> for std::result::Result<T, E> {
        fn context(self, msg: impl std::fmt::Display) -> Result<T> {
            self.map_err(|e| format!("{msg}: {e}"))
        }
    }
    impl<T> Context<T> for Option<T> {
        fn context(self, msg: impl std::fmt::Display) -> Result<T> {
            self.ok_or_else(|| msg.to_string())
        }
    }
    macro_rules! bail {
        ($($t:tt)*) => { return Err(format!($($t)*)) };
    }
    pub(crate) use bail;
}

#[derive(Debug, Clone)]
pub struct OidcProvider {
    pub name: String,
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub auto_create: bool,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub external_url: String,
    pub host: String,
    pub listen: SocketAddr,
    pub data_dir: PathBuf,
    /// The hook socket (see `socket_for`).
    pub socket: PathBuf,
    pub trusted_proxies: Vec<(IpAddr, u8)>,
    pub registration_open: bool,
    pub oidc: Vec<OidcProvider>,
    pub workers: usize,
    pub max_git_processes: usize,
    pub max_push_size: u64,
    pub max_artifact_size: u64,
    pub max_upload_size: u64,
    pub max_job_log_size: u64,
    pub max_blob_render_size: u64,
    pub max_diff_files: usize,
    pub max_diff_lines: usize,
    pub max_diff_file_size: u64,
    pub default_job_timeout: u64,
    pub default_artifact_expiry: u64,
    pub allow_local_network: bool,
    pub mcp_enabled: bool,
    /// `identity.auto_confirm_emails`: commit emails are confirmed when added (E2.1).
    pub auto_confirm_emails: bool,
    /// `search.code_timeout` (seconds).
    pub code_search_timeout: u64,
    pub lfs_enabled: bool,
    pub max_lfs_object_size: u64,
    /// `limits.max_junit_size`: a gzip JUnit report (E5.2).
    pub max_junit_size: u64,
    /// `mirrors.min_interval` (seconds) between pull mirror updates.
    pub mirror_interval: u64,
    /// `groups.creation`: who creates top-level groups, every user (`users`) or `admins` (E6.1).
    pub groups_admins_only: bool,
    pub packages_enabled: bool,
    pub registry_enabled: bool,
    pub max_package_size: u64,
    pub max_registry_blob_size: u64,
    /// `limits.max_registry_project_size`: images of a project, uploads in progress included.
    pub max_registry_project_size: u64,
    pub mcp_max_calls_per_minute: u32,
    pub mcp_audit_retention: u64,
}

impl Config {
    pub fn load(path: Option<&str>) -> Result<Config> {
        let mut table = toml::Table::new();
        let path = path
            .map(str::to_string)
            .or_else(|| std::env::var("GITRS_CONFIG").ok());
        if let Some(p) = &path {
            let text = std::fs::read_to_string(p).context(format!("reading config {p}"))?;
            table = text
                .parse::<toml::Table>()
                .context(format!("parsing config {p}"))?;
        }
        for (k, v) in std::env::vars() {
            let Some(rest) = k.strip_prefix("GITRS_") else {
                continue;
            };
            if rest == "CONFIG" || rest.is_empty() {
                continue;
            }
            let parts: Vec<String> = rest.split("__").map(|s| s.to_ascii_lowercase()).collect();
            insert_path(&mut table, &parts, toml::Value::String(v));
        }
        Self::from_table(&table)
    }

    pub fn from_table(t: &toml::Table) -> Result<Config> {
        let r = Reader(t);
        let external_url = r.str("external_url").context("external_url is required")?;
        let external_url = external_url.trim_end_matches('/').to_string();
        let parsed = url::Url::parse(&external_url).context("external_url is not a valid URL")?;
        if parsed.scheme() != "https" {
            bail!("external_url must be https:// (WebAuthn and Secure cookies require HTTPS)");
        }
        if parsed.path() != "/" && !parsed.path().is_empty() {
            bail!("external_url must not contain a path");
        }
        let host = parsed
            .host_str()
            .context("external_url has no host")?
            .to_string();
        let listen = r.str("listen").unwrap_or_else(|| "0.0.0.0:8080".into());
        let listen: SocketAddr = listen.parse().context("listen")?;
        let mut trusted_proxies = Vec::new();
        for p in r.list("trusted_proxies") {
            trusted_proxies.push(parse_cidr(&p).context(format!("trusted_proxies: {p}"))?);
        }
        let mut oidc = Vec::new();
        if let Some(toml::Value::Table(providers)) = t.get("oidc") {
            for (name, v) in providers {
                let toml::Value::Table(p) = v else {
                    bail!("oidc.{name} must be a table")
                };
                let pr = Reader(p);
                let client_secret = match pr.str("client_secret_file") {
                    Some(f) => Some(
                        std::fs::read_to_string(&f)
                            .context(format!("oidc.{name}.client_secret_file"))?
                            .trim()
                            .to_string(),
                    ),
                    None => None,
                };
                oidc.push(OidcProvider {
                    name: name.clone(),
                    issuer: pr
                        .str("issuer")
                        .context(format!("oidc.{name}.issuer is required"))?,
                    client_id: pr
                        .str("client_id")
                        .context(format!("oidc.{name}.client_id is required"))?,
                    client_secret,
                    auto_create: pr.bool("auto_create")?.unwrap_or(false),
                });
            }
        }
        let data_dir = PathBuf::from(r.str("data_dir").unwrap_or_else(|| "/data".into()));
        Ok(Config {
            external_url,
            host,
            listen,
            socket: socket_for(&data_dir),
            data_dir,
            trusted_proxies,
            registration_open: r.bool("registration.open")?.unwrap_or(false),
            oidc,
            workers: r.num("workers")?.unwrap_or(2).max(1) as usize,
            max_git_processes: r.num("limits.max_git_processes")?.unwrap_or(4).max(1) as usize,
            max_push_size: r.size("limits.max_push_size")?.unwrap_or(1 << 30),
            max_artifact_size: r.size("limits.max_artifact_size")?.unwrap_or(100 << 20),
            max_upload_size: r.size("limits.max_upload_size")?.unwrap_or(100 << 20),
            max_job_log_size: r.size("limits.max_job_log_size")?.unwrap_or(16 << 20),
            max_blob_render_size: r.size("limits.max_blob_render_size")?.unwrap_or(1 << 20),
            max_diff_files: r.num("limits.max_diff_files")?.unwrap_or(300) as usize,
            max_diff_lines: r.num("limits.max_diff_lines")?.unwrap_or(5000) as usize,
            max_diff_file_size: r.size("limits.max_diff_file_size")?.unwrap_or(500 << 10),
            default_job_timeout: r.duration("ci.default_job_timeout")?.unwrap_or(3600),
            default_artifact_expiry: r
                .duration("ci.default_artifact_expiry")?
                .unwrap_or(30 * 86400),
            // One SSRF switch for webhooks, mirrors and `include:remote` (`webhooks.` is the 1.0 name).
            allow_local_network: match r.bool("outbound.allow_local_network")? {
                Some(b) => b,
                None => r.bool("webhooks.allow_local_network")?.unwrap_or(false),
            },
            mcp_enabled: r.bool("mcp.enabled")?.unwrap_or(false),
            auto_confirm_emails: r.bool("identity.auto_confirm_emails")?.unwrap_or(false),
            code_search_timeout: r.duration("search.code_timeout")?.unwrap_or(10).max(1),
            lfs_enabled: r.bool("lfs.enabled")?.unwrap_or(true),
            max_lfs_object_size: r.size("limits.max_lfs_object_size")?.unwrap_or(2 << 30),
            max_junit_size: r.size("limits.max_junit_size")?.unwrap_or(10 << 20),
            mirror_interval: r.duration("mirrors.min_interval")?.unwrap_or(1800).max(60),
            groups_admins_only: match r.str("groups.creation").as_deref() {
                None | Some("users") => false,
                Some("admins") => true,
                Some(o) => bail!("groups.creation must be users or admins, not {o}"),
            },
            packages_enabled: r.bool("packages.enabled")?.unwrap_or(true),
            registry_enabled: r.bool("registry.enabled")?.unwrap_or(true),
            max_package_size: r.size("limits.max_package_size")?.unwrap_or(512 << 20),
            max_registry_blob_size: r.size("limits.max_registry_blob_size")?.unwrap_or(2 << 30),
            max_registry_project_size: r
                .size("limits.max_registry_project_size")?
                .unwrap_or(50 << 30),
            mcp_max_calls_per_minute: r.num("mcp.max_calls_per_minute")?.unwrap_or(120).max(1)
                as u32,
            mcp_audit_retention: r.duration("mcp.audit_retention")?.unwrap_or(90 * 86400),
        })
    }

    pub fn repos_dir(&self) -> PathBuf {
        self.data_dir.join("repos")
    }
    pub fn repo_path(&self, project_id: i64) -> PathBuf {
        self.repos_dir().join(format!("{project_id}.git"))
    }
    pub fn wiki_path(&self, project_id: i64) -> PathBuf {
        self.repos_dir().join(format!("{project_id}.wiki.git"))
    }
    /// The directory made for the socket when it is not in `data_dir`.
    pub fn socket_dir(&self) -> Option<&Path> {
        self.socket.parent().filter(|d| *d != self.data_dir)
    }
    pub fn hooks_dir(&self) -> PathBuf {
        self.data_dir.join("hooks")
    }
    pub fn rp_id(&self) -> &str {
        &self.host
    }
    pub fn is_trusted_proxy(&self, ip: IpAddr) -> bool {
        self.trusted_proxies
            .iter()
            .any(|(net, bits)| ip_in(ip, *net, *bits))
    }
}

/// Unix socket paths are limited to ~107 bytes, so with a long `data_dir` the hook socket goes to a
/// directory of its own under the system temp dir. Its name is random and `git::hooks::serve`
/// creates it (0700), so no other local user can have made it first.
fn socket_for(data_dir: &Path) -> PathBuf {
    let p = data_dir.join("gitrs.sock");
    if p.as_os_str().len() < 100 {
        return p;
    }
    std::env::temp_dir()
        .join(format!("gitrs-{}", crate::crypto::random_alnum(16)))
        .join("gitrs.sock")
}

fn insert_path(t: &mut toml::Table, parts: &[String], v: toml::Value) {
    // `registration__open` and also flat `REGISTRATION_OPEN`-style keys are not split: only `__` nests.
    if parts.len() == 1 {
        t.insert(parts[0].clone(), v);
        return;
    }
    let entry = t
        .entry(parts[0].clone())
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    if !entry.is_table() {
        *entry = toml::Value::Table(toml::Table::new());
    }
    if let toml::Value::Table(sub) = entry {
        insert_path(sub, &parts[1..], v);
    }
}

struct Reader<'a>(&'a toml::Table);

impl Reader<'_> {
    fn get(&self, path: &str) -> Option<&toml::Value> {
        let mut cur = self.0;
        let parts: Vec<&str> = path.split('.').collect();
        for (i, p) in parts.iter().enumerate() {
            let v = cur.get(*p)?;
            if i == parts.len() - 1 {
                return Some(v);
            }
            cur = v.as_table()?;
        }
        None
    }
    fn str(&self, path: &str) -> Option<String> {
        match self.get(path)? {
            toml::Value::String(s) => Some(s.clone()),
            other => Some(other.to_string()),
        }
    }
    fn list(&self, path: &str) -> Vec<String> {
        match self.get(path) {
            Some(toml::Value::Array(a)) => a
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            Some(toml::Value::String(s)) => s
                .split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect(),
            _ => vec![],
        }
    }
    fn bool(&self, path: &str) -> Result<Option<bool>> {
        match self.get(path) {
            None => Ok(None),
            Some(toml::Value::Boolean(b)) => Ok(Some(*b)),
            Some(toml::Value::String(s)) => match s.to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" => Ok(Some(true)),
                "false" | "0" | "no" => Ok(Some(false)),
                _ => bail!("{path}: expected a boolean, got {s:?}"),
            },
            Some(v) => bail!("{path}: expected a boolean, got {v}"),
        }
    }
    fn num(&self, path: &str) -> Result<Option<u64>> {
        match self.get(path) {
            None => Ok(None),
            Some(toml::Value::Integer(i)) if *i >= 0 => Ok(Some(*i as u64)),
            Some(toml::Value::String(s)) => s.trim().parse().map(Some).context(path),
            Some(v) => bail!("{path}: expected a number, got {v}"),
        }
    }
    fn size(&self, path: &str) -> Result<Option<u64>> {
        match self.get(path) {
            None => Ok(None),
            Some(toml::Value::Integer(i)) if *i >= 0 => Ok(Some(*i as u64)),
            Some(toml::Value::String(s)) => parse_size(s)
                .map(Some)
                .context(format!("{path}: invalid size {s:?}")),
            Some(v) => bail!("{path}: expected a size, got {v}"),
        }
    }
    fn duration(&self, path: &str) -> Result<Option<u64>> {
        match self.get(path) {
            None => Ok(None),
            Some(toml::Value::Integer(i)) if *i >= 0 => Ok(Some(*i as u64)),
            Some(toml::Value::String(s)) => parse_duration(s)
                .map(Some)
                .context(format!("{path}: invalid duration {s:?}")),
            Some(v) => bail!("{path}: expected a duration, got {v}"),
        }
    }
}

/// "1GiB", "100MiB", "500KiB", "1GB", "1024" → bytes.
pub fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim();
    let split = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (n, unit) = s.split_at(split);
    let n: u64 = n.parse().ok()?;
    let mult: u64 = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" => 1000,
        "kib" => 1 << 10,
        "m" | "mb" => 1_000_000,
        "mib" => 1 << 20,
        "g" | "gb" => 1_000_000_000,
        "gib" => 1 << 30,
        "t" | "tb" => 1_000_000_000_000,
        "tib" => 1 << 40,
        _ => return None,
    };
    n.checked_mul(mult)
}

/// "90s", "15m", "1h", "30d", "2w", "3600" → seconds.
pub fn parse_duration(s: &str) -> Option<u64> {
    let s = s.trim();
    let split = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (n, unit) = s.split_at(split);
    let n: u64 = n.parse().ok()?;
    let mult = match unit.trim() {
        "" | "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        "w" => 7 * 86400,
        _ => return None,
    };
    n.checked_mul(mult)
}

fn parse_cidr(s: &str) -> Option<(IpAddr, u8)> {
    let (ip, bits) = match s.split_once('/') {
        Some((ip, b)) => (ip.parse::<IpAddr>().ok()?, b.parse::<u8>().ok()?),
        None => {
            let ip: IpAddr = s.parse().ok()?;
            (ip, if ip.is_ipv4() { 32 } else { 128 })
        }
    };
    let max = if ip.is_ipv4() { 32 } else { 128 };
    (bits <= max).then_some((ip, bits))
}

fn ip_in(ip: IpAddr, net: IpAddr, bits: u8) -> bool {
    let ip = match (ip, net) {
        (IpAddr::V6(v6), IpAddr::V4(_)) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        _ => ip,
    };
    match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let mask = if bits == 0 {
                0
            } else {
                u32::MAX << (32 - bits as u32)
            };
            u32::from(a) & mask == u32::from(b) & mask
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let mask = if bits == 0 {
                0
            } else {
                u128::MAX << (128 - bits as u32)
            };
            u128::from(a) & mask == u128::from(b) & mask
        }
        _ => false,
    }
}

/// Public snapshot of limits for the admin page.
pub fn describe(c: &Config) -> BTreeMap<&'static str, serde_json::Value> {
    use serde_json::json;
    BTreeMap::from([
        ("max_git_processes", json!(c.max_git_processes)),
        ("max_push_size", json!(c.max_push_size)),
        ("max_artifact_size", json!(c.max_artifact_size)),
        ("max_upload_size", json!(c.max_upload_size)),
        ("max_job_log_size", json!(c.max_job_log_size)),
        ("max_blob_render_size", json!(c.max_blob_render_size)),
        ("default_job_timeout", json!(c.default_job_timeout)),
        ("default_artifact_expiry", json!(c.default_artifact_expiry)),
        ("allow_local_network", json!(c.allow_local_network)),
        ("max_lfs_object_size", json!(c.max_lfs_object_size)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_durations_cidrs() {
        assert_eq!(parse_size("1GiB"), Some(1 << 30));
        assert_eq!(parse_size("100MiB"), Some(100 << 20));
        assert_eq!(parse_size("12"), Some(12));
        assert_eq!(parse_size("x"), None);
        assert_eq!(parse_duration("1h"), Some(3600));
        assert_eq!(parse_duration("30d"), Some(2_592_000));
        assert!(ip_in(
            "10.1.2.3".parse().unwrap(),
            "10.0.0.0".parse().unwrap(),
            8
        ));
        assert!(!ip_in(
            "11.1.2.3".parse().unwrap(),
            "10.0.0.0".parse().unwrap(),
            8
        ));
        assert!(ip_in(
            "::ffff:127.0.0.1".parse().unwrap(),
            "127.0.0.1".parse().unwrap(),
            32
        ));
    }

    #[test]
    fn requires_https_and_reads_nested() {
        let t: toml::Table = "external_url='http://x'".parse().unwrap();
        assert!(Config::from_table(&t).is_err());
        let t: toml::Table = "external_url='https://git.example.com/'\n[limits]\nmax_push_size='2GiB'\n[registration]\nopen=true"
            .parse()
            .unwrap();
        let c = Config::from_table(&t).unwrap();
        assert_eq!(c.external_url, "https://git.example.com");
        assert_eq!(c.max_push_size, 2 << 30);
        assert!(c.registration_open);
        assert_eq!(c.workers, 2);
    }
}
