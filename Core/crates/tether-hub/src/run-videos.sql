CREATE TABLE video_policy (
    id INTEGER PRIMARY KEY CHECK (id=1),
    pass_days INTEGER NOT NULL CHECK (pass_days BETWEEN 0 AND 365),
    cap_mb INTEGER NOT NULL CHECK (cap_mb BETWEEN 100 AND 10485760)
);
INSERT INTO video_policy VALUES (1,3,20480);
CREATE TABLE flow_videos (
    run_id TEXT NOT NULL,
    idx INTEGER NOT NULL,
    meta TEXT NOT NULL,
    file TEXT UNIQUE,
    bytes INTEGER NOT NULL DEFAULT 0,
    next_seq INTEGER NOT NULL DEFAULT 0,
    last_seq INTEGER,
    reason TEXT,
    PRIMARY KEY (run_id,idx),
    FOREIGN KEY (run_id,idx) REFERENCES flow_cases(run_id,idx) ON DELETE CASCADE
) WITHOUT ROWID;
CREATE TABLE video_chunks (
    run_id TEXT NOT NULL,
    idx INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    offset INTEGER NOT NULL,
    length INTEGER NOT NULL,
    start_ms INTEGER NOT NULL,
    keyframe INTEGER NOT NULL,
    PRIMARY KEY (run_id,idx,seq),
    FOREIGN KEY (run_id,idx) REFERENCES flow_videos(run_id,idx) ON DELETE CASCADE
) WITHOUT ROWID;
CREATE TRIGGER delete_flow_video AFTER DELETE ON flow_videos WHEN OLD.file IS NOT NULL BEGIN
    INSERT INTO discarded_files VALUES(OLD.file);
END;
CREATE TRIGGER evict_flow_video AFTER UPDATE OF file ON flow_videos WHEN OLD.file IS NOT NULL AND NEW.file IS NULL BEGIN
    INSERT INTO discarded_files VALUES(OLD.file);
END;
