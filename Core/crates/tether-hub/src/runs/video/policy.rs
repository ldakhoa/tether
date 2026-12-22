use std::path::Path;

use rusqlite::{Connection, params};
use serde_json::{Value, json};

use super::{GRACE, MIB};
use crate::library::{Result, invalid};

struct Policy {
    pass_days: i64,
    cap_mb: i64,
    usage: i64,
}

impl Policy {
    fn read(database: &Connection) -> rusqlite::Result<Self> {
        database.query_row("SELECT pass_days,cap_mb,(SELECT COALESCE(sum(bytes),0) FROM flow_videos WHERE file IS NOT NULL)
            FROM video_policy WHERE id=1", [], |row| Ok(Self {pass_days: row.get(0)?,cap_mb:row.get(1)?,usage:row.get(2)?}))
    }

    fn cap(&self) -> i64 {
        self.cap_mb * MIB
    }
}

#[derive(Clone, Copy)]
pub struct Disk {
    pub available: i64,
    pub reserve: i64,
}

impl Disk {
    pub fn inspect(folder: &Path) -> std::io::Result<Self> {
        let stat = rustix::fs::statvfs(folder)?;
        let bytes =
            |blocks: u64| i64::try_from(blocks.saturating_mul(stat.f_frsize)).unwrap_or(i64::MAX);
        Ok(Self {
            available: bytes(stat.f_bavail),
            reserve: (bytes(stat.f_blocks) / 10).max(1024 * MIB),
        })
    }

    /// The reserve with `min_free` (the `min-free-disk` setting) where that is more.
    pub fn keeping(mut self, min_free: u64) -> Self {
        self.reserve = self
            .reserve
            .max(i64::try_from(min_free).unwrap_or(i64::MAX));
        self
    }

    pub fn room(self) -> i64 {
        self.available - self.reserve
    }
}

pub fn settings(database: &Connection, disk: Disk) -> Result<Value> {
    let policy = Policy::read(database)?;
    let effective = policy
        .cap()
        .min(policy.usage.saturating_add(disk.room().max(0)));
    Ok(
        json!({"video_pass_retention_days":policy.pass_days,"video_storage_cap_mb":policy.cap_mb,
        "video_usage_bytes":policy.usage,"video_effective_cap_bytes":effective}),
    )
}

pub fn configure(database: &Connection, fields: &Value, now: i64) -> Result<Value> {
    let mut policy = Policy::read(database)?;
    let number = |value: &Value| {
        value.as_i64().or_else(|| {
            let text = value.as_str()?;
            text.bytes()
                .all(|byte| byte.is_ascii_digit())
                .then(|| text.parse().ok())
                .flatten()
        })
    };
    let fields = fields
        .as_object()
        .filter(|fields| !fields.is_empty())
        .ok_or_else(|| invalid("Provide a video retention setting."))?;
    for (key, value) in fields {
        match key.as_str() {
            "video_pass_retention_days" => {
                policy.pass_days = number(value)
                    .filter(|days| (0..=365).contains(days))
                    .ok_or_else(|| invalid("Keep passed videos for 0 to 365 whole days."))?
            }
            "video_storage_cap_mb" => {
                policy.cap_mb = number(value)
                    .filter(|limit| (100..=10_485_760).contains(limit))
                    .ok_or_else(|| invalid("Choose a whole number from 100 to 10485760 MiB."))?
            }
            _ => return Err(invalid("Unknown video setting.")),
        }
    }
    database.execute(
        "UPDATE video_policy SET pass_days=?1,cap_mb=?2 WHERE id=1",
        params![policy.pass_days, policy.cap_mb],
    )?;
    prune(database, now)?;
    Ok(json!({"ok":true}))
}

const ELIGIBLE: &str = "FROM flow_videos v JOIN flow_runs r ON r.id=v.run_id JOIN flow_cases c USING(run_id,idx)
    WHERE v.file IS NOT NULL AND r.finished_at IS NOT NULL AND (v.reason IS NOT NULL OR r.finished_by='hub' OR r.finished_at < ?1)";

fn evict(
    database: &Connection,
    now: i64,
    needed: i64,
    require_room: bool,
) -> rusqlite::Result<bool> {
    if needed <= 0 {
        return Ok(true);
    }
    let mut candidates = database.prepare(&format!("SELECT v.file,v.bytes {ELIGIBLE} AND v.bytes>0 ORDER BY c.status='passed' DESC,r.finished_at,r.seq,v.idx"))?;
    let mut found = 0;
    let mut files = Vec::new();
    let mut rows = candidates.query([now - GRACE])?;
    while let Some(row) = rows.next()? {
        found += row.get::<_, i64>(1)?;
        files.push(row.get::<_, String>(0)?);
        if found >= needed {
            break;
        }
    }
    if require_room && found < needed {
        return Ok(false);
    }
    let mut remove = database.prepare("UPDATE flow_videos SET file=NULL WHERE file=?1")?;
    for file in files {
        remove.execute([file])?;
    }
    Ok(true)
}

pub(super) fn make_room(
    database: &Connection,
    now: i64,
    disk: Disk,
    bytes: i64,
) -> rusqlite::Result<bool> {
    let policy = Policy::read(database)?;
    let needed = (policy.usage - policy.cap())
        .max(-disk.room())
        .saturating_add(bytes);
    evict(database, now, needed, true)
}

pub fn prune(database: &Connection, now: i64) -> rusqlite::Result<()> {
    database.execute(&format!("UPDATE flow_videos SET file=NULL WHERE file IN (SELECT v.file {ELIGIBLE}
        AND c.status='passed' AND r.finished_at <= ?2 - (SELECT pass_days * 86400 FROM video_policy WHERE id=1))"),params![now-GRACE,now])?;
    let policy = Policy::read(database)?;
    evict(database, now, policy.usage - policy.cap(), false)?;
    Ok(())
}
