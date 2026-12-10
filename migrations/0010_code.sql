-- 1.4 (SPEC-EVOLUTIVA §9): forks, Git LFS, mirrors.

ALTER TABLE projects ADD COLUMN forked_from_id INTEGER REFERENCES projects(id) ON DELETE SET NULL;
ALTER TABLE projects ADD COLUMN import_status TEXT NOT NULL DEFAULT 'none'; -- none | scheduled | started | finished | failed
ALTER TABLE projects ADD COLUMN import_error TEXT;
ALTER TABLE projects ADD COLUMN lfs_enabled INTEGER NOT NULL DEFAULT 1;
CREATE INDEX projects_forked_from ON projects(forked_from_id);

-- LFS objects are addressed by SHA-256 and shared between projects (a fork does not copy them).
CREATE TABLE lfs_objects (
    oid        TEXT PRIMARY KEY,
    size       INTEGER NOT NULL,
    created_at TEXT NOT NULL
);
CREATE TABLE lfs_objects_projects (
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    oid        TEXT NOT NULL REFERENCES lfs_objects(oid),
    created_at TEXT NOT NULL,
    PRIMARY KEY (project_id, oid)
);
CREATE INDEX lfs_objects_projects_oid ON lfs_objects_projects(oid);

CREATE TABLE remote_mirrors (
    id                        INTEGER PRIMARY KEY,
    project_id                INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    url                       TEXT NOT NULL,  -- without credentials
    credentials               BLOB,           -- "user:password", encrypted with the master key
    enabled                   INTEGER NOT NULL DEFAULT 0,
    only_protected_branches   INTEGER NOT NULL DEFAULT 0,
    keep_divergent_refs       INTEGER NOT NULL DEFAULT 0,
    update_status             TEXT NOT NULL DEFAULT 'none', -- none | started | finished | failed
    last_update_started_at    TEXT,
    last_update_at            TEXT,
    last_successful_update_at TEXT,
    last_error                TEXT,
    created_at                TEXT NOT NULL
);
CREATE INDEX remote_mirrors_project ON remote_mirrors(project_id);

ALTER TABLE projects ADD COLUMN pull_mirror_url TEXT;
ALTER TABLE projects ADD COLUMN pull_mirror_credentials BLOB;
ALTER TABLE projects ADD COLUMN pull_mirror_enabled INTEGER NOT NULL DEFAULT 0;
ALTER TABLE projects ADD COLUMN pull_mirror_trigger_builds INTEGER NOT NULL DEFAULT 0;
ALTER TABLE projects ADD COLUMN pull_mirror_only_protected INTEGER NOT NULL DEFAULT 0;
ALTER TABLE projects ADD COLUMN pull_mirror_status TEXT NOT NULL DEFAULT 'none';
ALTER TABLE projects ADD COLUMN pull_mirror_last_update_at TEXT;
ALTER TABLE projects ADD COLUMN pull_mirror_last_successful_at TEXT;
ALTER TABLE projects ADD COLUMN pull_mirror_last_error TEXT;
