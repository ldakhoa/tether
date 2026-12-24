-- What an iOS build runs on, `simulator` or `device`. NULL for an APK, which serves both. Until now
-- the library took nothing but simulator builds.
ALTER TABLE builds ADD COLUMN target TEXT;
UPDATE builds SET target='simulator' WHERE platform='ios';
-- The oldest iOS version the build names. NULL for an APK and for a build uploaded before.
ALTER TABLE builds ADD COLUMN minimum_os TEXT;
