-- gitrs schema v1. Timestamps are ISO 8601 UTC strings with milliseconds ("2026-12-02T10:00:00.000Z").

CREATE TABLE users (
    id                INTEGER PRIMARY KEY,
    username          TEXT NOT NULL UNIQUE COLLATE NOCASE,
    name              TEXT NOT NULL,
    public_email      TEXT,
    bio               TEXT NOT NULL DEFAULT '',
    is_admin          INTEGER NOT NULL DEFAULT 0,
    state             TEXT NOT NULL DEFAULT 'active', -- active | blocked | pending (no credentials yet)
    webauthn_uuid     TEXT NOT NULL UNIQUE,
    created_at        TEXT NOT NULL,
    updated_at        TEXT NOT NULL,
    last_activity_on  TEXT
);

CREATE TABLE opaque_records (
    user_id     INTEGER PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    record      BLOB NOT NULL,
    created_at  TEXT NOT NULL
);

CREATE TABLE webauthn_credentials (
    id            INTEGER PRIMARY KEY,
    user_id       INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    cred_id       BLOB NOT NULL UNIQUE,
    name          TEXT NOT NULL,
    passkey       TEXT NOT NULL, -- serialized webauthn_rs Passkey (public key material only)
    created_at    TEXT NOT NULL,
    last_used_at  TEXT
);
CREATE INDEX webauthn_credentials_user ON webauthn_credentials(user_id);

CREATE TABLE totp_secrets (
    user_id         INTEGER PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    secret_enc      BLOB NOT NULL,
    enabled         INTEGER NOT NULL DEFAULT 0,
    last_used_step  INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL
);

CREATE TABLE recovery_codes (
    id         INTEGER PRIMARY KEY,
    user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    code_hash  BLOB NOT NULL,
    used_at    TEXT
);
CREATE INDEX recovery_codes_user ON recovery_codes(user_id);

CREATE TABLE oidc_identities (
    id          INTEGER PRIMARY KEY,
    user_id     INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    provider    TEXT NOT NULL,
    issuer      TEXT NOT NULL,
    subject     TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    UNIQUE (issuer, subject)
);

CREATE TABLE sessions (
    id            INTEGER PRIMARY KEY,
    token_hash    BLOB NOT NULL UNIQUE,
    user_id       INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    stage         TEXT NOT NULL, -- mfa | full
    created_at    TEXT NOT NULL,
    expires_at    TEXT NOT NULL,
    last_seen_at  TEXT NOT NULL,
    ip            TEXT,
    user_agent    TEXT
);
CREATE INDEX sessions_user ON sessions(user_id);

CREATE TABLE personal_access_tokens (
    id            INTEGER PRIMARY KEY,
    user_id       INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name          TEXT NOT NULL,
    token_hash    BLOB NOT NULL UNIQUE,
    scopes        TEXT NOT NULL, -- JSON array
    revoked       INTEGER NOT NULL DEFAULT 0,
    expires_at    TEXT, -- YYYY-MM-DD
    created_at    TEXT NOT NULL,
    last_used_at  TEXT
);
CREATE INDEX pat_user ON personal_access_tokens(user_id);

CREATE TABLE enrollment_links (
    id          INTEGER PRIMARY KEY,
    user_id     INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_hash  BLOB NOT NULL UNIQUE,
    purpose     TEXT NOT NULL, -- first_admin | invite | reset | signup
    expires_at  TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    used_at     TEXT
);

CREATE TABLE instance_settings (
    key    TEXT PRIMARY KEY,
    value  TEXT NOT NULL
);

CREATE TABLE server_secrets (
    name       TEXT PRIMARY KEY,
    value_enc  BLOB NOT NULL
);

CREATE TABLE projects (
    id                    INTEGER PRIMARY KEY,
    owner_id              INTEGER NOT NULL REFERENCES users(id),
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
    UNIQUE (owner_id, path)
);

CREATE TABLE project_members (
    project_id     INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    user_id        INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    access_level   INTEGER NOT NULL,
    expires_at     TEXT,
    created_by_id  INTEGER,
    created_at     TEXT NOT NULL,
    PRIMARY KEY (project_id, user_id)
);
CREATE INDEX project_members_user ON project_members(user_id);

CREATE TABLE protected_branches (
    id                  INTEGER PRIMARY KEY,
    project_id          INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name                TEXT NOT NULL,
    push_access_level   INTEGER NOT NULL,
    merge_access_level  INTEGER NOT NULL,
    allow_force_push    INTEGER NOT NULL DEFAULT 0,
    UNIQUE (project_id, name)
);

CREATE TABLE labels (
    id           INTEGER PRIMARY KEY,
    project_id   INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    color        TEXT NOT NULL,
    description  TEXT,
    priority     INTEGER,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL,
    UNIQUE (project_id, name)
);

CREATE TABLE milestones (
    id           INTEGER PRIMARY KEY,
    project_id   INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    iid          INTEGER NOT NULL,
    title        TEXT NOT NULL,
    description  TEXT NOT NULL DEFAULT '',
    state        TEXT NOT NULL DEFAULT 'active', -- active | closed
    due_date     TEXT,
    start_date   TEXT,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL,
    UNIQUE (project_id, title),
    UNIQUE (project_id, iid)
);

CREATE TABLE issues (
    id             INTEGER PRIMARY KEY,
    project_id     INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    iid            INTEGER NOT NULL,
    author_id      INTEGER NOT NULL REFERENCES users(id),
    title          TEXT NOT NULL,
    description    TEXT NOT NULL DEFAULT '',
    state          TEXT NOT NULL DEFAULT 'opened', -- opened | closed
    milestone_id   INTEGER REFERENCES milestones(id) ON DELETE SET NULL,
    due_date       TEXT,
    closed_at      TEXT,
    closed_by_id   INTEGER,
    discussion_locked INTEGER NOT NULL DEFAULT 0,
    created_at     TEXT NOT NULL,
    updated_at     TEXT NOT NULL,
    UNIQUE (project_id, iid)
);
CREATE INDEX issues_author ON issues(author_id);

CREATE TABLE issue_assignees (
    issue_id  INTEGER NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    user_id   INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    PRIMARY KEY (issue_id, user_id)
);
CREATE INDEX issue_assignees_user ON issue_assignees(user_id);

CREATE TABLE issue_labels (
    issue_id  INTEGER NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    label_id  INTEGER NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    PRIMARY KEY (issue_id, label_id)
);

CREATE TABLE merge_requests (
    id                           INTEGER PRIMARY KEY,
    project_id                   INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    iid                          INTEGER NOT NULL,
    author_id                    INTEGER NOT NULL REFERENCES users(id),
    title                        TEXT NOT NULL,
    description                  TEXT NOT NULL DEFAULT '',
    state                        TEXT NOT NULL DEFAULT 'opened', -- opened | closed | merged
    source_branch                TEXT NOT NULL,
    target_branch                TEXT NOT NULL,
    head_sha                     TEXT, -- last known source head (kept in refs/merge-requests/<iid>/head)
    milestone_id                 INTEGER REFERENCES milestones(id) ON DELETE SET NULL,
    draft                        INTEGER NOT NULL DEFAULT 0,
    squash                       INTEGER NOT NULL DEFAULT 0,
    should_remove_source_branch  INTEGER,
    force_remove_source_branch   INTEGER NOT NULL DEFAULT 0,
    merge_commit_sha             TEXT,
    squash_commit_sha            TEXT,
    merged_by_id                 INTEGER,
    merged_at                    TEXT,
    merge_base_sha               TEXT, -- base at merge time (for merged MRs' diffs)
    merged_target_sha            TEXT,
    closed_by_id                 INTEGER,
    closed_at                    TEXT,
    merge_status_key             TEXT, -- "<source_sha>:<target_sha>" the cached status refers to
    has_conflicts                INTEGER NOT NULL DEFAULT 0,
    merge_error                  TEXT,
    discussion_locked            INTEGER NOT NULL DEFAULT 0,
    created_at                   TEXT NOT NULL,
    updated_at                   TEXT NOT NULL,
    UNIQUE (project_id, iid)
);
CREATE INDEX mr_source ON merge_requests(project_id, source_branch, state);

CREATE TABLE mr_assignees (
    merge_request_id  INTEGER NOT NULL REFERENCES merge_requests(id) ON DELETE CASCADE,
    user_id           INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    PRIMARY KEY (merge_request_id, user_id)
);
CREATE TABLE mr_reviewers (
    merge_request_id  INTEGER NOT NULL REFERENCES merge_requests(id) ON DELETE CASCADE,
    user_id           INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    PRIMARY KEY (merge_request_id, user_id)
);
CREATE TABLE mr_labels (
    merge_request_id  INTEGER NOT NULL REFERENCES merge_requests(id) ON DELETE CASCADE,
    label_id          INTEGER NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    PRIMARY KEY (merge_request_id, label_id)
);
CREATE TABLE approvals (
    merge_request_id  INTEGER NOT NULL REFERENCES merge_requests(id) ON DELETE CASCADE,
    user_id           INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at        TEXT NOT NULL,
    PRIMARY KEY (merge_request_id, user_id)
);

CREATE TABLE discussions (
    id              TEXT PRIMARY KEY, -- 40 hex chars like GitLab
    project_id      INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    noteable_type   TEXT NOT NULL, -- Issue | MergeRequest | Commit
    noteable_id     INTEGER, -- issue / merge request id
    commit_sha      TEXT,
    individual_note INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL
);
CREATE INDEX discussions_noteable ON discussions(noteable_type, noteable_id);

CREATE TABLE notes (
    id              INTEGER PRIMARY KEY,
    project_id      INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    discussion_id   TEXT NOT NULL REFERENCES discussions(id) ON DELETE CASCADE,
    noteable_type   TEXT NOT NULL,
    noteable_id     INTEGER,
    commit_sha      TEXT,
    author_id       INTEGER NOT NULL REFERENCES users(id),
    body            TEXT NOT NULL,
    system          INTEGER NOT NULL DEFAULT 0,
    position        TEXT, -- JSON, GitLab diff position
    line_code       TEXT,
    resolvable      INTEGER NOT NULL DEFAULT 0,
    resolved        INTEGER NOT NULL DEFAULT 0,
    resolved_by_id  INTEGER,
    resolved_at     TEXT,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
);
CREATE INDEX notes_noteable ON notes(noteable_type, noteable_id);
CREATE INDEX notes_discussion ON notes(discussion_id);
CREATE INDEX notes_commit ON notes(project_id, commit_sha);

CREATE TABLE todos (
    id           INTEGER PRIMARY KEY,
    user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    project_id   INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    author_id    INTEGER NOT NULL REFERENCES users(id),
    target_type  TEXT NOT NULL, -- Issue | MergeRequest
    target_id    INTEGER NOT NULL,
    action_name  TEXT NOT NULL, -- assigned | mentioned | review_requested | directly_addressed | approval_required
    note_id      INTEGER,
    body         TEXT NOT NULL DEFAULT '',
    state        TEXT NOT NULL DEFAULT 'pending', -- pending | done
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL
);
CREATE INDEX todos_user ON todos(user_id, state);

CREATE TABLE runners (
    id               INTEGER PRIMARY KEY,
    token_hash       BLOB NOT NULL UNIQUE,
    description      TEXT NOT NULL DEFAULT '',
    tag_list         TEXT NOT NULL DEFAULT '[]', -- JSON array
    run_untagged     INTEGER NOT NULL DEFAULT 1,
    paused           INTEGER NOT NULL DEFAULT 0,
    locked           INTEGER NOT NULL DEFAULT 0,
    access_level     TEXT NOT NULL DEFAULT 'not_protected', -- not_protected | ref_protected
    maximum_timeout  INTEGER,
    maintenance_note TEXT,
    created_by_id    INTEGER,
    created_at       TEXT NOT NULL,
    contacted_at     TEXT
);

CREATE TABLE runner_managers (
    id            INTEGER PRIMARY KEY,
    runner_id     INTEGER NOT NULL REFERENCES runners(id) ON DELETE CASCADE,
    system_id     TEXT NOT NULL,
    version       TEXT,
    revision      TEXT,
    platform      TEXT,
    architecture  TEXT,
    executor      TEXT,
    ip_address    TEXT,
    contacted_at  TEXT,
    created_at    TEXT NOT NULL,
    UNIQUE (runner_id, system_id)
);

CREATE TABLE pipelines (
    id               INTEGER PRIMARY KEY,
    project_id       INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    iid              INTEGER NOT NULL,
    ref              TEXT NOT NULL,
    tag              INTEGER NOT NULL DEFAULT 0,
    sha              TEXT NOT NULL,
    before_sha       TEXT NOT NULL DEFAULT '0000000000000000000000000000000000000000',
    source           TEXT NOT NULL, -- push | web | api
    status           TEXT NOT NULL,
    user_id          INTEGER REFERENCES users(id) ON DELETE SET NULL,
    yaml_errors      TEXT,
    protected        INTEGER NOT NULL DEFAULT 0,
    created_at       TEXT NOT NULL,
    updated_at       TEXT NOT NULL,
    started_at       TEXT,
    finished_at      TEXT,
    committed_at     TEXT,
    UNIQUE (project_id, iid)
);
CREATE INDEX pipelines_sha ON pipelines(project_id, sha);
CREATE INDEX pipelines_ref ON pipelines(project_id, ref);

CREATE TABLE pipeline_variables (
    pipeline_id    INTEGER NOT NULL REFERENCES pipelines(id) ON DELETE CASCADE,
    key            TEXT NOT NULL,
    value          TEXT NOT NULL,
    variable_type  TEXT NOT NULL DEFAULT 'env_var',
    PRIMARY KEY (pipeline_id, key)
);

CREATE TABLE jobs (
    id                 INTEGER PRIMARY KEY,
    project_id         INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    pipeline_id        INTEGER NOT NULL REFERENCES pipelines(id) ON DELETE CASCADE,
    name               TEXT NOT NULL,
    stage              TEXT NOT NULL,
    stage_idx          INTEGER NOT NULL,
    status             TEXT NOT NULL, -- created pending running success failed canceled canceling skipped manual
    when_              TEXT NOT NULL,
    allow_failure      INTEGER NOT NULL DEFAULT 0,
    definition         TEXT NOT NULL, -- JSON of the parsed job definition
    tags               TEXT NOT NULL DEFAULT '[]',
    runner_id          INTEGER REFERENCES runners(id) ON DELETE SET NULL,
    runner_manager_id  INTEGER,
    token_hash         BLOB UNIQUE,
    failure_reason     TEXT,
    exit_code          INTEGER,
    retried            INTEGER NOT NULL DEFAULT 0,
    retry_count        INTEGER NOT NULL DEFAULT 0,
    user_id            INTEGER REFERENCES users(id) ON DELETE SET NULL,
    timeout            INTEGER NOT NULL,
    trace_size         INTEGER NOT NULL DEFAULT 0,
    trace_full         INTEGER NOT NULL DEFAULT 0,
    created_at         TEXT NOT NULL,
    queued_at          TEXT,
    started_at         TEXT,
    finished_at        TEXT,
    updated_at         TEXT NOT NULL
);
CREATE INDEX jobs_pipeline ON jobs(pipeline_id);
CREATE INDEX jobs_queue ON jobs(status, id);

CREATE TABLE job_artifacts (
    id           INTEGER PRIMARY KEY,
    job_id       INTEGER NOT NULL UNIQUE REFERENCES jobs(id) ON DELETE CASCADE,
    project_id   INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    filename     TEXT NOT NULL,
    size         INTEGER NOT NULL,
    expire_at    TEXT,
    created_at   TEXT NOT NULL
);

CREATE TABLE commit_statuses (
    id           INTEGER PRIMARY KEY,
    project_id   INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    sha          TEXT NOT NULL,
    ref          TEXT,
    name         TEXT NOT NULL,
    status       TEXT NOT NULL,
    description  TEXT,
    target_url   TEXT,
    coverage     REAL,
    author_id    INTEGER REFERENCES users(id) ON DELETE SET NULL,
    created_at   TEXT NOT NULL,
    started_at   TEXT,
    finished_at  TEXT,
    UNIQUE (project_id, sha, name, ref)
);

CREATE TABLE ci_variables (
    id             INTEGER PRIMARY KEY,
    project_id     INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    key            TEXT NOT NULL,
    value_enc      BLOB NOT NULL,
    variable_type  TEXT NOT NULL DEFAULT 'env_var', -- env_var | file
    protected      INTEGER NOT NULL DEFAULT 0,
    masked         INTEGER NOT NULL DEFAULT 0,
    raw            INTEGER NOT NULL DEFAULT 0,
    description    TEXT,
    UNIQUE (project_id, key)
);

CREATE TABLE releases (
    id           INTEGER PRIMARY KEY,
    project_id   INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    tag_name     TEXT NOT NULL,
    name         TEXT NOT NULL,
    description  TEXT NOT NULL DEFAULT '',
    author_id    INTEGER REFERENCES users(id) ON DELETE SET NULL,
    created_at   TEXT NOT NULL,
    released_at  TEXT NOT NULL,
    UNIQUE (project_id, tag_name)
);

CREATE TABLE release_milestones (
    release_id    INTEGER NOT NULL REFERENCES releases(id) ON DELETE CASCADE,
    milestone_id  INTEGER NOT NULL REFERENCES milestones(id) ON DELETE CASCADE,
    PRIMARY KEY (release_id, milestone_id)
);

CREATE TABLE release_links (
    id          INTEGER PRIMARY KEY,
    release_id  INTEGER NOT NULL REFERENCES releases(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    url         TEXT NOT NULL,
    filepath    TEXT,
    link_type   TEXT NOT NULL DEFAULT 'other',
    created_at  TEXT NOT NULL,
    UNIQUE (release_id, name),
    UNIQUE (release_id, url)
);

CREATE TABLE uploads (
    id          INTEGER PRIMARY KEY,
    project_id  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    secret      TEXT NOT NULL,
    filename    TEXT NOT NULL,
    size        INTEGER NOT NULL,
    created_by  INTEGER,
    created_at  TEXT NOT NULL,
    UNIQUE (project_id, secret)
);

CREATE TABLE webhooks (
    id                          INTEGER PRIMARY KEY,
    project_id                  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    url                         TEXT NOT NULL,
    name                        TEXT,
    description                 TEXT,
    token_enc                   BLOB,
    push_events                 INTEGER NOT NULL DEFAULT 1,
    push_events_branch_filter   TEXT,
    tag_push_events             INTEGER NOT NULL DEFAULT 0,
    issues_events               INTEGER NOT NULL DEFAULT 0,
    merge_requests_events       INTEGER NOT NULL DEFAULT 0,
    note_events                 INTEGER NOT NULL DEFAULT 0,
    pipeline_events             INTEGER NOT NULL DEFAULT 0,
    job_events                  INTEGER NOT NULL DEFAULT 0,
    releases_events             INTEGER NOT NULL DEFAULT 0,
    enable_ssl_verification     INTEGER NOT NULL DEFAULT 1,
    created_at                  TEXT NOT NULL
);

CREATE TABLE webhook_deliveries (
    id               INTEGER PRIMARY KEY,
    webhook_id       INTEGER NOT NULL REFERENCES webhooks(id) ON DELETE CASCADE,
    event            TEXT NOT NULL,
    url              TEXT NOT NULL,
    request_body     TEXT NOT NULL,
    response_status  INTEGER,
    response_body    TEXT,
    error            TEXT,
    duration_ms      INTEGER,
    attempt          INTEGER NOT NULL DEFAULT 1,
    created_at       TEXT NOT NULL
);
CREATE INDEX webhook_deliveries_hook ON webhook_deliveries(webhook_id, id);

CREATE TABLE background_jobs (
    id          INTEGER PRIMARY KEY,
    kind        TEXT NOT NULL,
    payload     TEXT NOT NULL,
    run_at      TEXT NOT NULL,
    attempts    INTEGER NOT NULL DEFAULT 0,
    last_error  TEXT,
    created_at  TEXT NOT NULL
);
CREATE INDEX background_jobs_run_at ON background_jobs(run_at);
