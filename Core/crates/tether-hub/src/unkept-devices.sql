-- The devices of bookings with retention `none`, so that nothing of them is stored later: one row
-- per hold. `session` is the device's id in the API and `owner` the account that held it.
CREATE TABLE unkept_devices (
    hold TEXT PRIMARY KEY,
    session TEXT NOT NULL,
    owner TEXT NOT NULL,
    since INTEGER NOT NULL,
    -- NULL while the hold runs.
    ended INTEGER
) WITHOUT ROWID;
CREATE INDEX unkept_devices_by_session ON unkept_devices (session);
CREATE INDEX unkept_devices_by_owner ON unkept_devices (owner);
