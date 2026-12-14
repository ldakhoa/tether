CREATE TABLE flow_runs (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    build_id INTEGER REFERENCES builds(id) ON DELETE CASCADE,
    owner TEXT NOT NULL,
    author TEXT NOT NULL,
    client TEXT NOT NULL,
    ci TEXT,
    reset_requested INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'running',
    failure_kind TEXT,
    message TEXT,
    exit_code INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    finished_at INTEGER,
    finished_by TEXT
);
CREATE INDEX flow_runs_by_build ON flow_runs(build_id,seq DESC);
CREATE INDEX flow_runs_by_status ON flow_runs(status,seq DESC);
CREATE TABLE flow_cases (
    run_id TEXT NOT NULL REFERENCES flow_runs(id) ON DELETE CASCADE,
    idx INTEGER NOT NULL,
    name TEXT NOT NULL,
    file TEXT,
    status TEXT NOT NULL DEFAULT 'pending',
    device TEXT,
    result TEXT,
    started_at INTEGER,
    PRIMARY KEY(run_id,idx)
) WITHOUT ROWID;
CREATE TABLE flow_devices (
    run_id TEXT NOT NULL REFERENCES flow_runs(id) ON DELETE CASCADE,
    session TEXT NOT NULL,
    device TEXT NOT NULL,
    PRIMARY KEY(run_id,session)
) WITHOUT ROWID;
