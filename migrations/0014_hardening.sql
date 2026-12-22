-- no-transaction
-- Rows that queued jobs, other rows without a foreign key and clients name by id become
-- AUTOINCREMENT, as 0013 did for users, projects and namespaces: the id of a deleted webhook, mirror,
-- schedule, pipeline, job or merge request is never given out again. Tables are rebuilt with the
-- same procedure as 0012.
PRAGMA foreign_keys = OFF;
-- What this frees held variables in clear: overwrite it.
PRAGMA secure_delete = ON;
BEGIN;

CREATE TABLE webhooks_new (
    id                        INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id                INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    url                       TEXT NOT NULL,
    name                      TEXT,
    description               TEXT,
    token_enc                 BLOB,
    push_events               INTEGER NOT NULL DEFAULT 1,
    push_events_branch_filter TEXT,
    tag_push_events           INTEGER NOT NULL DEFAULT 0,
    issues_events             INTEGER NOT NULL DEFAULT 0,
    merge_requests_events     INTEGER NOT NULL DEFAULT 0,
    note_events               INTEGER NOT NULL DEFAULT 0,
    pipeline_events           INTEGER NOT NULL DEFAULT 0,
    job_events                INTEGER NOT NULL DEFAULT 0,
    releases_events           INTEGER NOT NULL DEFAULT 0,
    enable_ssl_verification   INTEGER NOT NULL DEFAULT 1,
    created_at                TEXT NOT NULL,
    deployment_events         INTEGER NOT NULL DEFAULT 0,
    wiki_page_events          INTEGER NOT NULL DEFAULT 0
);
INSERT INTO webhooks_new (id, project_id, url, name, description, token_enc, push_events, push_events_branch_filter,
    tag_push_events, issues_events, merge_requests_events, note_events, pipeline_events, job_events,
    releases_events, enable_ssl_verification, created_at, deployment_events, wiki_page_events)
SELECT id, project_id, url, name, description, token_enc, push_events, push_events_branch_filter,
    tag_push_events, issues_events, merge_requests_events, note_events, pipeline_events, job_events,
    releases_events, enable_ssl_verification, created_at, deployment_events, wiki_page_events
FROM webhooks;
DROP TABLE webhooks;
ALTER TABLE webhooks_new RENAME TO webhooks;

CREATE TABLE remote_mirrors_new (
    id                        INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id                INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    url                       TEXT NOT NULL, -- without credentials
    credentials               BLOB, -- "user:password", encrypted with the master key
    enabled                   INTEGER NOT NULL DEFAULT 0,
    only_protected_branches   INTEGER NOT NULL DEFAULT 0,
    keep_divergent_refs       INTEGER NOT NULL DEFAULT 0,
    update_status             TEXT NOT NULL DEFAULT 'none', -- none | started | finished | failed
    last_update_started_at    TEXT,
    last_update_at            TEXT,
    last_successful_update_at TEXT,
    last_error                TEXT,
    created_at                TEXT NOT NULL,
    created_by_id             INTEGER
);
INSERT INTO remote_mirrors_new (id, project_id, url, credentials, enabled, only_protected_branches, keep_divergent_refs,
    update_status, last_update_started_at, last_update_at, last_successful_update_at, last_error,
    created_at, created_by_id)
SELECT id, project_id, url, credentials, enabled, only_protected_branches, keep_divergent_refs,
    update_status, last_update_started_at, last_update_at, last_successful_update_at, last_error,
    created_at, created_by_id
FROM remote_mirrors;
DROP TABLE remote_mirrors;
ALTER TABLE remote_mirrors_new RENAME TO remote_mirrors;
CREATE INDEX remote_mirrors_project ON remote_mirrors(project_id);

CREATE TABLE pipeline_schedules_new (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id    INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    description   TEXT NOT NULL DEFAULT '',
    ref           TEXT NOT NULL,
    cron          TEXT NOT NULL,
    cron_timezone TEXT NOT NULL DEFAULT 'UTC',
    next_run_at   TEXT,
    active        INTEGER NOT NULL DEFAULT 1,
    owner_id      INTEGER REFERENCES users(id) ON DELETE SET NULL,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL
);
INSERT INTO pipeline_schedules_new (id, project_id, description, ref, cron, cron_timezone, next_run_at, active, owner_id, created_at,
    updated_at)
SELECT id, project_id, description, ref, cron, cron_timezone, next_run_at, active, owner_id, created_at,
    updated_at
FROM pipeline_schedules;
DROP TABLE pipeline_schedules;
ALTER TABLE pipeline_schedules_new RENAME TO pipeline_schedules;
CREATE INDEX pipeline_schedules_project ON pipeline_schedules(project_id);

CREATE TABLE pipelines_new (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id         INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    iid                INTEGER NOT NULL,
    ref                TEXT NOT NULL,
    tag                INTEGER NOT NULL DEFAULT 0,
    sha                TEXT NOT NULL,
    before_sha         TEXT NOT NULL DEFAULT '0000000000000000000000000000000000000000',
    source             TEXT NOT NULL, -- push | web | api
    status             TEXT NOT NULL,
    user_id            INTEGER REFERENCES users(id) ON DELETE SET NULL,
    yaml_errors        TEXT,
    protected          INTEGER NOT NULL DEFAULT 0,
    created_at         TEXT NOT NULL,
    updated_at         TEXT NOT NULL,
    started_at         TEXT,
    finished_at        TEXT,
    committed_at       TEXT,
    schedule_id        INTEGER,
    parent_pipeline_id INTEGER,
    mcp_projects       TEXT, -- JSON array: the projects of the limited MCP token behind it, NULL = no limit
    UNIQUE (project_id, iid)
);
INSERT INTO pipelines_new (id, project_id, iid, ref, tag, sha, before_sha, source, status, user_id, yaml_errors, protected,
    created_at, updated_at, started_at, finished_at, committed_at, schedule_id, parent_pipeline_id)
SELECT id, project_id, iid, ref, tag, sha, before_sha, source, status, user_id, yaml_errors, protected,
    created_at, updated_at, started_at, finished_at, committed_at, schedule_id, parent_pipeline_id
FROM pipelines;
DROP TABLE pipelines;
ALTER TABLE pipelines_new RENAME TO pipelines;
CREATE INDEX pipelines_ref ON pipelines(project_id, ref);
CREATE INDEX pipelines_sha ON pipelines(project_id, sha);

CREATE TABLE jobs_new (
    id                     INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id             INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    pipeline_id            INTEGER NOT NULL REFERENCES pipelines(id) ON DELETE CASCADE,
    name                   TEXT NOT NULL,
    stage                  TEXT NOT NULL,
    stage_idx              INTEGER NOT NULL,
    status                 TEXT NOT NULL, -- created pending running success failed canceled canceling skipped manual
    when_                  TEXT NOT NULL,
    allow_failure          INTEGER NOT NULL DEFAULT 0,
    definition             TEXT NOT NULL, -- JSON of the parsed job definition
    tags                   TEXT NOT NULL DEFAULT '[]',
    runner_id              INTEGER REFERENCES runners(id) ON DELETE SET NULL,
    runner_manager_id      INTEGER,
    token_hash             BLOB UNIQUE,
    failure_reason         TEXT,
    exit_code              INTEGER,
    retried                INTEGER NOT NULL DEFAULT 0,
    retry_count            INTEGER NOT NULL DEFAULT 0,
    user_id                INTEGER REFERENCES users(id) ON DELETE SET NULL,
    timeout                INTEGER NOT NULL,
    trace_size             INTEGER NOT NULL DEFAULT 0,
    trace_full             INTEGER NOT NULL DEFAULT 0,
    created_at             TEXT NOT NULL,
    queued_at              TEXT,
    started_at             TEXT,
    finished_at            TEXT,
    updated_at             TEXT NOT NULL,
    downstream_pipeline_id INTEGER,
    coverage               REAL
);
INSERT INTO jobs_new (id, project_id, pipeline_id, name, stage, stage_idx, status, when_, allow_failure, definition, tags,
    runner_id, runner_manager_id, token_hash, failure_reason, exit_code, retried, retry_count,
    user_id, timeout, trace_size, trace_full, created_at, queued_at, started_at, finished_at,
    updated_at, downstream_pipeline_id, coverage)
SELECT id, project_id, pipeline_id, name, stage, stage_idx, status, when_, allow_failure, definition, tags,
    runner_id, runner_manager_id, token_hash, failure_reason, exit_code, retried, retry_count,
    user_id, timeout, trace_size, trace_full, created_at, queued_at, started_at, finished_at,
    updated_at, downstream_pipeline_id, coverage
FROM jobs;
DROP TABLE jobs;
ALTER TABLE jobs_new RENAME TO jobs;
CREATE INDEX jobs_pipeline ON jobs(pipeline_id);
CREATE INDEX jobs_queue ON jobs(status, id);

CREATE TABLE merge_requests_new (
    id                           INTEGER PRIMARY KEY AUTOINCREMENT,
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
    merge_user_id                INTEGER,
    merge_params                 TEXT,
    merge_when_pipeline_succeeds INTEGER NOT NULL DEFAULT 0,
    rebase_in_progress           INTEGER NOT NULL DEFAULT 0,
    source_project_id            INTEGER,
    allow_collaboration          INTEGER NOT NULL DEFAULT 0,
    UNIQUE (project_id, iid)
);
INSERT INTO merge_requests_new (id, project_id, iid, author_id, title, description, state, source_branch, target_branch, head_sha,
    milestone_id, draft, squash, should_remove_source_branch, force_remove_source_branch,
    merge_commit_sha, squash_commit_sha, merged_by_id, merged_at, merge_base_sha, merged_target_sha,
    closed_by_id, closed_at, merge_status_key, has_conflicts, merge_error, discussion_locked,
    created_at, updated_at, merge_user_id, merge_params, merge_when_pipeline_succeeds,
    rebase_in_progress, source_project_id, allow_collaboration)
SELECT id, project_id, iid, author_id, title, description, state, source_branch, target_branch, head_sha,
    milestone_id, draft, squash, should_remove_source_branch, force_remove_source_branch,
    merge_commit_sha, squash_commit_sha, merged_by_id, merged_at, merge_base_sha, merged_target_sha,
    closed_by_id, closed_at, merge_status_key, has_conflicts, merge_error, discussion_locked,
    created_at, updated_at, merge_user_id, merge_params, merge_when_pipeline_succeeds,
    rebase_in_progress, source_project_id, allow_collaboration
FROM merge_requests;
DROP TABLE merge_requests;
ALTER TABLE merge_requests_new RENAME TO merge_requests;
CREATE INDEX mr_source ON merge_requests(project_id, source_branch, state);
CREATE TRIGGER merge_requests_polymorphic_cleanup AFTER DELETE ON merge_requests BEGIN
    DELETE FROM award_emoji WHERE awardable_type = 'MergeRequest' AND awardable_id = OLD.id;
    DELETE FROM description_versions WHERE target_type = 'MergeRequest' AND target_id = OLD.id;
END;

-- Ids that something still names are not given out either.
INSERT INTO sqlite_sequence (name, seq)
SELECT t.name, 0 FROM (SELECT 'webhooks' AS name UNION ALL SELECT 'remote_mirrors' UNION ALL SELECT 'pipeline_schedules'
    UNION ALL SELECT 'pipelines' UNION ALL SELECT 'jobs' UNION ALL SELECT 'merge_requests') t
WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence s WHERE s.name = t.name);
UPDATE sqlite_sequence SET seq = MAX(seq, COALESCE((SELECT MAX(CAST(json_extract(payload, '$.hook_id') AS INTEGER))
    FROM background_jobs WHERE kind = 'webhook'), 0)) WHERE name = 'webhooks';
UPDATE sqlite_sequence SET seq = MAX(seq, COALESCE((SELECT MAX(CAST(json_extract(payload, '$.mirror_id') AS INTEGER))
    FROM background_jobs WHERE kind = 'push_mirror'), 0)) WHERE name = 'remote_mirrors';
UPDATE sqlite_sequence SET seq = MAX(seq, COALESCE((SELECT MAX(CAST(json_extract(payload, '$.schedule_id') AS INTEGER))
    FROM background_jobs WHERE kind = 'pipeline_schedule'), 0), COALESCE((SELECT MAX(schedule_id) FROM pipelines), 0))
    WHERE name = 'pipeline_schedules';
UPDATE sqlite_sequence SET seq = MAX(seq, COALESCE((SELECT MAX(CAST(json_extract(payload, '$.pipeline_id') AS INTEGER))
    FROM background_jobs WHERE kind = 'bridge_done'), 0), COALESCE((SELECT MAX(downstream_pipeline_id) FROM jobs), 0),
    COALESCE((SELECT MAX(parent_pipeline_id) FROM pipelines), 0)) WHERE name = 'pipelines';
UPDATE sqlite_sequence SET seq = MAX(seq, COALESCE((SELECT MAX(CAST(json_extract(payload, '$.job_id') AS INTEGER))
    FROM background_jobs WHERE kind = 'bridge'), 0)) WHERE name = 'jobs';
UPDATE sqlite_sequence SET seq = MAX(seq, COALESCE((SELECT MAX(CAST(json_extract(payload, '$.mr_id') AS INTEGER))
    FROM background_jobs WHERE kind IN ('rebase', 'auto_merge')), 0)) WHERE name = 'merge_requests';
UPDATE sqlite_sequence SET seq = MAX(seq, COALESCE((SELECT MAX(source_project_id) FROM merge_requests), 0),
    COALESCE((SELECT MAX(project_id) FROM mcp_calls), 0)) WHERE name = 'projects';

-- Links to a deleted row whose id another row may have since.
UPDATE pipelines SET schedule_id = NULL WHERE schedule_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM pipeline_schedules s WHERE s.id = pipelines.schedule_id AND s.project_id = pipelines.project_id);
UPDATE jobs SET downstream_pipeline_id = NULL WHERE downstream_pipeline_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM pipelines d WHERE d.id = jobs.downstream_pipeline_id AND d.parent_pipeline_id = jobs.pipeline_id);
-- A project made after the merge request is not the fork it came from. 0 is no project (NULL would be
-- the target itself).
UPDATE merge_requests SET source_project_id = 0 WHERE source_project_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM projects p WHERE p.id = merge_requests.source_project_id AND p.created_at <= merge_requests.created_at);

-- A waiting delivery belongs to the project of its event, not to whoever has the hook's id now.
UPDATE background_jobs SET payload = json_set(payload, '$.project_id',
    COALESCE(json_extract(payload, '$.body.project.id'), json_extract(payload, '$.body.project_id')))
    WHERE kind = 'webhook';

-- Pipeline variables are encrypted with the master key, like those of schedules. SQL has no key:
-- gitrs encrypts the rows with a clear value at its next start.
CREATE TABLE pipeline_variables_new (
    pipeline_id    INTEGER NOT NULL REFERENCES pipelines(id) ON DELETE CASCADE,
    key            TEXT NOT NULL,
    value          TEXT, -- clear text of older versions, NULL once encrypted
    value_enc      BLOB,
    variable_type  TEXT NOT NULL DEFAULT 'env_var',
    PRIMARY KEY (pipeline_id, key)
);
INSERT INTO pipeline_variables_new (pipeline_id, key, value, variable_type)
SELECT pipeline_id, key, value, variable_type FROM pipeline_variables;
DROP TABLE pipeline_variables;
ALTER TABLE pipeline_variables_new RENAME TO pipeline_variables;
-- Pipeline events no longer carry their values.
UPDATE background_jobs SET payload = json_remove(payload, '$.body.object_attributes.variables')
    WHERE kind = 'webhook' AND json_extract(payload, '$.body.object_kind') = 'pipeline';
UPDATE webhook_deliveries SET request_body = json_remove(request_body, '$.object_attributes.variables')
    WHERE json_valid(request_body) AND json_extract(request_body, '$.object_kind') = 'pipeline';

-- Notes about linked issues name a project only to those who may know it (see note_reference).
UPDATE notes SET body = (
    SELECT substr(notes.body, 1, instr(notes.body, ' ' || n.full_path || '/' || p.path || '#')) || 'an issue in another project'
    FROM projects p JOIN namespaces n ON n.id = p.namespace_id JOIN projects here ON here.id = notes.project_id
    WHERE p.id != here.id AND instr(notes.body, ' ' || n.full_path || '/' || p.path || '#') > 0
      AND NOT (p.visibility = 'public' OR (p.visibility = 'internal' AND here.visibility != 'public')) LIMIT 1)
WHERE system = 1 AND noteable_type = 'Issue' AND (body LIKE 'marked this issue as %' OR body LIKE 'removed the relation with %')
  AND EXISTS (
    SELECT 1 FROM projects p JOIN namespaces n ON n.id = p.namespace_id JOIN projects here ON here.id = notes.project_id
    WHERE p.id != here.id AND instr(notes.body, ' ' || n.full_path || '/' || p.path || '#') > 0
      AND NOT (p.visibility = 'public' OR (p.visibility = 'internal' AND here.visibility != 'public')));

-- The project through which a project runner was enabled on another one: whoever registered the runner
-- answers for it there with their role in that project. Links made before this count as made
-- through the runner's first project.
ALTER TABLE runner_projects ADD COLUMN via_project_id INTEGER REFERENCES projects(id) ON DELETE SET NULL;
UPDATE runner_projects SET via_project_id = (SELECT f.project_id FROM runner_projects f
    WHERE f.runner_id = runner_projects.runner_id ORDER BY f.created_at, f.rowid LIMIT 1);

-- The noreply address of web commits contains the username: the name of a deleted account is given
-- out again by an administrator only, not by sign-up or an identity provider.
CREATE TABLE deleted_usernames (
    username   TEXT PRIMARY KEY COLLATE NOCASE,
    deleted_at TEXT NOT NULL
);

-- Statuses computed before the validity of OpenPGP keys was checked.
DELETE FROM commit_signatures WHERE signature_type = 'PGP';

COMMIT;
PRAGMA secure_delete = OFF;
PRAGMA foreign_keys = ON;
