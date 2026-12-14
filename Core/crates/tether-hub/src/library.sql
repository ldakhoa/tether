CREATE TABLE apps (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    ios TEXT UNIQUE,
    android TEXT UNIQUE,
    unassigned INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX apps_unassigned ON apps(unassigned) WHERE unassigned = 1;
CREATE TABLE builds (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    app_id INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
    platform TEXT NOT NULL CHECK (platform IN ('ios','android')),
    bundle_id TEXT,
    file_version TEXT,
    file_number TEXT,
    version_name TEXT,
    build_number TEXT,
    label TEXT,
    status TEXT,
    uploader TEXT NOT NULL,
    uploaded_at INTEGER NOT NULL,
    completed_at INTEGER,
    delete_after INTEGER,
    file TEXT NOT NULL UNIQUE,
    bytes INTEGER NOT NULL
);
CREATE INDEX builds_by_app ON builds(app_id,id DESC);
CREATE INDEX builds_scheduled ON builds(delete_after) WHERE delete_after IS NOT NULL;
CREATE TABLE comments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    build_id INTEGER NOT NULL REFERENCES builds(id) ON DELETE CASCADE,
    author_id TEXT NOT NULL,
    author TEXT NOT NULL,
    body TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    file TEXT UNIQUE,
    mime TEXT
);
CREATE INDEX comments_by_build ON comments(build_id,id);
CREATE TABLE recordings (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    build_id INTEGER NOT NULL REFERENCES builds(id) ON DELETE CASCADE,
    author TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    file TEXT NOT NULL UNIQUE,
    mime TEXT NOT NULL,
    bytes INTEGER NOT NULL
);
CREATE INDEX recordings_by_build ON recordings(build_id,id DESC);
CREATE INDEX recordings_expiring ON recordings(expires_at);
CREATE TABLE discarded_files (file TEXT PRIMARY KEY NOT NULL);
CREATE TRIGGER remove_build AFTER DELETE ON builds BEGIN
    INSERT INTO discarded_files VALUES(OLD.file);
END;
CREATE TRIGGER remove_image AFTER DELETE ON comments WHEN OLD.file IS NOT NULL BEGIN
    INSERT INTO discarded_files VALUES(OLD.file);
END;
CREATE TRIGGER remove_recording AFTER DELETE ON recordings BEGIN
    INSERT INTO discarded_files VALUES(OLD.file);
END;
