-- Whether somebody held a device of the Mac when the hub last heard of it. A Mac that went away
-- with a hold is not taken off the list by `host-retention`: nobody confirmed how the hold ended.
ALTER TABLE hosts_seen ADD COLUMN holding INTEGER NOT NULL DEFAULT 0;
