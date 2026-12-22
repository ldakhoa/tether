-- The ABI folders of an APK's native libraries, comma separated. NULL for an iOS build and for
-- a build uploaded before the hub read them.
ALTER TABLE builds ADD COLUMN abis TEXT;
