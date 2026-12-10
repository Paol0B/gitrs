-- 1.1 (SPEC-EVOLUTIVA §6): reactions, description history, linked issues, boards, todo snooze,
-- reviewer states. Additive only.

CREATE TABLE award_emoji (
    id             INTEGER PRIMARY KEY,
    project_id     INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    awardable_type TEXT NOT NULL, -- Issue | MergeRequest | Note
    awardable_id   INTEGER NOT NULL,
    user_id        INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name           TEXT NOT NULL,
    created_at     TEXT NOT NULL,
    updated_at     TEXT NOT NULL,
    UNIQUE (awardable_type, awardable_id, user_id, name)
);
CREATE INDEX award_emoji_target ON award_emoji(awardable_type, awardable_id);

CREATE TABLE description_versions (
    id          INTEGER PRIMARY KEY,
    project_id  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    target_type TEXT NOT NULL, -- Issue | MergeRequest
    target_id   INTEGER NOT NULL,
    author_id   INTEGER REFERENCES users(id) ON DELETE SET NULL,
    note_id     INTEGER, -- the "changed the description" system note
    description TEXT NOT NULL, -- the text before the change
    created_at  TEXT NOT NULL
);
CREATE INDEX description_versions_target ON description_versions(target_type, target_id);

CREATE TABLE issue_links (
    id         INTEGER PRIMARY KEY,
    source_id  INTEGER NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    target_id  INTEGER NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    link_type  TEXT NOT NULL, -- relates_to | blocks (is_blocked_by is stored reversed)
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (source_id, target_id)
);
CREATE INDEX issue_links_target ON issue_links(target_id);

CREATE TABLE boards (
    id                INTEGER PRIMARY KEY,
    project_id        INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name              TEXT NOT NULL,
    hide_backlog_list INTEGER NOT NULL DEFAULT 0,
    hide_closed_list  INTEGER NOT NULL DEFAULT 0,
    created_at        TEXT NOT NULL,
    updated_at        TEXT NOT NULL
);
CREATE INDEX boards_project ON boards(project_id);

CREATE TABLE board_lists (
    id           INTEGER PRIMARY KEY,
    board_id     INTEGER NOT NULL REFERENCES boards(id) ON DELETE CASCADE,
    list_type    TEXT NOT NULL, -- label | assignee | milestone
    label_id     INTEGER REFERENCES labels(id) ON DELETE CASCADE,
    user_id      INTEGER REFERENCES users(id) ON DELETE CASCADE,
    milestone_id INTEGER REFERENCES milestones(id) ON DELETE CASCADE,
    position     INTEGER NOT NULL,
    created_at   TEXT NOT NULL
);
CREATE INDEX board_lists_board ON board_lists(board_id);

ALTER TABLE issues ADD COLUMN relative_position INTEGER;
ALTER TABLE todos ADD COLUMN snoozed_until TEXT;
-- unreviewed | review_started | reviewed | requested_changes | approved
ALTER TABLE mr_reviewers ADD COLUMN state TEXT NOT NULL DEFAULT 'unreviewed';

-- Rows that point at a polymorphic target go with it.
CREATE TRIGGER notes_award_emoji_cleanup AFTER DELETE ON notes BEGIN
    DELETE FROM award_emoji WHERE awardable_type = 'Note' AND awardable_id = OLD.id;
END;
CREATE TRIGGER issues_polymorphic_cleanup AFTER DELETE ON issues BEGIN
    DELETE FROM award_emoji WHERE awardable_type = 'Issue' AND awardable_id = OLD.id;
    DELETE FROM description_versions WHERE target_type = 'Issue' AND target_id = OLD.id;
END;
CREATE TRIGGER merge_requests_polymorphic_cleanup AFTER DELETE ON merge_requests BEGIN
    DELETE FROM award_emoji WHERE awardable_type = 'MergeRequest' AND awardable_id = OLD.id;
    DELETE FROM description_versions WHERE target_type = 'MergeRequest' AND target_id = OLD.id;
END;
