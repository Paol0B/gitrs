-- 1.2 (SPEC-EVOLUTIVA §7): commit emails, signing keys, signature cache, status and profile.

CREATE TABLE user_emails (
    id           INTEGER PRIMARY KEY,
    user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    email        TEXT NOT NULL UNIQUE COLLATE NOCASE,
    confirmed_at TEXT, -- only confirmed addresses attribute commits
    created_at   TEXT NOT NULL
);
CREATE INDEX user_emails_user ON user_emails(user_id);

-- The address gitrs uses for the user's web commits: NULL = public email, else the noreply
-- address (the 1.0 behaviour); 0 = always the noreply address; otherwise a confirmed user_emails.id.
ALTER TABLE users ADD COLUMN commit_email_id INTEGER;

-- The public email is already what gitrs writes in that user's web commits: it is confirmed.
INSERT OR IGNORE INTO user_emails (user_id, email, confirmed_at, created_at)
SELECT id, public_email, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
FROM users WHERE public_email IS NOT NULL AND public_email != '';

-- The verified `email` claim of the identity at its last sign-in.
ALTER TABLE oidc_identities ADD COLUMN email TEXT;

CREATE TABLE user_ssh_keys (
    id           INTEGER PRIMARY KEY,
    user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    title        TEXT NOT NULL,
    key          TEXT NOT NULL,
    fingerprint  TEXT NOT NULL UNIQUE, -- SHA256:...
    usage_type   TEXT NOT NULL DEFAULT 'signing',
    expires_at   TEXT,
    created_at   TEXT NOT NULL,
    last_used_at TEXT
);
CREATE INDEX user_ssh_keys_user ON user_ssh_keys(user_id);

CREATE TABLE user_gpg_keys (
    id            INTEGER PRIMARY KEY,
    user_id       INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    key           TEXT NOT NULL,
    primary_keyid TEXT NOT NULL, -- 16 hex digits
    fingerprint   TEXT NOT NULL UNIQUE,
    emails        TEXT NOT NULL DEFAULT '[]', -- JSON: emails of the key's user ids
    created_at    TEXT NOT NULL
);
CREATE INDEX user_gpg_keys_user ON user_gpg_keys(user_id);

-- Key ids of a GPG key and its subkeys, to find the key of a signature's issuer.
CREATE TABLE gpg_key_ids (
    key_id     TEXT NOT NULL, -- 16 hex digits, uppercase
    gpg_key_id INTEGER NOT NULL REFERENCES user_gpg_keys(id) ON DELETE CASCADE,
    subkey     INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (key_id, gpg_key_id)
);

-- Verification results, computed on first request and dropped when keys or emails change.
CREATE TABLE commit_signatures (
    project_id          INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    sha                 TEXT NOT NULL,
    signature_type      TEXT NOT NULL, -- SSH | PGP
    verification_status TEXT NOT NULL,
    user_id             INTEGER,
    ssh_key_id          INTEGER,
    gpg_key_id          INTEGER,
    key_id              TEXT, -- GPG issuer key id or SSH fingerprint
    valid_until         TEXT, -- the key's expiry: recompute after it
    created_at          TEXT NOT NULL,
    PRIMARY KEY (project_id, sha)
);

ALTER TABLE users ADD COLUMN status_emoji TEXT;
ALTER TABLE users ADD COLUMN status_message TEXT;
ALTER TABLE users ADD COLUMN status_availability TEXT; -- busy | NULL
ALTER TABLE users ADD COLUMN status_clear_at TEXT;
ALTER TABLE users ADD COLUMN location TEXT NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN organization TEXT NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN job_title TEXT NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN website_url TEXT NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN pronouns TEXT NOT NULL DEFAULT '';
