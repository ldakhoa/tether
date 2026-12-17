use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use http::StatusCode;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Value, json};

use crate::library::{self, Actor, Error, Result, denied, invalid, missing};
use crate::secrets;

mod policy;
#[cfg(test)]
mod tests;
pub use policy::{Disk, configure, prune, settings};

const GRACE: i64 = 120;
const MIB: i64 = 1024 * 1024;
const MAX_BYTES: i64 = 100 * MIB;
pub const MAX_SEQ: i64 = 10_000;
pub const MAX_CHUNK: usize = 8 * MIB as usize;

pub(super) fn implicit_end(finished: Option<i64>, lost: bool, now: i64) -> Option<&'static str> {
    if lost {
        Some("runner-lost")
    } else if finished.is_some_and(|time| time < now - GRACE) {
        Some("truncated")
    } else {
        None
    }
}

pub(super) fn summary(row: &Row, closed: Option<&str>, pending: bool) -> rusqlite::Result<Value> {
    let Some(bytes) = row.get::<_, Option<i64>>("bytes")? else {
        if pending {
            return Ok(
                json!({"bytes":0,"ended":closed.is_some(),"endReason":closed,"notRecorded":null,"evicted":false}),
            );
        }
        return Ok(Value::Null);
    };
    let reason = row.get::<_, Option<String>>("reason")?;
    let reason = reason.as_deref().or(closed);
    let missing = row.get::<_, Option<String>>("not_recorded")?;
    Ok(
        json!({"bytes":bytes,"ended":reason.is_some(),"endReason":reason,"notRecorded":missing,"evicted":row.get::<_,bool>("evicted")?}),
    )
}

pub struct Target {
    pub run: String,
    pub index: i64,
}

struct Video {
    meta: Value,
    file: Option<String>,
    bytes: i64,
    next: i64,
    last: Option<i64>,
    reason: Option<String>,
    closed: Option<&'static str>,
}

impl Video {
    fn end(&self) -> Option<&str> {
        self.reason.as_deref().or(self.closed)
    }

    fn file(&self) -> Result<&str> {
        self.file
            .as_deref()
            .filter(|name| secrets::well_formed(name))
            .ok_or_else(|| Error(StatusCode::GONE, "This video has been removed.".into()))
    }
}

pub struct Chunk<'data> {
    pub seq: i64,
    pub start_ms: i64,
    pub keyframe: bool,
    pub data: &'data [u8],
}

pub struct Download {
    pub file: Option<File>,
    pub length: u64,
    pub etag: Option<String>,
}

fn ended() -> Error {
    Error(StatusCode::CONFLICT, "This video has already ended.".into())
}

fn append_bytes(folder: &Path, name: &str, offset: u64, bytes: &[u8]) -> io::Result<File> {
    std::fs::create_dir_all(folder)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create(offset == 0)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(folder.join(name))?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() < offset {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if meta.len() > offset {
        file.set_len(offset)?;
    }
    file.seek(SeekFrom::Start(offset))?;
    if let Err(error) = file.write_all(bytes) {
        let _ = file.set_len(offset);
        return Err(error);
    }
    Ok(file)
}

impl Target {
    fn key(&self) -> (&str, i64) {
        (&self.run, self.index)
    }

    pub fn authorize(
        &self,
        database: &Connection,
        actor: &Actor,
        now: i64,
    ) -> Result<Option<&'static str>> {
        let (owner,finished,lost) = database.query_row("SELECT r.owner,r.finished_at,r.finished_by IS 'hub' FROM flow_runs r JOIN flow_cases c ON c.run_id=r.id WHERE r.id=?1 AND c.idx=?2", self.key(), |row| Ok((row.get::<_,String>(0)?,row.get(1)?,row.get(2)?)))?;
        if owner != actor.id && owner != super::writer(actor) {
            return Err(denied());
        }
        Ok(implicit_end(finished, lost, now))
    }

    fn read(&self, database: &Connection, now: i64) -> Result<Video> {
        Ok(database.query_row("SELECT v.*,r.finished_at,r.finished_by IS 'hub' AS lost FROM flow_videos v JOIN flow_runs r ON v.run_id=r.id WHERE run_id=?1 AND idx=?2", self.key(), |row| Ok(Video {
            meta: super::json_column(row,"meta")?, file:row.get("file")?, bytes:row.get("bytes")?, next:row.get("next_seq")?, last:row.get("last_seq")?, reason:row.get("reason")?,
            closed:implicit_end(row.get("finished_at")?,row.get("lost")?,now),
        }))?)
    }

    fn touch(&self, database: &Connection, now: i64) -> Result<()> {
        database.execute(
            "UPDATE flow_runs SET updated_at=?2 WHERE id=?1 AND finished_at IS NULL",
            params![self.run, now],
        )?;
        Ok(())
    }

    pub fn open(
        &self,
        database: &Connection,
        actor: &Actor,
        meta: &Value,
        now: i64,
    ) -> Result<(StatusCode, Value)> {
        let closed = self.authorize(database, actor, now)?;
        if meta["formatVersion"].as_i64() != Some(1) {
            return Err(invalid("Unsupported video format version."));
        }
        if meta.get("notRecorded").is_some_and(|value| {
            !value.is_null() && !matches!(value.as_str(), Some("jpeg" | "no-keyframe"))
        }) {
            return Err(invalid("Invalid video capture status."));
        }
        let previous = database.query_row("SELECT next_seq,reason IS NOT NULL OR file IS NULL FROM flow_videos WHERE run_id=?1 AND idx=?2", self.key(), |row| Ok((row.get::<_,i64>(0)?,row.get::<_,bool>(1)?))).optional()?;
        if closed == Some("truncated") || previous.is_some_and(|(_, done)| done) {
            return Err(ended());
        }
        if let Some((next, _)) = previous {
            return Ok((StatusCode::OK, json!({"ok":true,"nextSeq":next})));
        }
        if closed.is_some() {
            return Err(ended());
        }
        database.execute(
            "INSERT INTO flow_videos(run_id,idx,meta,file) VALUES(?1,?2,?3,?4)",
            params![
                self.run,
                self.index,
                meta.to_string(),
                secrets::random_secret()
            ],
        )?;
        self.touch(database, now)?;
        Ok((StatusCode::CREATED, json!({"ok":true,"nextSeq":0})))
    }

    fn stop(&self, database: &Connection, reason: &str, last: i64, now: i64) -> Result<()> {
        database.execute("UPDATE flow_videos SET reason=?3,last_seq=MAX(next_seq-1,?4) WHERE run_id=?1 AND idx=?2 AND reason IS NULL",params![self.run,self.index,reason,last])?;
        self.touch(database, now)
    }

    pub fn finish(
        &self,
        database: &Connection,
        actor: &Actor,
        fields: &Value,
        now: i64,
    ) -> Result<Value> {
        self.authorize(database, actor, now)?;
        let reason = fields["reason"]
            .as_str()
            .filter(|reason| {
                matches!(
                    *reason,
                    "done"
                        | "cancelled"
                        | "size-limit"
                        | "storage-full"
                        | "runner-lost"
                        | "truncated"
                )
            })
            .ok_or_else(|| invalid("Unknown video end reason."))?;
        let last = fields["lastSeq"]
            .as_i64()
            .filter(|value| (-1..=MAX_SEQ).contains(value))
            .ok_or_else(|| invalid("Invalid last video sequence number."))?;
        if self.read(database, now)?.end().is_none() {
            self.stop(database, reason, last, now)?;
        }
        Ok(json!({"ok":true}))
    }

    pub fn append(
        &self,
        database: &mut Connection,
        actor: &Actor,
        folder: &Path,
        chunk: Chunk<'_>,
        now: i64,
        disk: impl Fn() -> io::Result<Disk>,
    ) -> Result<(StatusCode, Value)> {
        self.authorize(database, actor, now)?;
        if !(0..=MAX_SEQ).contains(&chunk.seq) || chunk.data.is_empty() || chunk.start_ms < 0 {
            return Err(invalid("Invalid video chunk."));
        }
        if chunk.data.len() > MAX_CHUNK {
            return Err(library::invalid("Video chunk exceeds 8 MiB."));
        }
        let video = self.read(database, now)?;
        let name = video.file()?;
        if video.end().is_some() {
            return Err(ended());
        }
        if chunk.seq < video.next {
            return Ok((
                StatusCode::OK,
                json!({"ok":true,"duplicate":true,"nextSeq":video.next}),
            ));
        }
        let bytes = chunk.data.len() as i64;
        if video.bytes + bytes > MAX_BYTES {
            self.stop(database, "size-limit", video.next - 1, now)?;
            return Ok((
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({"reason":"size-limit","error":"This video reached its 100 MiB limit."}),
            ));
        }
        let mut save = || -> Result<File> {
            let transaction = database.transaction()?;
            let enough = policy::make_room(&transaction, now, disk()?, bytes)?;
            transaction.commit()?;
            if !enough {
                return Err(Error(StatusCode::INSUFFICIENT_STORAGE, String::new()));
            }
            library::discard(database, folder)?;
            if disk()?.room() < bytes {
                return Err(Error(StatusCode::INSUFFICIENT_STORAGE, String::new()));
            }
            Ok(append_bytes(folder, name, video.bytes as u64, chunk.data)?)
        };
        let file = match save() {
            Ok(file) => file,
            Err(Error(StatusCode::INSUFFICIENT_STORAGE, _)) => {
                self.stop(database, "storage-full", video.next - 1, now)?;
                return Ok((
                    StatusCode::INSUFFICIENT_STORAGE,
                    json!({"reason":"storage-full","error":"The hub has no room for more video."}),
                ));
            }
            Err(error) => return Err(error),
        };
        let mut commit = || -> Result<()> {
            let transaction = database.transaction()?;
            transaction.execute("INSERT INTO video_chunks(run_id,idx,seq,offset,length,start_ms,keyframe) VALUES(?1,?2,?3,?4,?5,?6,?7)",params![self.run,self.index,chunk.seq,video.bytes,bytes,chunk.start_ms,chunk.keyframe])?;
            transaction.execute(
                "UPDATE flow_videos SET bytes=bytes+?3,next_seq=?4 WHERE run_id=?1 AND idx=?2",
                params![self.run, self.index, bytes, chunk.seq + 1],
            )?;
            self.touch(&transaction, now)?;
            transaction.commit()?;
            Ok(())
        };
        if let Err(error) = commit() {
            let _ = file.set_len(video.bytes as u64);
            return Err(error);
        }
        Ok((StatusCode::OK, json!({"ok":true,"nextSeq":chunk.seq+1})))
    }

    pub fn index(&self, database: &Connection, now: i64) -> Result<Value> {
        let video = self.read(database, now)?;
        let mut chunks = Vec::new();
        let mut gaps = Vec::new();
        let mut next = 0;
        let mut statement=database.prepare("SELECT seq,offset,length,start_ms,keyframe FROM video_chunks WHERE run_id=?1 AND idx=?2 ORDER BY seq")?;
        let mut rows = statement.query(self.key())?;
        while let Some(row) = rows.next()? {
            let seq = row.get::<_, i64>(0)?;
            gaps.extend(next..seq);
            next = seq + 1;
            chunks.push(json!({"seq":seq,"offset":row.get::<_,i64>(1)?,"length":row.get::<_,i64>(2)?,"startMs":row.get::<_,i64>(3)?,"keyframe":row.get::<_,bool>(4)?}));
        }
        if let Some(last) = video.last {
            gaps.extend(next..=last);
        }
        Ok(
            json!({"meta":video.meta,"bytes":video.bytes,"ended":video.end().is_some(),"endReason":video.end(),"evicted":video.file.is_none(),"chunks":chunks,"gaps":gaps}),
        )
    }

    pub fn download(&self, database: &Connection, folder: &Path, now: i64) -> Result<Download> {
        let video = self.read(database, now)?;
        let name = video.file()?;
        let length = video.bytes as u64;
        let file = if length == 0 {
            None
        } else {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(folder.join(name))
                .map_err(|_| missing())?;
            if file.metadata()?.len() < length {
                return Err(missing());
            }
            Some(file)
        };
        Ok(Download {
            file,
            length,
            etag: video.end().map(|_| format!("\"{}\"", secrets::hash(name))),
        })
    }
}
