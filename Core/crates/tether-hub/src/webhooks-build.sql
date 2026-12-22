ALTER TABLE review_deliveries ADD COLUMN platform TEXT;
ALTER TABLE review_deliveries ADD COLUMN version_name TEXT;
ALTER TABLE review_deliveries ADD COLUMN build_number TEXT;
DROP TRIGGER queue_reviews;
CREATE TRIGGER queue_reviews AFTER UPDATE OF status ON builds
WHEN NEW.status IN ('Done', 'Rejected') AND NEW.status IS NOT OLD.status BEGIN
    INSERT INTO review_deliveries(webhook_id, build_id, app_id, status, platform, version_name, build_number)
        SELECT id, NEW.id, NEW.app_id, NEW.status, NEW.platform,
            COALESCE(NEW.version_name, NEW.file_version), COALESCE(NEW.build_number, NEW.file_number)
        FROM webhooks WHERE enabled = 1;
    DELETE FROM review_deliveries WHERE id <= (
        SELECT id FROM review_deliveries ORDER BY id DESC LIMIT 1 OFFSET 4096
    );
END;
