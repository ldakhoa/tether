-- Build requests survive a hub restart. Never re-queue a claimed build.
-- IDs identify tokens, not credentials. No repository URL or worktree here.
CREATE TABLE build_requests (
    id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    agent TEXT NOT NULL,
    project TEXT NOT NULL,
    revision TEXT NOT NULL,
    created INTEGER NOT NULL,
    deadline INTEGER NOT NULL,
    claim TEXT,
    heartbeat INTEGER,
    outcome TEXT
);
CREATE INDEX build_requests_queue ON build_requests (owner, project, agent, created) WHERE outcome IS NULL;
CREATE UNIQUE INDEX build_requests_claim ON build_requests (owner, project, claim) WHERE claim IS NOT NULL;
CREATE INDEX build_requests_created ON build_requests (created);
