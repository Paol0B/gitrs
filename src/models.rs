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
    pub owner_id: i64,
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
    /// Joined from users.
    pub owner_username: String,
    pub owner_name: String,
}

pub const PROJECT_SELECT: &str = "SELECT p.id, p.owner_id, p.path, p.name, p.description, p.visibility, p.default_branch, \
    p.merge_method, p.squash_option, p.only_allow_merge_if_pipeline_succeeds, \
    p.only_allow_merge_if_all_discussions_are_resolved, p.approvals_before_merge, \
    p.remove_source_branch_after_merge, p.ci_config_path, p.created_by_id, p.created_at, p.updated_at, \
    p.last_activity_at, p.avatar, u.username AS owner_username, u.name AS owner_name \
    FROM projects p JOIN users u ON u.id = p.owner_id";

impl Project {
    pub fn full_path(&self) -> String {
        format!("{}/{}", self.owner_username, self.path)
    }
    pub fn full_name(&self) -> String {
        format!("{} / {}", self.owner_name, self.name)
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
