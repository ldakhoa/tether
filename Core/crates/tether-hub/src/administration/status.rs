//! What `status` says of the hub's own work beyond its Macs: how many bookings and requests there
//! are, what waits at each Mac, the devices kept ready, the storage, and the alerts. Only counts
//! and times, and no field for a part that is off.

use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;

use http::StatusCode;
use serde_json::{Value, json};

use super::{Answer, ok, refusal};
use crate::fleet::Shared;
use crate::history::History;
use crate::status::{ago, plain, size, span, write_rows, write_table};

/// Adds the work to a running hub's status.
pub(crate) fn add_work(shared: &Shared, status: &mut Value) {
    if let Some((at, result)) = shared.settings_reload() {
        status["hub"]["settings_reload"] = json!({"at": at, "result": result});
    }
    status["pools"] = json!(shared.pool_rows());
    let (mut held, mut waiting, mut ending) = (0, 0, 0);
    for booking in shared.bookings.listed() {
        match (booking.ending, booking.held) {
            (true, _) => ending += 1,
            (false, Some(_)) => held += 1,
            (false, None) => waiting += 1,
        }
    }
    status["booking_states"] = json!({"held": held, "waiting": waiting, "ending": ending});
    status["storage"] = storage(&shared.history, shared.state.path());
    // Without a destination nobody is told anything, so that part is off. A file that cannot be
    // used is reported by `alerts check` and by the log.
    let alerts = crate::alerts::load(shared.state.path()).unwrap_or_default();
    if !alerts.destinations.is_empty() {
        let undelivered = count(&shared.history, "SELECT count(*) FROM alert_deliveries");
        status["alerts"] =
            json!({"destinations": alerts.destinations.len(), "undelivered": undelivered});
    }
}

/// A number the database answers `query` with; null when it cannot be read now.
fn count(history: &History, query: &str) -> Option<i64> {
    (history.database())
        .query_row(query, [], |row| row.get(0))
        .ok()
}

fn storage(history: &History, folder: &Path) -> Value {
    let sum = |files: &str| {
        count(
            history,
            &format!("SELECT coalesce(sum(bytes),0) FROM {files}"),
        )
    };
    let (builds, recordings) = (sum("builds"), sum("recordings"));
    // A video whose file was removed to make room keeps its row, and its size, with the run.
    let videos = sum("flow_videos WHERE file IS NOT NULL");
    let database = history.size_bytes();
    let used = (builds.zip(recordings).zip(videos))
        .map(|((builds, recordings), videos)| builds + recordings + videos)
        .and_then(|files| u64::try_from(files).ok())
        .map(|files| files + database);
    json!({
        "builds_bytes": builds, "recordings_bytes": recordings, "run_videos_bytes": videos,
        "database_bytes": database, "used_bytes": used,
        "free_bytes": free(folder),
    })
}

/// The bytes a file in `folder` may still take.
fn free(folder: &Path) -> Option<u64> {
    let volume = rustix::fs::statvfs(folder).ok()?;
    Some(volume.f_bavail.saturating_mul(volume.f_frsize))
}

/// Writes what [`add_work`] added. A status without it, from an older hub or from a folder no hub
/// runs with, adds nothing.
pub(crate) fn write_work(status: &Value, now: i64, out: &mut impl Write) -> io::Result<()> {
    let hub = &status["hub"];
    if hub["running"] != true || !status["storage"].is_object() {
        return Ok(());
    }
    writeln!(out)?;
    writeln!(
        out,
        "Version {}.",
        plain(hub["version"].as_str().unwrap_or("?"))
    )?;
    let reload = &hub["settings_reload"];
    match reload["result"].as_str() {
        Some("applied") => writeln!(
            out,
            "The settings file was read again {}.",
            ago(reload["at"].as_i64(), now)
        )?,
        Some(_) => writeln!(
            out,
            "The settings file was refused {}; the settings from before stay in force. config check says why.",
            ago(reload["at"].as_i64(), now)
        )?,
        None => {}
    }
    if let Some(expires) = hub["https"]["expires"].as_i64() {
        let left = expires - now;
        if left > 0 {
            writeln!(out, "The HTTPS certificate ends in {}.", days(left))?;
        } else {
            writeln!(out, "The HTTPS certificate has ended.")?;
        }
    }
    let number = |value: &Value| value.as_u64().unwrap_or(0);
    let states = &status["booking_states"];
    writeln!(
        out,
        "Bookings: {} held, {} waiting, {} ending.",
        number(&states["held"]),
        number(&states["waiting"]),
        number(&states["ending"]),
    )?;
    let storage = &status["storage"];
    let bytes = |name: &str| storage[name].as_u64().map_or_else(|| "?".to_owned(), size);
    writeln!(
        out,
        "Storage: {} used (builds {}, recordings {}, run videos {}, database {}), {} free.",
        bytes("used_bytes"),
        bytes("builds_bytes"),
        bytes("recordings_bytes"),
        bytes("run_videos_bytes"),
        bytes("database_bytes"),
        bytes("free_bytes"),
    )?;
    if let Some(destinations) = status["alerts"]["destinations"].as_u64() {
        writeln!(
            out,
            "Alerts: {destinations} {}, {} undelivered.",
            if destinations == 1 {
                "destination"
            } else {
                "destinations"
            },
            number(&status["alerts"]["undelivered"]),
        )?;
    }
    let pools = status["pools"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if !pools.is_empty() {
        writeln!(out)?;
        write_pool_rows(pools, out)?;
    }
    Ok(())
}

/// A long time in days, a short one like the rest of `status`.
fn days(seconds: i64) -> String {
    match seconds / 86_400 {
        0 | 1 => span(seconds),
        days => format!("{days} days"),
    }
}

/// One line for each Mac's pool.
pub(super) fn write_pool_rows(pools: &[Value], out: &mut impl Write) -> io::Result<()> {
    let mut rows = vec![
        [
            "MAC", "NAME", "AGENTS", "WAITING", "OLDEST", "FREE", "READY",
        ]
        .map(str::to_owned),
    ];
    let text = |value: &Value| value.as_str().unwrap_or("-").to_owned();
    for pool in pools {
        let agents = if pool["draining"] == true {
            "paused"
        } else if pool["connected"] != true {
            "away"
        } else if pool["agents"] != true {
            "off"
        } else {
            match pool["mode"].as_str() {
                Some("agents_only") => "agents only",
                Some("single_use") => "single use",
                _ => "shared",
            }
        };
        rows.push([
            text(&pool["host"]),
            text(&pool["host_name"]),
            agents.to_owned(),
            pool["queue"]["waiting"].as_u64().unwrap_or(0).to_string(),
            pool["queue"]["oldest_seconds"]
                .as_i64()
                .map_or_else(|| "-".to_owned(), span),
            match (pool["free"].as_u64(), pool["total"].as_u64()) {
                (Some(free), Some(total)) => format!("{free}/{total}"),
                _ => "-".to_owned(),
            },
            match (
                pool["warm"]["ready"].as_u64(),
                pool["warm"]["target"].as_u64(),
            ) {
                (Some(ready), Some(target)) => format!("{ready} of {target}"),
                _ => "-".to_owned(),
            },
        ]);
    }
    write_rows(&rows, "", out)
}

/// `status` for an administrator on another computer: the same as on the hub's own, without the
/// paths of its files.
pub(super) async fn read(shared: &Arc<Shared>, text: bool, now: i64) -> Answer {
    // It reads the database, which a slow query may hold for a while.
    let worker = shared.clone();
    let status = tokio::task::spawn_blocking(move || {
        let info = worker.hub_info.get()?;
        Some(crate::status::live(&worker, info))
    })
    .await
    .ok()
    .flatten();
    let Some(mut status) = status else {
        return refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            "The status cannot be read now. Try again in a moment.",
        );
    };
    without_paths(&mut status);
    ok(status, text, |status, out| {
        write_table(status, None, None, now, out)?;
        write_work(status, now, out)?;
        crate::operations::bookings::write_overview(status, out)?;
        match crate::operations::history_warning(status) {
            Some(warning) => writeln!(out, "\n{warning}"),
            None => Ok(()),
        }
    })
}

fn without_paths(status: &mut Value) {
    if let Some(database) = status["hub"]["database"].as_object_mut() {
        database.remove("path");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(status: &Value) -> String {
        let mut out = Vec::new();
        write_work(status, 1_000_000, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn storage_leaves_out_run_videos_whose_files_were_removed() {
        let folder = tempfile::tempdir().unwrap();
        let history = History::open(folder.path(), 1_800_000_000).unwrap();
        (history.database())
            .execute_batch(
                "INSERT INTO flow_runs(id,owner,author,client,reset_requested,created_at,updated_at)
                 VALUES('run-1','qa','QA','test',0,1,1);
                 INSERT INTO flow_cases(run_id,idx,name,status,result)
                 VALUES('run-1',0,'Book a cabin','passed','{}'),('run-1',1,'Sign in','passed','{}');
                 INSERT INTO flow_videos(run_id,idx,meta,file,bytes)
                 VALUES('run-1',0,'{}','kept',2048),('run-1',1,'{}',NULL,4096);",
            )
            .unwrap();
        let storage = storage(&history, folder.path());
        assert_eq!(storage["run_videos_bytes"], 2048);
        let database = storage["database_bytes"].as_u64().unwrap();
        assert_eq!(storage["used_bytes"], 2048 + database);
    }

    #[test]
    fn a_status_without_the_work_adds_nothing() {
        assert_eq!(written(&json!({"hub": {"running": false}})), "");
        assert_eq!(written(&json!({"hub": {"running": true}})), "");
    }

    #[test]
    fn says_what_the_hub_works_on_and_nothing_of_a_part_that_is_off() {
        let mut status = json!({
            "hub": {"running": true, "version": "1.2.3"},
            "booking_states": {"held": 2, "waiting": 1, "ending": 0},
            "storage": {"builds_bytes": 2048, "recordings_bytes": 0, "run_videos_bytes": 0,
                "database_bytes": 1024, "used_bytes": 3072, "free_bytes": 1_073_741_824},
            "pools": [
                {"host": "studio-mac", "host_name": "Studio\u{1b} Mac", "connected": true,
                 "draining": false, "agents": true, "mode": "single_use", "free": 1, "total": 2,
                 "queue": {"waiting": 3, "oldest_seconds": 300},
                 "warm": {"ready": 1, "preparing": 0, "target": 2}},
                {"host": "attic-mac", "host_name": "Attic Mac", "connected": false,
                 "draining": false, "queue": {"waiting": 0, "oldest_seconds": null}}],
        });
        let text = written(&status);
        assert!(text.contains("Version 1.2.3."), "{text}");
        assert!(
            text.contains("Bookings: 2 held, 1 waiting, 0 ending."),
            "{text}"
        );
        assert!(
            text.contains("Storage: 3 KB used (builds 2 KB, recordings 0 bytes, run videos 0 bytes, database 1 KB), 1 GB free."),
            "{text}"
        );
        let line = |name: &str| text.lines().find(|line| line.starts_with(name)).unwrap();
        for part in ["Studio? Mac", "single use", "3", "5 min", "1/2", "1 of 2"] {
            assert!(line("studio-mac").contains(part), "{part}: {text}");
        }
        assert!(line("attic-mac").contains("away"));
        for part in ["certificate", "Alerts", "settings file"] {
            assert!(!text.contains(part), "{part}: {text}");
        }

        status["hub"]["https"] = json!({"expires": 1_000_000 + 30 * 86_400});
        status["hub"]["settings_reload"] = json!({"at": 999_990, "result": "refused"});
        status["alerts"] = json!({"destinations": 1, "undelivered": 4});
        let text = written(&status);
        for part in [
            "certificate ends in 30 days",
            "settings file was refused just now",
            "Alerts: 1 destination, 4 undelivered.",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
    }

    #[test]
    fn a_reader_on_another_computer_is_told_no_paths() {
        let mut status = json!({"hub": {"database":
            {"path": "/Users/someone/hub/hub.sqlite3", "bytes": 5}}});
        without_paths(&mut status);
        assert_eq!(status, json!({"hub": {"database": {"bytes": 5}}}));
    }
}
