CREATE TABLE mcp_tokens (
    id              INTEGER PRIMARY KEY,
    user_id         INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    token_hash      BLOB NOT NULL UNIQUE,
    level           INTEGER NOT NULL DEFAULT 0, -- 0 read, 1 write, 2 destructive
    toolsets        TEXT NOT NULL,              -- JSON array
    all_projects    INTEGER NOT NULL DEFAULT 0,
    branch_patterns TEXT NOT NULL,              -- JSON array
    paused          INTEGER NOT NULL DEFAULT 0,
    revoked         INTEGER NOT NULL DEFAULT 0,
    expires_at      TEXT NOT NULL,              -- YYYY-MM-DD
    created_at      TEXT NOT NULL,
    last_used_at    TEXT,
    last_client     TEXT,
    throttled_count INTEGER NOT NULL DEFAULT 0,
    throttled_at    TEXT
);
CREATE INDEX mcp_tokens_user ON mcp_tokens(user_id);

CREATE TABLE mcp_token_projects (
    token_id   INTEGER NOT NULL REFERENCES mcp_tokens(id) ON DELETE CASCADE,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    PRIMARY KEY (token_id, project_id)
) WITHOUT ROWID;

CREATE TABLE mcp_calls (
    id             INTEGER PRIMARY KEY,
    token_id       INTEGER NOT NULL REFERENCES mcp_tokens(id) ON DELETE CASCADE,
    user_id        INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    project_id     INTEGER,                     -- no FK: outlives the project
    tool           TEXT NOT NULL,
    level          INTEGER NOT NULL,
    args           TEXT NOT NULL,               -- reduced JSON
    outcome        TEXT NOT NULL,               -- ok | error | denied
    error_code     TEXT,
    result         TEXT,
    duration_ms    INTEGER NOT NULL,
    response_bytes INTEGER NOT NULL,
    client         TEXT,
    ip             TEXT,
    created_at     TEXT NOT NULL
);
CREATE INDEX mcp_calls_user ON mcp_calls(user_id, id);
CREATE INDEX mcp_calls_created ON mcp_calls(created_at);
