-- 1.5 (SPEC-EVOLUTIVA §10): schedules, test reports, artifacts per type, coverage, environments,
-- downstream pipelines, project runners.

CREATE TABLE pipeline_schedules (
    id            INTEGER PRIMARY KEY,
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
CREATE INDEX pipeline_schedules_project ON pipeline_schedules(project_id);
CREATE TABLE pipeline_schedule_variables (
    schedule_id   INTEGER NOT NULL REFERENCES pipeline_schedules(id) ON DELETE CASCADE,
    key           TEXT NOT NULL,
    value_enc     BLOB NOT NULL, -- encrypted with the master key
    variable_type TEXT NOT NULL DEFAULT 'env_var',
    PRIMARY KEY (schedule_id, key)
);
ALTER TABLE pipelines ADD COLUMN schedule_id INTEGER;
ALTER TABLE pipelines ADD COLUMN parent_pipeline_id INTEGER; -- child and multi-project pipelines
ALTER TABLE jobs ADD COLUMN downstream_pipeline_id INTEGER;  -- trigger jobs (bridges)
ALTER TABLE jobs ADD COLUMN coverage REAL;

-- One artifact per (job, type): the archive and, from 1.5, the JUnit report.
CREATE TABLE job_artifacts_new (
    id          INTEGER PRIMARY KEY,
    job_id      INTEGER NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    project_id  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    file_type   TEXT NOT NULL DEFAULT 'archive', -- archive | junit
    file_format TEXT NOT NULL DEFAULT 'zip',     -- zip | gzip
    filename    TEXT NOT NULL,
    size        INTEGER NOT NULL,
    expire_at   TEXT,
    created_at  TEXT NOT NULL,
    UNIQUE (job_id, file_type)
);
INSERT INTO job_artifacts_new (id, job_id, project_id, filename, size, expire_at, created_at)
SELECT id, job_id, project_id, filename, size, expire_at, created_at FROM job_artifacts;
DROP TABLE job_artifacts;
ALTER TABLE job_artifacts_new RENAME TO job_artifacts;

CREATE TABLE job_test_summaries (
    job_id      INTEGER PRIMARY KEY REFERENCES jobs(id) ON DELETE CASCADE,
    pipeline_id INTEGER NOT NULL REFERENCES pipelines(id) ON DELETE CASCADE,
    total       INTEGER NOT NULL DEFAULT 0,
    success     INTEGER NOT NULL DEFAULT 0,
    failed      INTEGER NOT NULL DEFAULT 0,
    skipped     INTEGER NOT NULL DEFAULT 0,
    error       INTEGER NOT NULL DEFAULT 0,
    time        REAL NOT NULL DEFAULT 0,
    parse_error TEXT
);
CREATE INDEX job_test_summaries_pipeline ON job_test_summaries(pipeline_id);

CREATE TABLE environments (
    id           INTEGER PRIMARY KEY,
    project_id   INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    slug         TEXT NOT NULL,
    external_url TEXT,
    state        TEXT NOT NULL DEFAULT 'available', -- available | stopping | stopped
    tier         TEXT NOT NULL DEFAULT 'other',
    auto_stop_at TEXT,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL,
    UNIQUE (project_id, name),
    UNIQUE (project_id, slug)
);
CREATE TABLE deployments (
    id             INTEGER PRIMARY KEY,
    project_id     INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    environment_id INTEGER NOT NULL REFERENCES environments(id) ON DELETE CASCADE,
    iid            INTEGER NOT NULL,
    ref            TEXT NOT NULL,
    sha            TEXT NOT NULL,
    status         TEXT NOT NULL, -- created | running | success | failed | canceled | skipped
    job_id         INTEGER REFERENCES jobs(id) ON DELETE SET NULL,
    user_id        INTEGER REFERENCES users(id) ON DELETE SET NULL,
    on_stop        TEXT,          -- name of the job that stops the environment, same pipeline
    created_at     TEXT NOT NULL,
    updated_at     TEXT NOT NULL,
    UNIQUE (project_id, iid)
);
CREATE INDEX deployments_environment ON deployments(environment_id);
ALTER TABLE projects ADD COLUMN deployment_iid_seq INTEGER NOT NULL DEFAULT 0;
ALTER TABLE webhooks ADD COLUMN deployment_events INTEGER NOT NULL DEFAULT 0;

ALTER TABLE runners ADD COLUMN runner_type TEXT NOT NULL DEFAULT 'instance_type'; -- instance_type | project_type
CREATE TABLE runner_projects (
    runner_id  INTEGER NOT NULL REFERENCES runners(id) ON DELETE CASCADE,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    PRIMARY KEY (runner_id, project_id)
);
ALTER TABLE projects ADD COLUMN shared_runners_enabled INTEGER NOT NULL DEFAULT 1;
