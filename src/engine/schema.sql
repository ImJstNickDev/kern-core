CREATE TABLE IF NOT EXISTS e_install(
    key TEXT PRIMARY KEY, active TEXT, hold INTEGER NOT NULL, generation INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS e_history(
    seq INTEGER PRIMARY KEY, key TEXT NOT NULL, active TEXT NOT NULL,
    revision TEXT NOT NULL, at INTEGER NOT NULL DEFAULT(unixepoch()),
    FOREIGN KEY(key) REFERENCES e_install(key)
);
CREATE INDEX IF NOT EXISTS e_history_by_key ON e_history(key,seq DESC);
CREATE TABLE IF NOT EXISTS e_revisions(
    key TEXT NOT NULL, revision TEXT NOT NULL, PRIMARY KEY(key,revision)
);
CREATE TABLE IF NOT EXISTS e_observed(
    key TEXT NOT NULL, branch TEXT NOT NULL, commit_oid TEXT NOT NULL, PRIMARY KEY(key,branch)
);
CREATE TABLE IF NOT EXISTS e_journal(
    op TEXT PRIMARY KEY, phase TEXT NOT NULL, key TEXT, revision TEXT
);
CREATE TABLE IF NOT EXISTS e_shims(
    name TEXT PRIMARY KEY, key TEXT NOT NULL, command TEXT NOT NULL, fingerprint TEXT NOT NULL,
    dev TEXT NOT NULL, inode TEXT NOT NULL, dir TEXT NOT NULL, temp TEXT,
    removing INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS e_purge(key TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS e_branch_checks(
    key TEXT NOT NULL, branch TEXT NOT NULL, commit_oid TEXT, status TEXT NOT NULL,
    checked_at INTEGER NOT NULL, last_good TEXT, PRIMARY KEY(key,branch)
);
CREATE TABLE IF NOT EXISTS e_release_candidates(
    key TEXT NOT NULL, policy TEXT NOT NULL, candidate TEXT NOT NULL, PRIMARY KEY(key,policy)
);
