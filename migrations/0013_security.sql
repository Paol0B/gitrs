-- no-transaction
-- Security audit fixes. `users`, `projects` and `namespaces` become AUTOINCREMENT, so the id of a
-- deleted row is never given out again (files on disk, queued jobs, caches and pending sign-ins
-- refer to ids); emails and signing keys lose their instance-wide "first come" uniqueness. Tables
-- are rebuilt with the same procedure as 0012.
PRAGMA foreign_keys = OFF;
BEGIN;

CREATE TABLE users_new (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    username          TEXT NOT NULL UNIQUE COLLATE NOCASE,
    name              TEXT NOT NULL,
    public_email      TEXT,
    bio               TEXT NOT NULL DEFAULT '',
    is_admin          INTEGER NOT NULL DEFAULT 0,
    state             TEXT NOT NULL DEFAULT 'active', -- active | blocked | pending (no credentials yet)
    webauthn_uuid     TEXT NOT NULL UNIQUE,
    created_at        TEXT NOT NULL,
    updated_at        TEXT NOT NULL,
    last_activity_on  TEXT,
    theme_id          INTEGER NOT NULL DEFAULT 3,
    color_scheme_id   INTEGER NOT NULL DEFAULT 1,
    color_mode_id     INTEGER NOT NULL DEFAULT 3,
    ui_prefs          TEXT NOT NULL DEFAULT '{}',
    avatar            TEXT,
    commit_email_id   INTEGER,
    status_emoji      TEXT,
    status_message    TEXT,
    status_availability TEXT, -- busy | NULL
    status_clear_at   TEXT,
    location          TEXT NOT NULL DEFAULT '',
    organization      TEXT NOT NULL DEFAULT '',
    job_title         TEXT NOT NULL DEFAULT '',
    website_url       TEXT NOT NULL DEFAULT '',
    pronouns          TEXT NOT NULL DEFAULT ''
);
INSERT INTO users_new (id, username, name, public_email, bio, is_admin, state, webauthn_uuid, created_at, updated_at,
    last_activity_on, theme_id, color_scheme_id, color_mode_id, ui_prefs, avatar, commit_email_id, status_emoji,
    status_message, status_availability, status_clear_at, location, organization, job_title, website_url, pronouns)
SELECT id, username, name, public_email, bio, is_admin, state, webauthn_uuid, created_at, updated_at,
    last_activity_on, theme_id, color_scheme_id, color_mode_id, ui_prefs, avatar, commit_email_id, status_emoji,
    status_message, status_availability, status_clear_at, location, organization, job_title, website_url, pronouns
FROM users;
DROP TABLE users;
ALTER TABLE users_new RENAME TO users;

CREATE TABLE namespaces_new (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    kind              TEXT NOT NULL,              -- user | group
    parent_id         INTEGER REFERENCES namespaces(id),
    path              TEXT NOT NULL COLLATE NOCASE,
    name              TEXT NOT NULL,
    full_path         TEXT NOT NULL UNIQUE COLLATE NOCASE,
    traversal         TEXT NOT NULL,
    user_id           INTEGER UNIQUE REFERENCES users(id) ON DELETE CASCADE, -- user namespaces
    description       TEXT NOT NULL DEFAULT '',
    visibility        TEXT NOT NULL DEFAULT 'public', -- groups: private | internal | public
    avatar            TEXT,
    milestone_iid_seq INTEGER NOT NULL DEFAULT 0,
    created_by_id     INTEGER,
    created_at        TEXT NOT NULL,
    updated_at        TEXT NOT NULL
);
INSERT INTO namespaces_new (id, kind, parent_id, path, name, full_path, traversal, user_id, description, visibility,
    avatar, milestone_iid_seq, created_by_id, created_at, updated_at)
SELECT id, kind, parent_id, path, name, full_path, traversal, user_id, description, visibility,
    avatar, milestone_iid_seq, created_by_id, created_at, updated_at
FROM namespaces;
DROP TABLE namespaces;
ALTER TABLE namespaces_new RENAME TO namespaces;
CREATE INDEX namespaces_parent ON namespaces(parent_id);

CREATE TABLE projects_new (
    id                    INTEGER PRIMARY KEY AUTOINCREMENT,
    namespace_id          INTEGER NOT NULL REFERENCES namespaces(id),
    path                  TEXT NOT NULL COLLATE NOCASE,
    name                  TEXT NOT NULL,
    description           TEXT NOT NULL DEFAULT '',
    visibility            TEXT NOT NULL DEFAULT 'private', -- private | internal | public
    default_branch        TEXT,
    merge_method          TEXT NOT NULL DEFAULT 'merge', -- merge | ff
    squash_option         TEXT NOT NULL DEFAULT 'default_off', -- never | always | default_on | default_off
    only_allow_merge_if_pipeline_succeeds              INTEGER NOT NULL DEFAULT 0,
    only_allow_merge_if_all_discussions_are_resolved   INTEGER NOT NULL DEFAULT 0,
    approvals_before_merge                             INTEGER NOT NULL DEFAULT 0,
    remove_source_branch_after_merge                   INTEGER NOT NULL DEFAULT 1,
    ci_config_path        TEXT NOT NULL DEFAULT '.gitlab-ci.yml',
    issue_iid_seq         INTEGER NOT NULL DEFAULT 0,
    mr_iid_seq            INTEGER NOT NULL DEFAULT 0,
    pipeline_iid_seq      INTEGER NOT NULL DEFAULT 0,
    milestone_iid_seq     INTEGER NOT NULL DEFAULT 0,
    created_by_id         INTEGER,
    created_at            TEXT NOT NULL,
    updated_at            TEXT NOT NULL,
    last_activity_at      TEXT NOT NULL,
    avatar                TEXT,
    merge_requests_author_approval INTEGER NOT NULL DEFAULT 0,
    reset_approvals_on_push        INTEGER NOT NULL DEFAULT 1,
    forked_from_id        INTEGER REFERENCES projects(id) ON DELETE SET NULL,
    import_status         TEXT NOT NULL DEFAULT 'none', -- none | scheduled | started | finished | failed
    import_error          TEXT,
    lfs_enabled           INTEGER NOT NULL DEFAULT 1,
    pull_mirror_url       TEXT,
    pull_mirror_credentials BLOB,
    pull_mirror_enabled   INTEGER NOT NULL DEFAULT 0,
    pull_mirror_trigger_builds INTEGER NOT NULL DEFAULT 0,
    pull_mirror_only_protected INTEGER NOT NULL DEFAULT 0,
    pull_mirror_status    TEXT NOT NULL DEFAULT 'none',
    pull_mirror_last_update_at TEXT,
    pull_mirror_last_successful_at TEXT,
    pull_mirror_last_error TEXT,
    pull_mirror_user_id   INTEGER, -- who configured it: the mirror stops when they lose Maintainer
    deployment_iid_seq    INTEGER NOT NULL DEFAULT 0,
    shared_runners_enabled INTEGER NOT NULL DEFAULT 1,
    UNIQUE (namespace_id, path)
);
-- Nobody recorded who configured a mirror: the owner of a personal project, else the creator.
INSERT INTO projects_new (id, namespace_id, path, name, description, visibility, default_branch, merge_method, squash_option,
    only_allow_merge_if_pipeline_succeeds, only_allow_merge_if_all_discussions_are_resolved, approvals_before_merge,
    remove_source_branch_after_merge, ci_config_path, issue_iid_seq, mr_iid_seq, pipeline_iid_seq, milestone_iid_seq,
    created_by_id, created_at, updated_at, last_activity_at, avatar, merge_requests_author_approval, reset_approvals_on_push,
    forked_from_id, import_status, import_error, lfs_enabled, pull_mirror_url, pull_mirror_credentials, pull_mirror_enabled,
    pull_mirror_trigger_builds, pull_mirror_only_protected, pull_mirror_status, pull_mirror_last_update_at,
    pull_mirror_last_successful_at, pull_mirror_last_error, pull_mirror_user_id, deployment_iid_seq, shared_runners_enabled)
SELECT p.id, p.namespace_id, p.path, p.name, p.description, p.visibility, p.default_branch, p.merge_method, p.squash_option,
    p.only_allow_merge_if_pipeline_succeeds, p.only_allow_merge_if_all_discussions_are_resolved, p.approvals_before_merge,
    p.remove_source_branch_after_merge, p.ci_config_path, p.issue_iid_seq, p.mr_iid_seq, p.pipeline_iid_seq, p.milestone_iid_seq,
    p.created_by_id, p.created_at, p.updated_at, p.last_activity_at, p.avatar, p.merge_requests_author_approval,
    p.reset_approvals_on_push, p.forked_from_id, p.import_status, p.import_error, p.lfs_enabled, p.pull_mirror_url,
    p.pull_mirror_credentials, p.pull_mirror_enabled, p.pull_mirror_trigger_builds, p.pull_mirror_only_protected,
    p.pull_mirror_status, p.pull_mirror_last_update_at, p.pull_mirror_last_successful_at, p.pull_mirror_last_error,
    CASE WHEN p.pull_mirror_url IS NOT NULL THEN COALESCE(n.user_id, p.created_by_id) END,
    p.deployment_iid_seq, p.shared_runners_enabled
FROM projects p JOIN namespaces n ON n.id = p.namespace_id;
DROP TABLE projects;
ALTER TABLE projects_new RENAME TO projects;
CREATE INDEX projects_forked_from ON projects(forked_from_id);

-- Ids of projects whose files are still waiting to be deleted are not given out either.
INSERT INTO sqlite_sequence (name, seq)
SELECT 'projects', 0 WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = 'projects');
UPDATE sqlite_sequence SET seq = MAX(seq, COALESCE((SELECT MAX(CAST(json_extract(payload, '$.project_id') AS INTEGER))
    FROM background_jobs WHERE kind = 'delete_project'), 0)) WHERE name = 'projects';

-- Emails: an address belongs to the user who confirmed it, not to the first who typed it.
CREATE TABLE user_emails_new (
    id           INTEGER PRIMARY KEY,
    user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    email        TEXT NOT NULL COLLATE NOCASE,
    confirmed_at TEXT, -- only confirmed addresses attribute commits
    created_at   TEXT NOT NULL,
    UNIQUE (user_id, email)
);
-- 0008 took the free-form public emails of 1.0 as confirmed. Only those of administrators (who can
-- confirm any address) and those an identity provider verified stay so; the others wait for an
-- administrator or a sign-in with a verified claim.
INSERT INTO user_emails_new (id, user_id, email, confirmed_at, created_at)
SELECT e.id, e.user_id, e.email,
    CASE WHEN e.confirmed_at = e.created_at
      AND CAST(strftime('%s', e.created_at) AS INTEGER) <= (SELECT CAST(strftime('%s', installed_on) AS INTEGER) FROM _sqlx_migrations WHERE version = 8)
      AND NOT EXISTS (SELECT 1 FROM users u WHERE u.id = e.user_id AND u.is_admin = 1)
      AND NOT EXISTS (SELECT 1 FROM oidc_identities o WHERE o.user_id = e.user_id AND o.email = e.email COLLATE NOCASE)
    THEN NULL ELSE e.confirmed_at END,
    e.created_at
FROM user_emails e;
DROP TABLE user_emails;
ALTER TABLE user_emails_new RENAME TO user_emails;
CREATE INDEX user_emails_user ON user_emails(user_id);
CREATE UNIQUE INDEX user_emails_confirmed ON user_emails(email) WHERE confirmed_at IS NOT NULL;

-- Signing keys: public keys are public, so registering one proves nothing and must not stop its
-- holder from registering it too. A signature counts for the user whose email the commit carries.
CREATE TABLE user_ssh_keys_new (
    id           INTEGER PRIMARY KEY,
    user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    title        TEXT NOT NULL,
    key          TEXT NOT NULL,
    fingerprint  TEXT NOT NULL, -- SHA256:...
    usage_type   TEXT NOT NULL DEFAULT 'signing',
    expires_at   TEXT,
    created_at   TEXT NOT NULL,
    last_used_at TEXT,
    UNIQUE (fingerprint, user_id)
);
INSERT INTO user_ssh_keys_new (id, user_id, title, key, fingerprint, usage_type, expires_at, created_at, last_used_at)
SELECT id, user_id, title, key, fingerprint, usage_type, expires_at, created_at, last_used_at FROM user_ssh_keys;
DROP TABLE user_ssh_keys;
ALTER TABLE user_ssh_keys_new RENAME TO user_ssh_keys;
CREATE INDEX user_ssh_keys_user ON user_ssh_keys(user_id);

CREATE TABLE user_gpg_keys_new (
    id            INTEGER PRIMARY KEY,
    user_id       INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    key           TEXT NOT NULL,
    primary_keyid TEXT NOT NULL, -- 16 hex digits
    fingerprint   TEXT NOT NULL,
    emails        TEXT NOT NULL DEFAULT '[]', -- JSON: emails of the key's user ids
    created_at    TEXT NOT NULL,
    UNIQUE (fingerprint, user_id)
);
INSERT INTO user_gpg_keys_new (id, user_id, key, primary_keyid, fingerprint, emails, created_at)
SELECT id, user_id, key, primary_keyid, fingerprint, emails, created_at FROM user_gpg_keys;
DROP TABLE user_gpg_keys;
ALTER TABLE user_gpg_keys_new RENAME TO user_gpg_keys;
CREATE INDEX user_gpg_keys_user ON user_gpg_keys(user_id);

DELETE FROM commit_signatures;

-- The last sign-in or re-authentication of a session: credential changes need a recent one.
ALTER TABLE sessions ADD COLUMN reauth_at TEXT;

-- Recovery codes belong to a second factor: drop those left behind by a deleted passkey.
DELETE FROM recovery_codes WHERE NOT EXISTS (SELECT 1 FROM totp_secrets t WHERE t.user_id = recovery_codes.user_id AND t.enabled = 1)
    AND NOT EXISTS (SELECT 1 FROM webauthn_credentials c WHERE c.user_id = recovery_codes.user_id);

-- Mirrors and runners act for the user who set them up, as long as that user keeps the role.
ALTER TABLE remote_mirrors ADD COLUMN created_by_id INTEGER;
UPDATE remote_mirrors SET created_by_id = (SELECT COALESCE(n.user_id, p.created_by_id) FROM projects p
    JOIN namespaces n ON n.id = p.namespace_id WHERE p.id = remote_mirrors.project_id);
ALTER TABLE runner_projects ADD COLUMN created_by_id INTEGER;
UPDATE runner_projects SET created_by_id = (SELECT created_by_id FROM runners WHERE id = runner_projects.runner_id);
ALTER TABLE runner_namespaces ADD COLUMN created_by_id INTEGER;
UPDATE runner_namespaces SET created_by_id = (SELECT created_by_id FROM runners WHERE id = runner_namespaces.runner_id);

-- Approval rules that name a deleted group.
CREATE TRIGGER namespaces_approval_rules_cleanup AFTER DELETE ON namespaces BEGIN
    DELETE FROM approval_rule_groups WHERE group_id = OLD.id;
END;
DELETE FROM approval_rule_groups WHERE group_id NOT IN (SELECT id FROM namespaces);

COMMIT;
PRAGMA foreign_keys = ON;
