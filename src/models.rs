//! Row types shared across modules.

use sqlx::FromRow;

#[derive(Debug, Clone, FromRow)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub name: String,
    pub public_email: Option<String>,
    pub bio: String,
    pub is_admin: bool,
    pub state: String,
    pub webauthn_uuid: String,
    pub created_at: String,
    pub last_activity_on: Option<String>,
    pub theme_id: i64,
    pub color_scheme_id: i64,
    pub color_mode_id: i64,
    pub ui_prefs: String,
    pub avatar: Option<String>,
    pub commit_email_id: Option<i64>,
    pub status_emoji: Option<String>,
    pub status_message: Option<String>,
    pub status_availability: Option<String>,
    pub status_clear_at: Option<String>,
    pub location: String,
    pub organization: String,
    pub job_title: String,
    pub website_url: String,
    pub pronouns: String,
}

/// GitLab's appearance ids (lib/gitlab/themes.rb, color_schemes.rb, color_modes.rb in 19.6),
/// then gitrs' own: theme 100 = custom colors (`ui_prefs.custom`), 101+ extra presets.
pub const THEME_IDS: &[i64] = &[
    3, 1, 4, 5, 9, 2, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112,
];
pub const COLOR_SCHEME_IDS: &[i64] = &[
    1, 2, 3, 4, 5, 7, 6, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113, 114,
];
pub const COLOR_MODE_IDS: &[i64] = &[1, 2, 3];

/// Color slots a custom theme may set.
const CUSTOM_COLORS: &[&str] = &[
    "sidebar",
    "sidebar_text",
    "topbar",
    "topbar_text",
    "accent",
    "link",
    "background",
    "surface",
    "border",
];

/// Validates a user's UI preferences object and returns it serialized, `None` if invalid.
pub fn ui_prefs(v: &serde_json::Value) -> Option<String> {
    let hex = |v: &serde_json::Value| {
        v.as_str().is_some_and(|s| {
            s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
        })
    };
    let ok = v.as_object()?.iter().all(|(k, v)| match k.as_str() {
        "custom" => v.as_object().is_some_and(|c| {
            c.iter()
                .all(|(k, v)| CUSTOM_COLORS.contains(&k.as_str()) && hex(v))
        }),
        "layout" => matches!(v.as_str(), Some("fixed" | "fluid")),
        "density" => matches!(v.as_str(), Some("comfortable" | "compact")),
        "tab_width" => v.as_i64().is_some_and(|n| (1..=12).contains(&n)),
        "font_size" => v.as_i64().is_some_and(|n| (12..=18).contains(&n)),
        _ => false,
    });
    let s = v.to_string();
    (ok && s.len() <= 2048).then_some(s)
}

impl User {
    pub fn active(&self) -> bool {
        self.state == "active"
    }
}

#[derive(Debug, Clone, FromRow)]
pub struct Project {
    pub id: i64,
    pub namespace_id: i64,
    pub path: String,
    pub name: String,
    pub description: String,
    pub visibility: String,
    pub default_branch: Option<String>,
    pub merge_method: String,
    pub squash_option: String,
    pub only_allow_merge_if_pipeline_succeeds: bool,
    pub only_allow_merge_if_all_discussions_are_resolved: bool,
    pub approvals_before_merge: i64,
    pub remove_source_branch_after_merge: bool,
    pub ci_config_path: String,
    pub created_by_id: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
    pub last_activity_at: String,
    pub avatar: Option<String>,
    pub merge_requests_author_approval: bool,
    pub reset_approvals_on_push: bool,
    pub forked_from_id: Option<i64>,
    pub import_status: String,
    pub import_error: Option<String>,
    pub lfs_enabled: bool,
    pub shared_runners_enabled: bool,
    /// Joined from the namespace: its full path and name (the user's name for personal ones).
    pub owner_username: String,
    pub owner_name: String,
    /// The user of a personal namespace, who owns its projects; None for group projects.
    pub owner_id: Option<i64>,
    pub namespace_kind: String,
    /// '/root/…/namespace/' ids (see `Namespace::traversal`).
    pub namespace_traversal: String,
    /// "Acme / Tools" for groups (names from the root down); the owner's name otherwise.
    pub namespace_full_name: String,
}

pub const PROJECT_SELECT: &str = "SELECT p.id, p.namespace_id, p.path, p.name, p.description, p.visibility, p.default_branch, \
    p.merge_method, p.squash_option, p.only_allow_merge_if_pipeline_succeeds, \
    p.only_allow_merge_if_all_discussions_are_resolved, p.approvals_before_merge, \
    p.remove_source_branch_after_merge, p.ci_config_path, p.created_by_id, p.created_at, p.updated_at, \
    p.last_activity_at, p.avatar, p.merge_requests_author_approval, p.reset_approvals_on_push, \
    p.forked_from_id, p.import_status, p.import_error, p.lfs_enabled, p.shared_runners_enabled, \
    n.full_path AS owner_username, COALESCE(nu.name, n.name) AS owner_name, n.user_id AS owner_id, \
    n.kind AS namespace_kind, n.traversal AS namespace_traversal, \
    CASE WHEN n.kind = 'group' THEN (SELECT group_concat(a.name, ' / ' ORDER BY length(a.traversal)) FROM namespaces a \
      WHERE instr(n.traversal, '/' || a.id || '/') > 0) ELSE COALESCE(nu.name, n.name) END AS namespace_full_name \
    FROM projects p JOIN namespaces n ON n.id = p.namespace_id LEFT JOIN users nu ON nu.id = n.user_id";

/// A user's personal namespace or a group (SPEC-EVOLUTIVA E6.1).
#[derive(Debug, Clone, FromRow)]
pub struct Namespace {
    pub id: i64,
    pub kind: String,
    pub parent_id: Option<i64>,
    pub path: String,
    pub name: String,
    pub full_path: String,
    /// The ids from the root down to this namespace, '/1/5/9/': groups never move, so ancestor
    /// checks are a substring test.
    pub traversal: String,
    pub user_id: Option<i64>,
    pub description: String,
    pub visibility: String,
    pub avatar: Option<String>,
    pub created_at: String,
}

impl Namespace {
    pub fn is_group(&self) -> bool {
        self.kind == "group"
    }
    /// Ids from the root down to this namespace.
    pub fn ancestors(&self) -> Vec<i64> {
        traversal_ids(&self.traversal)
    }
}

pub fn traversal_ids(t: &str) -> Vec<i64> {
    t.split('/').filter_map(|x| x.parse().ok()).collect()
}

pub const NAMESPACE_COLS: &str = "id, kind, parent_id, path, name, full_path, traversal, user_id, description, visibility, avatar, created_at";

/// Groups nest at most this deep (E6.1).
pub const MAX_GROUP_DEPTH: usize = 8;

/// Visibility levels in order, for "a child is never more visible than its parent".
pub fn visibility_rank(v: &str) -> u8 {
    match v {
        "public" => 2,
        "internal" => 1,
        _ => 0,
    }
}

impl Project {
    /// SQL condition on `labels` / `milestones` rows usable here: the project's and its groups'
    /// (`alias`: the table alias with its dot, or "").
    pub fn scope_sql(&self, alias: &str) -> String {
        let groups = self.group_ids();
        if groups.is_empty() {
            format!("{alias}project_id = {}", self.id)
        } else {
            let ids = groups
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            format!(
                "({alias}project_id = {} OR {alias}group_id IN ({ids}))",
                self.id
            )
        }
    }
    /// Full path of one of the project's groups.
    pub fn group_path(&self, group_id: i64) -> Option<String> {
        let i = traversal_ids(&self.namespace_traversal)
            .iter()
            .position(|g| *g == group_id)?;
        Some(
            self.owner_username
                .split('/')
                .take(i + 1)
                .collect::<Vec<_>>()
                .join("/"),
        )
    }
    /// Ids of the groups above the project (empty for personal projects).
    pub fn group_ids(&self) -> Vec<i64> {
        if self.namespace_kind == "group" {
            traversal_ids(&self.namespace_traversal)
        } else {
            vec![]
        }
    }
    pub fn full_path(&self) -> String {
        format!("{}/{}", self.owner_username, self.path)
    }
    pub fn full_name(&self) -> String {
        format!("{} / {}", self.namespace_full_name, self.name)
    }
}

pub const GUEST: i64 = 10;
pub const REPORTER: i64 = 20;
pub const DEVELOPER: i64 = 30;
pub const MAINTAINER: i64 = 40;
pub const OWNER: i64 = 50;

pub fn valid_access_level(l: i64) -> bool {
    matches!(l, GUEST | REPORTER | DEVELOPER | MAINTAINER | OWNER)
}

/// Usernames that would collide with top-level routes.
pub const RESERVED_NAMES: &[&str] = &[
    "-",
    ".well-known",
    "404.html",
    "422.html",
    "500.html",
    "503.html",
    "abuse_reports",
    "admin",
    "api",
    "apple-touch-icon.png",
    "assets",
    "dashboard",
    "deploy.html",
    "explore",
    "favicon.ico",
    "favicon.png",
    "files",
    "groups",
    "health_check",
    "help",
    "import",
    "jwt",
    "login",
    "logout",
    "oauth",
    "profile",
    "projects",
    "public",
    "robots.txt",
    "s",
    "search",
    "sent_notifications",
    "sitemap",
    "sitemap.xml",
    "slash-command-logo.png",
    "snippets",
    "unsubscribes",
    "uploads",
    "users",
    "v2",
    "ci",
    "static",
    "index.html",
    "manifest.json",
    "gitrs",
];

/// GitLab path rules: letters, digits, `_`, `-`, `.`; must start/end with alphanumeric; no `.git`/`.atom` suffix.
pub fn valid_path(s: &str) -> bool {
    let ok_chars = !s.is_empty()
        && s.len() <= 255
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        && s.chars()
            .last()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    ok_chars && !s.ends_with(".git") && !s.ends_with(".atom") && !s.contains("..")
}

pub fn valid_username(s: &str) -> bool {
    valid_path(s) && !RESERVED_NAMES.contains(&s.to_ascii_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert!(valid_path("my-project.rs"));
        assert!(!valid_path("-x"));
        assert!(!valid_path("x.git"));
        assert!(!valid_path("a/b"));
        assert!(!valid_username("api"));
        assert!(valid_username("alice"));
    }

    #[test]
    fn ui_prefs_validation() {
        use serde_json::json;
        let good = json!({"custom": {"sidebar": "#1F1E24", "accent": "#e24329"}, "layout": "fluid",
                          "density": "compact", "tab_width": 4, "font_size": 14});
        assert!(ui_prefs(&good).is_some());
        assert!(ui_prefs(&json!({})).is_some());
        assert!(ui_prefs(&json!({"custom": {"sidebar": "red"}})).is_none());
        assert!(ui_prefs(&json!({"custom": {"evil": "#000000"}})).is_none());
        assert!(ui_prefs(&json!({"tab_width": 0})).is_none());
        assert!(ui_prefs(&json!({"unknown": 1})).is_none());
        assert!(ui_prefs(&json!([1])).is_none());
    }
}
