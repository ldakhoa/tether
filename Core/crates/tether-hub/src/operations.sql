-- Operational history: typed events, finished bookings, refusals counted per hour, and alerts.
-- No free text: every column is a time, an id or label that exists for the purpose, an
-- enumerated code or a number. See docs/fleet-security.md for what is kept and for how long.

-- Names the event sequence of this database, so that a cursor from another hub or from the
-- in-memory journal of an older hub is recognized as foreign.
CREATE TABLE ops_stream (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    stream TEXT NOT NULL
);
INSERT INTO ops_stream (id, stream) VALUES (1, lower(hex(randomblob(8))));

CREATE TABLE ops_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- Seconds since 1970.
    at INTEGER NOT NULL,
    -- The typed event name, such as `worker.connected`.
    event TEXT NOT NULL,
    -- The Mac's id and the label it had at the time, or an alert destination's name.
    host_id TEXT,
    label TEXT,
    booking TEXT,
    device TEXT,
    -- The token id or member id the event concerns.
    actor TEXT,
    -- An enumerated reason code.
    reason TEXT,
    number INTEGER,
    -- How many more times the same event happened in the minute after the row before it.
    repeated INTEGER NOT NULL DEFAULT 0,
    connection INTEGER
);
CREATE INDEX ops_events_by_time ON ops_events (at);
CREATE INDEX ops_events_by_event ON ops_events (event, id);
CREATE INDEX ops_events_by_host ON ops_events (host_id, id);

-- One row per finished grant: a booking that reached a device.
CREATE TABLE usage_grants (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    started INTEGER NOT NULL,
    ended INTEGER NOT NULL,
    host_id TEXT NOT NULL,
    model TEXT,
    platform TEXT,
    token_id TEXT,
    member_id TEXT,
    run_id TEXT,
    -- How the booking ended (`ended`, `expired`, `cancelled`, ...) and why, as codes.
    outcome TEXT NOT NULL,
    reason TEXT,
    -- Milliseconds.
    queue_ms INTEGER,
    attach_ms INTEGER,
    ready_ms INTEGER,
    first_reply_ms INTEGER,
    boot_reply_ms INTEGER,
    first_frame_ms INTEGER,
    granted_ms INTEGER
);
CREATE INDEX usage_grants_by_end ON usage_grants (ended);
CREATE INDEX usage_grants_by_device ON usage_grants (host_id, model, ended);
CREATE INDEX usage_grants_by_token ON usage_grants (token_id, ended);

-- Requests the hub refused, counted per hour, token and reason.
CREATE TABLE usage_refusals (
    -- Hours since 1970.
    hour INTEGER NOT NULL,
    token_id TEXT NOT NULL,
    reason TEXT NOT NULL,
    count INTEGER NOT NULL,
    PRIMARY KEY (hour, token_id, reason)
) WITHOUT ROWID;

-- Alert messages waiting to be delivered, like review webhooks. `delivery` names the message
-- for every attempt, so that a receiver can recognize a repeat.
CREATE TABLE alert_deliveries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    delivery TEXT NOT NULL,
    destination TEXT NOT NULL,
    body BLOB NOT NULL,
    occurred_at INTEGER NOT NULL,
    next_at INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX alert_deliveries_by_destination ON alert_deliveries (destination, next_at);

-- Which alerts are raised, so that each is sent once until it clears. `subject` is a Mac's id,
-- with a device id or a file name where one Mac or the hub can have several at once.
CREATE TABLE alert_state (
    kind TEXT NOT NULL,
    subject TEXT NOT NULL,
    raised_at INTEGER NOT NULL,
    last_sent INTEGER NOT NULL,
    PRIMARY KEY (kind, subject)
) WITHOUT ROWID;

-- Macs whose last connection was a disposable worker's that ended as it should: they are not
-- missed while they are away.
CREATE TABLE alert_quiet (
    host_id TEXT PRIMARY KEY,
    since INTEGER NOT NULL
) WITHOUT ROWID;
