-- The saves of held devices, so that a booking's receipt says how its save ended also after the
-- hub started again. `save` is the hub's own id of the save, which the Mac's pool reports the end
-- with, and `request` the booking as in `booking_requests`.
CREATE TABLE baseline_saves (
    save TEXT PRIMARY KEY,
    request TEXT NOT NULL,
    name TEXT NOT NULL,
    asked INTEGER NOT NULL,
    -- `saving`, `saved` or `failed`.
    state TEXT NOT NULL,
    reason TEXT,
    digest TEXT
) WITHOUT ROWID;
