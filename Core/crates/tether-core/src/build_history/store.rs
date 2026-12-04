//! Tether's own copy of the build history, so builds outlive the logs Xcode deletes when
//! DerivedData is cleaned.
//!
//! A JSON Lines file: a header line `{"format":"tether.build-history","version":N}`, then one
//! [`BuildRecord`] per line. New builds are appended; the file is rewritten (to a temporary
//! file, then renamed over the old one) only to upgrade an older version or to drop a line
//! that a crash left half written.
//!
//! Records are read leniently: missing fields take their defaults and unknown fields are
//! ignored, so adding a field needs no new version. A version is for changes old readers would
//! get wrong; [`upgrade`] turns each older record into the current shape. A file written by a
//! newer Tether is read as far as it can be and never written.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::BuildRecord;

pub const FORMAT: &str = "tether.build-history";
pub const VERSION: u64 = 1;

#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    /// False for a file from a newer Tether: it is read, never written.
    writable: bool,
}

#[derive(Debug, Default)]
pub struct Loaded {
    pub records: Vec<BuildRecord>,
    /// Lines that were not records, skipped.
    pub skipped: usize,
    /// The version the file had, before any upgrade.
    pub version: u64,
}

impl Store {
    /// Opens the store at `path`, creating nothing until the first write. Upgrades an older
    /// file and repairs a torn last line in place.
    pub fn open(path: &Path) -> std::io::Result<(Self, Loaded)> {
        let mut store = Self {
            path: path.to_owned(),
            writable: true,
        };
        let data = match std::fs::read(path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok((
                    store,
                    Loaded {
                        version: VERSION,
                        ..Default::default()
                    },
                ));
            }
            Err(e) => return Err(e),
        };
        let mut loaded = Loaded::default();
        // A last line without its newline was cut short by a crash while appending.
        let ends_cleanly = data.is_empty() || data.ends_with(b"\n");
        let lines = data.split(|b| *b == b'\n');
        let mut header_seen = false;
        for line in lines.filter(|l| !l.iter().all(u8::is_ascii_whitespace)) {
            let Ok(value) = serde_json::from_slice::<Value>(line) else {
                loaded.skipped += 1;
                continue;
            };
            if !header_seen {
                header_seen = true;
                if value.get("format").and_then(Value::as_str) == Some(FORMAT) {
                    loaded.version = value.get("version").and_then(Value::as_u64).unwrap_or(0);
                    continue;
                }
                // No header: the oldest layout there could be.
                loaded.version = 0;
            }
            match serde_json::from_value::<BuildRecord>(upgrade(value, loaded.version)) {
                Ok(record) => loaded.records.push(record),
                Err(_) => loaded.skipped += 1,
            }
        }
        if !header_seen {
            loaded.version = VERSION;
        }
        if loaded.version > VERSION {
            store.writable = false;
        } else if loaded.version < VERSION || loaded.skipped > 0 || !ends_cleanly {
            store.rewrite(&loaded.records)?;
        }
        Ok((store, loaded))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_writable(&self) -> bool {
        self.writable
    }

    /// Appends `records`, writing the header first when the file is new.
    pub fn append(&self, records: &[BuildRecord]) -> std::io::Result<()> {
        if records.is_empty() || !self.writable {
            return Ok(());
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        let mut text = String::new();
        if file.metadata()?.len() == 0 {
            text.push_str(&header());
            text.push('\n');
        }
        for record in records {
            text.push_str(&serde_json::to_string(record).map_err(std::io::Error::other)?);
            text.push('\n');
        }
        // One write, so a crash leaves at most one torn line, which the next open drops.
        file.write_all(text.as_bytes())?;
        file.flush()
    }

    /// Replaces the file with the header and `records`.
    pub fn rewrite(&self, records: &[BuildRecord]) -> std::io::Result<()> {
        if !self.writable {
            return Ok(());
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temporary = self
            .path
            .with_extension(format!("jsonl.{}.tmp", std::process::id()));
        {
            let mut file = File::create(&temporary)?;
            let mut text = header();
            text.push('\n');
            for record in records {
                text.push_str(&serde_json::to_string(record).map_err(std::io::Error::other)?);
                text.push('\n');
            }
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
        }
        std::fs::rename(&temporary, &self.path)
    }
}

fn header() -> String {
    json!({"format": FORMAT, "version": VERSION}).to_string()
}

/// One record from a file of `version` in the current shape. Version 1 is the first format, and
/// a file without a header (version 0) can only hold records of that same shape, so there is
/// nothing to change yet; a future version adds its step here, e.g.
/// `if version < 2 { /* rename a field */ }`.
pub fn upgrade(record: Value, version: u64) -> Value {
    let _ = version;
    record
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build_history::tests::record;

    fn temporary_store() -> PathBuf {
        std::env::temp_dir()
            .join(format!("tether-history-{}", uuid::Uuid::new_v4().simple()))
            .join("builds.jsonl")
    }

    #[test]
    fn records_round_trip_through_appends() {
        let path = temporary_store();
        let (store, loaded) = Store::open(&path).unwrap();
        assert!(loaded.records.is_empty());
        assert!(!path.exists(), "opening creates nothing");
        store.append(&[record("A", "Notes", 10.0)]).unwrap();
        store
            .append(&[record("B", "Notes", 20.0), record("C", "Widgets", 30.0)])
            .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with(r#"{"format":"tether.build-history","version":1}"#),
            "{text}"
        );
        assert_eq!(text.lines().count(), 4);
        let (_, loaded) = Store::open(&path).unwrap();
        let ids: Vec<&str> = loaded.records.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["A", "B", "C"]);
        assert_eq!(loaded.records[1], record("B", "Notes", 20.0));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_torn_last_line_is_dropped_and_the_file_repaired() {
        let path = temporary_store();
        let (store, _) = Store::open(&path).unwrap();
        store.append(&[record("A", "Notes", 10.0)]).unwrap();
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(br#"{"id":"B","scheme":"No"#).unwrap();
        drop(file);
        let (store, loaded) = Store::open(&path).unwrap();
        assert_eq!(loaded.records.len(), 1);
        assert_eq!(loaded.skipped, 1);
        store.append(&[record("C", "Notes", 30.0)]).unwrap();
        let (_, loaded) = Store::open(&path).unwrap();
        assert_eq!(loaded.skipped, 0);
        let ids: Vec<&str> = loaded.records.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["A", "C"]);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_file_without_a_header_is_upgraded_to_the_current_version() {
        let path = temporary_store();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let line = serde_json::to_string(&record("A", "Notes", 10.0)).unwrap();
        std::fs::write(&path, format!("{line}\n")).unwrap();
        let (_, loaded) = Store::open(&path).unwrap();
        assert_eq!(loaded.version, 0);
        assert_eq!(loaded.records.len(), 1);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, format!("{}\n{line}\n", header()));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_file_from_a_newer_tether_is_read_but_never_written() {
        let path = temporary_store();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut newer = serde_json::to_value(record("A", "Notes", 10.0)).unwrap();
        newer["somethingNew"] = json!({"nested": true});
        let original =
            format!("{{\"format\":\"tether.build-history\",\"version\":99}}\n{newer}\nnot json\n");
        std::fs::write(&path, &original).unwrap();
        let (store, loaded) = Store::open(&path).unwrap();
        assert_eq!(loaded.version, 99);
        assert_eq!(loaded.records.len(), 1, "unknown fields are ignored");
        assert!(!store.is_writable());
        store.append(&[record("B", "Notes", 20.0)]).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn missing_fields_take_their_defaults() {
        let path = temporary_store();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            format!(
                "{}\n{}\n",
                header(),
                r#"{"id":"A","scheme":"Notes","startedAt":5.0,"duration":2.5}"#
            ),
        )
        .unwrap();
        let (_, loaded) = Store::open(&path).unwrap();
        let record = &loaded.records[0];
        assert_eq!(record.duration, 2.5);
        assert_eq!(record.kind, crate::build_history::BuildKind::Unknown);
        assert_eq!(record.action, crate::build_history::BuildAction::Build);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
