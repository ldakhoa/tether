-- The bookings that wait until it is their turn, so that a restart of the hub costs nobody the
-- place in line: one row while the booking waits. `since` is in milliseconds since 1970, and
-- `restarts` counts how often the hub started again since.
CREATE TABLE booking_turns (
    request_hash TEXT PRIMARY KEY,
    since INTEGER NOT NULL,
    restarts INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
