ALTER TABLE flow_cases ADD COLUMN screenshot TEXT;
ALTER TABLE flow_cases ADD COLUMN screenshot_mime TEXT;
CREATE UNIQUE INDEX flow_screenshots ON flow_cases(screenshot) WHERE screenshot IS NOT NULL;
CREATE TRIGGER remove_flow_screenshot AFTER DELETE ON flow_cases WHEN OLD.screenshot IS NOT NULL BEGIN
    INSERT INTO discarded_files VALUES(OLD.screenshot);
END;
CREATE TRIGGER replace_flow_screenshot AFTER UPDATE OF screenshot ON flow_cases
WHEN OLD.screenshot IS NOT NULL AND OLD.screenshot IS NOT NEW.screenshot BEGIN
    INSERT INTO discarded_files VALUES(OLD.screenshot);
END;
