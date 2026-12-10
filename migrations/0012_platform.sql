-- no-transaction
-- 2.0 (SPEC-EVOLUTIVA §11): groups and subgroups, wiki events, snippets, packages, container registry.
-- `projects`, `labels` and `milestones` get new keys, so they are rebuilt with SQLite's documented
-- procedure (foreign keys off outside a transaction, copy, drop, rename): hence `no-transaction`.
PRAGMA foreign_keys = OFF;
BEGIN;

-- Users and groups share one path space. `traversal` lists the ids from the root down to the
-- namespace itself ('/1/5/9/'), so ancestor checks need no recursion; groups never move.
CREATE TABLE namespaces (
    id                INTEGER PRIMARY KEY,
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
CREATE INDEX namespaces_parent ON namespaces(parent_id);
-- Existing personal namespaces keep the ids the API exposed until now (the user ids).
INSERT INTO namespaces (id, kind, path, name, full_path, traversal, user_id, created_at, updated_at)
SELECT id, 'user', username, name, username, '/' || id || '/', id, created_at, updated_at FROM users;

CREATE TABLE group_members (
    namespace_id   INTEGER NOT NULL REFERENCES namespaces(id) ON DELETE CASCADE,
    user_id        INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    access_level   INTEGER NOT NULL,
    expires_at     TEXT,
    created_by_id  INTEGER,
    created_at     TEXT NOT NULL,
    PRIMARY KEY (namespace_id, user_id)
);
CREATE INDEX group_members_user ON group_members(user_id);

-- projects: `namespace_id` replaces `owner_id` (the owner of a personal project is the user of
-- its namespace).
CREATE TABLE projects_new (
    id                    INTEGER PRIMARY KEY,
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
    deployment_iid_seq    INTEGER NOT NULL DEFAULT 0,
    shared_runners_enabled INTEGER NOT NULL DEFAULT 1,
    UNIQUE (namespace_id, path)
);
INSERT INTO projects_new (id, namespace_id, path, name, description, visibility, default_branch, merge_method, squash_option,
    only_allow_merge_if_pipeline_succeeds, only_allow_merge_if_all_discussions_are_resolved, approvals_before_merge,
    remove_source_branch_after_merge, ci_config_path, issue_iid_seq, mr_iid_seq, pipeline_iid_seq, milestone_iid_seq,
    created_by_id, created_at, updated_at, last_activity_at, avatar, merge_requests_author_approval, reset_approvals_on_push,
    forked_from_id, import_status, import_error, lfs_enabled, pull_mirror_url, pull_mirror_credentials, pull_mirror_enabled,
    pull_mirror_trigger_builds, pull_mirror_only_protected, pull_mirror_status, pull_mirror_last_update_at,
    pull_mirror_last_successful_at, pull_mirror_last_error, deployment_iid_seq, shared_runners_enabled)
SELECT p.id, n.id, p.path, p.name, p.description, p.visibility, p.default_branch, p.merge_method, p.squash_option,
    p.only_allow_merge_if_pipeline_succeeds, p.only_allow_merge_if_all_discussions_are_resolved, p.approvals_before_merge,
    p.remove_source_branch_after_merge, p.ci_config_path, p.issue_iid_seq, p.mr_iid_seq, p.pipeline_iid_seq, p.milestone_iid_seq,
    COALESCE(p.created_by_id, p.owner_id), p.created_at, p.updated_at, p.last_activity_at, p.avatar, p.merge_requests_author_approval,
    p.reset_approvals_on_push, p.forked_from_id, p.import_status, p.import_error, p.lfs_enabled, p.pull_mirror_url,
    p.pull_mirror_credentials, p.pull_mirror_enabled, p.pull_mirror_trigger_builds, p.pull_mirror_only_protected,
    p.pull_mirror_status, p.pull_mirror_last_update_at, p.pull_mirror_last_successful_at, p.pull_mirror_last_error,
    p.deployment_iid_seq, p.shared_runners_enabled
FROM projects p JOIN namespaces n ON n.user_id = p.owner_id;
DROP TABLE projects;
ALTER TABLE projects_new RENAME TO projects;
CREATE INDEX projects_forked_from ON projects(forked_from_id);

-- Labels and milestones of a group are usable in every project below it.
CREATE TABLE labels_new (
    id           INTEGER PRIMARY KEY,
    project_id   INTEGER REFERENCES projects(id) ON DELETE CASCADE,
    group_id     INTEGER REFERENCES namespaces(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    color        TEXT NOT NULL,
    description  TEXT,
    priority     INTEGER,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL,
    CHECK ((project_id IS NULL) != (group_id IS NULL)),
    UNIQUE (project_id, name),
    UNIQUE (group_id, name)
);
INSERT INTO labels_new (id, project_id, name, color, description, priority, created_at, updated_at)
SELECT id, project_id, name, color, description, priority, created_at, updated_at FROM labels;
DROP TABLE labels;
ALTER TABLE labels_new RENAME TO labels;

CREATE TABLE milestones_new (
    id           INTEGER PRIMARY KEY,
    project_id   INTEGER REFERENCES projects(id) ON DELETE CASCADE,
    group_id     INTEGER REFERENCES namespaces(id) ON DELETE CASCADE,
    iid          INTEGER NOT NULL,
    title        TEXT NOT NULL,
    description  TEXT NOT NULL DEFAULT '',
    state        TEXT NOT NULL DEFAULT 'active', -- active | closed
    due_date     TEXT,
    start_date   TEXT,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL,
    CHECK ((project_id IS NULL) != (group_id IS NULL)),
    UNIQUE (project_id, title),
    UNIQUE (project_id, iid),
    UNIQUE (group_id, title),
    UNIQUE (group_id, iid)
);
INSERT INTO milestones_new (id, project_id, iid, title, description, state, due_date, start_date, created_at, updated_at)
SELECT id, project_id, iid, title, description, state, due_date, start_date, created_at, updated_at FROM milestones;
DROP TABLE milestones;
ALTER TABLE milestones_new RENAME TO milestones;

-- CI variables inherited by the projects below a group; group runners.
CREATE TABLE group_variables (
    id             INTEGER PRIMARY KEY,
    namespace_id   INTEGER NOT NULL REFERENCES namespaces(id) ON DELETE CASCADE,
    key            TEXT NOT NULL,
    value_enc      BLOB NOT NULL,
    variable_type  TEXT NOT NULL DEFAULT 'env_var', -- env_var | file
    protected      INTEGER NOT NULL DEFAULT 0,
    masked         INTEGER NOT NULL DEFAULT 0,
    raw            INTEGER NOT NULL DEFAULT 0,
    description    TEXT,
    UNIQUE (namespace_id, key)
);
CREATE TABLE runner_namespaces (
    runner_id    INTEGER NOT NULL REFERENCES runners(id) ON DELETE CASCADE,
    namespace_id INTEGER NOT NULL REFERENCES namespaces(id) ON DELETE CASCADE,
    created_at   TEXT NOT NULL,
    PRIMARY KEY (runner_id, namespace_id)
);

ALTER TABLE webhooks ADD COLUMN wiki_page_events INTEGER NOT NULL DEFAULT 0;

-- Snippets live in the database (at most 10 files of 1 MiB): no git repository, no clone.
CREATE TABLE snippets (
    id           INTEGER PRIMARY KEY,
    project_id   INTEGER REFERENCES projects(id) ON DELETE CASCADE, -- NULL: personal snippet
    author_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    title        TEXT NOT NULL,
    description  TEXT NOT NULL DEFAULT '',
    visibility   TEXT NOT NULL DEFAULT 'private', -- private | internal | public
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL
);
CREATE INDEX snippets_project ON snippets(project_id);
CREATE INDEX snippets_author ON snippets(author_id);
CREATE TABLE snippet_files (
    snippet_id   INTEGER NOT NULL REFERENCES snippets(id) ON DELETE CASCADE,
    position     INTEGER NOT NULL,
    path         TEXT NOT NULL,
    content      BLOB NOT NULL,
    PRIMARY KEY (snippet_id, path)
);

-- Packages: files in /data/packages/<project_id>/<package_file_id>.
CREATE TABLE packages (
    id            INTEGER PRIMARY KEY,
    project_id    INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    package_type  TEXT NOT NULL,                 -- generic | npm | nuget | cargo
    name          TEXT NOT NULL,
    version       TEXT NOT NULL,
    status        TEXT NOT NULL DEFAULT 'default', -- default | hidden (cargo yank)
    metadata      TEXT NOT NULL DEFAULT '{}',    -- format specific: npm version manifest, nuspec fields, cargo index line
    created_by_id INTEGER,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL,
    UNIQUE (project_id, package_type, name, version)
);
CREATE INDEX packages_type_name ON packages(package_type, name);
CREATE TABLE package_files (
    id           INTEGER PRIMARY KEY,
    package_id   INTEGER NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
    project_id   INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    file_name    TEXT NOT NULL,
    size         INTEGER NOT NULL,
    file_sha256  TEXT NOT NULL,
    file_sha1    TEXT,
    file_md5     TEXT,
    created_at   TEXT NOT NULL
);
CREATE INDEX package_files_package ON package_files(package_id);
CREATE TABLE package_tags (                      -- npm dist-tags
    project_id   INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    package_type TEXT NOT NULL,
    name         TEXT NOT NULL,
    tag          TEXT NOT NULL,
    package_id   INTEGER NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
    PRIMARY KEY (project_id, package_type, name, tag)
);

-- Container registry (OCI distribution). Blobs are content addressed in /data/registry/blobs and
-- shared between repositories; a repository may read the blobs linked to it.
CREATE TABLE registry_repositories (
    id          INTEGER PRIMARY KEY,
    project_id  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,                     -- '' for the project's own image
    created_at  TEXT NOT NULL,
    UNIQUE (project_id, name)
);
CREATE TABLE registry_blobs (
    digest             TEXT PRIMARY KEY,
    size               INTEGER NOT NULL,
    created_at         TEXT NOT NULL,
    unreferenced_since TEXT                        -- set by the cleanup job; deleted 24 h later
);
CREATE TABLE registry_repository_blobs (
    repository_id INTEGER NOT NULL REFERENCES registry_repositories(id) ON DELETE CASCADE,
    digest        TEXT NOT NULL REFERENCES registry_blobs(digest) ON DELETE CASCADE,
    PRIMARY KEY (repository_id, digest)
);
CREATE INDEX registry_repository_blobs_digest ON registry_repository_blobs(digest);
CREATE TABLE registry_manifests (
    id            INTEGER PRIMARY KEY,
    repository_id INTEGER NOT NULL REFERENCES registry_repositories(id) ON DELETE CASCADE,
    digest        TEXT NOT NULL,
    media_type    TEXT NOT NULL,
    content       BLOB NOT NULL,
    total_size    INTEGER NOT NULL DEFAULT 0,
    created_at    TEXT NOT NULL,
    UNIQUE (repository_id, digest)
);
CREATE TABLE registry_manifest_refs (            -- config, layers and child manifests
    manifest_id INTEGER NOT NULL REFERENCES registry_manifests(id) ON DELETE CASCADE,
    digest      TEXT NOT NULL,
    PRIMARY KEY (manifest_id, digest)
);
CREATE INDEX registry_manifest_refs_digest ON registry_manifest_refs(digest);
CREATE TABLE registry_tags (
    repository_id INTEGER NOT NULL REFERENCES registry_repositories(id) ON DELETE CASCADE,
    name          TEXT NOT NULL,
    manifest_id   INTEGER NOT NULL REFERENCES registry_manifests(id) ON DELETE CASCADE,
    updated_at    TEXT NOT NULL,
    PRIMARY KEY (repository_id, name)
);
CREATE TABLE registry_uploads (
    uuid          TEXT PRIMARY KEY,
    repository_id INTEGER NOT NULL REFERENCES registry_repositories(id) ON DELETE CASCADE,
    size          INTEGER NOT NULL DEFAULT 0,
    created_at    TEXT NOT NULL
);

COMMIT;
PRAGMA foreign_keys = ON;
