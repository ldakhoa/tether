CREATE TABLE webhooks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    url TEXT NOT NULL UNIQUE,
    enabled INTEGER NOT NULL,
    secret TEXT,
    created_at INTEGER NOT NULL
);
CREATE TABLE review_deliveries (
    id INTEGER PRIMARY KEY,
    delivery TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(16)))),
    webhook_id INTEGER NOT NULL REFERENCES webhooks(id) ON DELETE CASCADE,
    build_id INTEGER NOT NULL REFERENCES builds(id) ON DELETE CASCADE,
    app_id INTEGER NOT NULL,
    status TEXT NOT NULL,
    occurred_at INTEGER NOT NULL DEFAULT (unixepoch()),
    next_at INTEGER NOT NULL DEFAULT (unixepoch()),
    attempts INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX due_reviews ON review_deliveries(next_at);
CREATE INDEX webhook_reviews ON review_deliveries(webhook_id);
CREATE TRIGGER cancel_reviews AFTER UPDATE ON webhooks
WHEN NEW.enabled = 0 OR NEW.url <> OLD.url OR NEW.secret IS NOT OLD.secret BEGIN
    DELETE FROM review_deliveries WHERE webhook_id = NEW.id;
END;
CREATE TRIGGER queue_reviews AFTER UPDATE OF status ON builds
WHEN NEW.status IN ('Done', 'Rejected') AND NEW.status IS NOT OLD.status BEGIN
    INSERT INTO review_deliveries(webhook_id, build_id, app_id, status)
        SELECT id, NEW.id, NEW.app_id, NEW.status FROM webhooks WHERE enabled = 1;
    DELETE FROM review_deliveries WHERE id <= (
        SELECT id FROM review_deliveries ORDER BY id DESC LIMIT 1 OFFSET 4096
    );
END;
