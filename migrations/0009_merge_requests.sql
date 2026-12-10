-- 1.3 (SPEC-EVOLUTIVA §8): suggestions, draft reviews, approval rules, auto-merge, rebase.

CREATE TABLE suggestions (
    id             INTEGER PRIMARY KEY,
    note_id        INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    relative_order INTEGER NOT NULL,
    from_line      INTEGER NOT NULL, -- new-side lines replaced, inclusive
    to_line        INTEGER NOT NULL,
    from_content   TEXT NOT NULL,    -- the lines when the suggestion was made
    to_content     TEXT NOT NULL,
    applied        INTEGER NOT NULL DEFAULT 0,
    commit_id      TEXT,
    UNIQUE (note_id, relative_order)
);

CREATE TABLE draft_notes (
    id                 INTEGER PRIMARY KEY,
    merge_request_id   INTEGER NOT NULL REFERENCES merge_requests(id) ON DELETE CASCADE,
    author_id          INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    note               TEXT NOT NULL,
    position           TEXT,    -- JSON diff position, NULL for a general comment
    discussion_id      TEXT,    -- reply to this discussion
    resolve_discussion INTEGER NOT NULL DEFAULT 0,
    created_at         TEXT NOT NULL,
    updated_at         TEXT NOT NULL
);
CREATE INDEX draft_notes_mr ON draft_notes(merge_request_id, author_id);

CREATE TABLE approval_rules (
    id                 INTEGER PRIMARY KEY,
    project_id         INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name               TEXT NOT NULL,
    rule_type          TEXT NOT NULL DEFAULT 'regular', -- regular | any_approver
    approvals_required INTEGER NOT NULL DEFAULT 0,
    created_at         TEXT NOT NULL,
    updated_at         TEXT NOT NULL,
    UNIQUE (project_id, name)
);
CREATE TABLE approval_rule_users (
    rule_id INTEGER NOT NULL REFERENCES approval_rules(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    PRIMARY KEY (rule_id, user_id)
);
-- Groups exist from 2.0 (§11); the column is ready for them.
CREATE TABLE approval_rule_groups (
    rule_id  INTEGER NOT NULL REFERENCES approval_rules(id) ON DELETE CASCADE,
    group_id INTEGER NOT NULL,
    PRIMARY KEY (rule_id, group_id)
);
CREATE TABLE approval_rule_branches (
    rule_id             INTEGER NOT NULL REFERENCES approval_rules(id) ON DELETE CASCADE,
    protected_branch_id INTEGER NOT NULL REFERENCES protected_branches(id) ON DELETE CASCADE,
    PRIMARY KEY (rule_id, protected_branch_id)
);

-- `approvals_before_merge` becomes an `any_approver` rule.
INSERT INTO approval_rules (project_id, name, rule_type, approvals_required, created_at, updated_at)
SELECT id, 'All Members', 'any_approver', approvals_before_merge,
       strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
FROM projects WHERE approvals_before_merge > 0;

ALTER TABLE merge_requests ADD COLUMN merge_user_id INTEGER;          -- who set auto-merge
ALTER TABLE merge_requests ADD COLUMN merge_params TEXT;              -- JSON options of the auto-merge
ALTER TABLE merge_requests ADD COLUMN merge_when_pipeline_succeeds INTEGER NOT NULL DEFAULT 0;
ALTER TABLE merge_requests ADD COLUMN rebase_in_progress INTEGER NOT NULL DEFAULT 0;
ALTER TABLE merge_requests ADD COLUMN source_project_id INTEGER;      -- forks, from 1.4
ALTER TABLE merge_requests ADD COLUMN allow_collaboration INTEGER NOT NULL DEFAULT 0;

ALTER TABLE protected_branches ADD COLUMN code_owner_approval_required INTEGER NOT NULL DEFAULT 0;

ALTER TABLE projects ADD COLUMN merge_requests_author_approval INTEGER NOT NULL DEFAULT 0;
ALTER TABLE projects ADD COLUMN reset_approvals_on_push INTEGER NOT NULL DEFAULT 1;
