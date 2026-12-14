use std::io::Read;

use super::*;
use crate::{accounts::Role, history::History, runs};

const NOW: i64 = 1_800_000_000;
const FREE: Disk = Disk {
    available: 8192 * MIB,
    reserve: 1024 * MIB,
};

fn owner() -> Actor {
    Actor {
        id: "owner".into(),
        token_id: Some("writer".into()),
        name: "Tester".into(),
        role: Role::Qa,
    }
}

fn open(database: &Connection, now: i64) -> Target {
    let id = runs::create(
        database,
        &owner(),
        &json!({"client":"example","flows":[{"name":"Login"}]}),
        now,
    )
    .unwrap();
    let target = Target {
        run: id["id"].as_str().unwrap().into(),
        index: 0,
    };
    let meta =
        json!({"formatVersion":1,"codec":"h264","platform":"ios","clockBase":100,"flowStartMs":4});
    assert_eq!(
        target.open(database, &owner(), &meta, now).unwrap().0,
        StatusCode::CREATED
    );
    target
}

fn chunk(seq: i64, data: &[u8]) -> Chunk<'_> {
    Chunk {
        seq,
        start_ms: seq * 500,
        keyframe: seq == 0,
        data,
    }
}

fn done(target: &Target, database: &Connection, now: i64, status: &str) {
    target
        .finish(
            database,
            &owner(),
            &json!({"lastSeq":0,"reason":"done"}),
            now,
        )
        .unwrap();
    runs::update(
        database,
        &owner(),
        &target.run,
        &["flows", "0"],
        &json!({"steps":[],"status":status,"durationMs":42}),
        now,
    )
    .unwrap();
    runs::update(
        database,
        &owner(),
        &target.run,
        &["finish"],
        &json!({"status":status,"exitCode":if status=="passed" {0}else{1}}),
        now,
    )
    .unwrap();
}

#[test]
fn a_finished_run_keeps_updating_until_queued_clips_arrive_or_expire() {
    let scratch = tempfile::tempdir().unwrap();
    let now = crate::fleet::now();
    let history = History::open(scratch.path(), now).unwrap();
    let database = history.database();
    let created = runs::create(
        &database,
        &owner(),
        &json!({"client":"test","flows":[{"name":"Demo"},{"name":"Skipped"},{"name":"Missing"}]}),
        now,
    )
    .unwrap();
    let run = created["id"].as_str().unwrap();
    for (index, status) in [("0", "passed"), ("1", "skipped"), ("2", "passed")] {
        runs::update(
            &database,
            &owner(),
            run,
            &["flows", index],
            &json!({"status":status,"steps":[],"durationMs":100,"videoPending":true}),
            now,
        )
        .unwrap();
    }
    runs::update(
        &database,
        &owner(),
        run,
        &["finish"],
        &json!({"status":"passed","exitCode":0}),
        now,
    )
    .unwrap();
    let detail = runs::detail(&database, run).unwrap();
    assert_eq!(detail["flows"][0]["video"]["ended"], false);
    assert_eq!(detail["flows"][0]["video"]["bytes"], 0);
    assert!(detail["flows"][0].get("videoPending").is_none());
    assert!(detail["flows"][1]["video"].is_null());
    let target = Target {
        run: run.into(),
        index: 0,
    };
    target
        .open(
            &database,
            &owner(),
            &json!({"formatVersion":1,"notRecorded":"no-keyframe"}),
            now,
        )
        .unwrap();
    target
        .finish(
            &database,
            &owner(),
            &json!({"lastSeq":-1,"reason":"done"}),
            now,
        )
        .unwrap();
    database
        .execute(
            "UPDATE flow_runs SET finished_at=?1 WHERE id=?2",
            params![now - GRACE - 1, run],
        )
        .unwrap();
    let detail = runs::detail(&database, run).unwrap();
    assert_eq!(detail["flows"][0]["video"]["endReason"], "done");
    assert_eq!(detail["flows"][2]["video"]["endReason"], "truncated");
    assert_eq!(detail["flows"][2]["video"]["ended"], true);
}

#[test]
fn lowering_the_cap_reclaims_finished_videos_even_if_active_runs_alone_exceed_it() {
    let scratch = tempfile::tempdir().unwrap();
    let history = History::open(scratch.path(), NOW).unwrap();
    let database = history.database();
    let finished = open(&database, NOW);
    done(&finished, &database, NOW, "failed");
    let first = open(&database, NOW);
    let second = open(&database, NOW);
    database
        .execute("UPDATE flow_videos SET bytes=?1", [60 * MIB])
        .unwrap();
    configure(&database, &json!({"video_storage_cap_mb":100}), NOW).unwrap();
    assert_eq!(
        settings(&database, FREE).unwrap()["video_usage_bytes"],
        120 * MIB
    );
    assert_eq!(finished.index(&database, NOW).unwrap()["evicted"], true);
    for active in [&first, &second] {
        assert_eq!(active.index(&database, NOW).unwrap()["evicted"], false);
    }
    done(&first, &database, NOW + 1, "passed");
    prune(&database, NOW + 1).unwrap();
    assert_eq!(
        settings(&database, FREE).unwrap()["video_usage_bytes"],
        60 * MIB
    );
    assert_eq!(first.index(&database, NOW + 1).unwrap()["evicted"], true);
    assert_eq!(second.index(&database, NOW + 1).unwrap()["evicted"], false);
}

#[test]
fn passed_retention_is_measured_from_the_finished_run() {
    let scratch = tempfile::tempdir().unwrap();
    let history = History::open(scratch.path(), NOW).unwrap();
    let database = history.database();
    let target = open(&database, NOW);
    done(&target, &database, NOW + 3600, "passed");
    let expires = NOW + 3600 + 3 * 86400;
    prune(&database, expires - 1).unwrap();
    assert_eq!(
        target.index(&database, expires - 1).unwrap()["evicted"],
        false
    );
    prune(&database, expires).unwrap();
    assert_eq!(target.index(&database, expires).unwrap()["evicted"], true);
}

#[test]
fn resumes_after_restart_without_rewriting_history_or_exposing_uncommitted_bytes() {
    let scratch = tempfile::tempdir().unwrap();
    let (target, folder) = {
        let history = History::open(scratch.path(), NOW).unwrap();
        let folder = library::folder(&history);
        let mut database = history.database();
        let target = open(&database, NOW);
        target
            .append(
                &mut database,
                &owner(),
                &folder,
                chunk(0, b"first"),
                NOW,
                || Ok(FREE),
            )
            .unwrap();
        let name = target.read(&database, NOW).unwrap().file.unwrap();
        let mut file = OpenOptions::new()
            .append(true)
            .open(folder.join(name))
            .unwrap();
        file.write_all(b"uncommitted").unwrap();
        (target, folder)
    };
    let history = History::open(scratch.path(), NOW + 2).unwrap();
    let mut database = history.database();
    let initial = target.download(&database, &folder, NOW).unwrap();
    assert_eq!(initial.length, 5);
    assert!(initial.etag.is_none());
    let resumed = target
        .open(
            &database,
            &owner(),
            &json!({"formatVersion":1,"codec":"different"}),
            NOW,
        )
        .unwrap();
    assert_eq!(resumed, (StatusCode::OK, json!({"ok":true,"nextSeq":1})));
    assert_eq!(
        target
            .append(
                &mut database,
                &owner(),
                &folder,
                chunk(2, b"last"),
                NOW,
                || Ok(FREE)
            )
            .unwrap()
            .1["nextSeq"],
        3
    );
    for seq in 0..=2 {
        let result = target
            .append(
                &mut database,
                &owner(),
                &folder,
                chunk(seq, b"late"),
                NOW,
                || panic!(),
            )
            .unwrap();
        assert_eq!(result.1, json!({"ok":true,"nextSeq":3,"duplicate":true}));
    }
    for reason in ["done", "cancelled"] {
        target
            .finish(
                &database,
                &owner(),
                &json!({"reason":reason,"lastSeq":4}),
                NOW,
            )
            .unwrap();
    }
    let index = target.index(&database, NOW).unwrap();
    assert_eq!(index["meta"]["codec"], "h264");
    assert_eq!(index["gaps"], json!([1, 3, 4]));
    assert_eq!(index["bytes"], 9);
    assert_eq!(index["endReason"], "done");
    assert_eq!(
        index["chunks"],
        json!([{"seq":0,"offset":0,"length":5,"startMs":0,"keyframe":true},{"seq":2,"offset":5,"length":4,"startMs":1000,"keyframe":false}])
    );
    let download = target.download(&database, &folder, NOW).unwrap();
    let mut bytes = Vec::new();
    download.file.unwrap().read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"firstlast");
    assert!(download.etag.is_some());
    assert_eq!(
        target
            .append(
                &mut database,
                &owner(),
                &folder,
                chunk(3, b"late"),
                NOW,
                || panic!()
            )
            .unwrap_err()
            .0,
        StatusCode::CONFLICT
    );
    let detail = runs::detail(&database, &target.run).unwrap();
    assert_eq!(
        detail["flows"][0]["video"],
        json!({"ended":true,"endReason":"done","evicted":false,"notRecorded":null,"bytes":9})
    );
    assert!(!detail.to_string().contains("clockBase"));
    database
        .execute("DELETE FROM flow_runs WHERE id=?1", [target.run])
        .unwrap();
    library::discard(&database, &folder).unwrap();
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0);
    assert_eq!(
        database
            .query_row("SELECT count(*) FROM video_chunks", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn late_tail_has_a_fixed_grace_period_but_hub_closed_runs_stop_immediately() {
    let scratch = tempfile::tempdir().unwrap();
    let history = History::open(scratch.path(), NOW).unwrap();
    let folder = library::folder(&history);
    let mut database = history.database();
    let target = open(&database, NOW);
    runs::update(
        &database,
        &owner(),
        &target.run,
        &["finish"],
        &json!({"status":"aborted","exitCode":130}),
        NOW,
    )
    .unwrap();
    target
        .append(
            &mut database,
            &owner(),
            &folder,
            chunk(0, b"ok"),
            NOW + 120,
            || Ok(FREE),
        )
        .unwrap();
    assert_eq!(target.index(&database, NOW + 120).unwrap()["ended"], false);
    assert_eq!(
        target.index(&database, NOW + 121).unwrap()["endReason"],
        "truncated"
    );
    assert_eq!(
        target
            .open(&database, &owner(), &json!({"formatVersion":1}), NOW + 121)
            .unwrap_err()
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        target
            .append(
                &mut database,
                &owner(),
                &folder,
                chunk(1, b"late"),
                NOW + 121,
                || panic!()
            )
            .unwrap_err()
            .0,
        StatusCode::CONFLICT
    );
    target
        .finish(
            &database,
            &owner(),
            &json!({"reason":"done","lastSeq":0}),
            NOW + 122,
        )
        .unwrap();
    assert_eq!(
        target.index(&database, NOW + 122).unwrap()["endReason"],
        "truncated"
    );
    let lost = open(&database, NOW);
    runs::prune(&database, NOW + 86401).unwrap();
    assert_eq!(
        lost.index(&database, NOW + 86401).unwrap()["endReason"],
        "runner-lost"
    );
    assert_eq!(
        lost.open(
            &database,
            &owner(),
            &json!({"formatVersion":1}),
            NOW + 86401
        )
        .unwrap()
        .0,
        StatusCode::OK
    );
    assert_eq!(
        lost.append(
            &mut database,
            &owner(),
            &folder,
            chunk(0, b"late"),
            NOW + 86401,
            || panic!()
        )
        .unwrap_err()
        .0,
        StatusCode::CONFLICT
    );
}

#[test]
fn caps_evict_old_passes_before_failures_and_never_remove_active_uploads() {
    let scratch = tempfile::tempdir().unwrap();
    let history = History::open(scratch.path(), NOW).unwrap();
    let folder = library::folder(&history);
    let mut database = history.database();
    let mut create = |time, status| {
        let target = open(&database, time);
        target
            .append(
                &mut database,
                &owner(),
                &folder,
                chunk(0, b"clip"),
                time,
                || Ok(FREE),
            )
            .unwrap();
        if let Some(status) = status {
            done(&target, &database, time, status);
        }
        target
    };
    let active = create(NOW, None);
    let failed = create(NOW + 1, Some("failed"));
    let first = create(NOW + 2, Some("passed"));
    let second = create(NOW + 3, Some("passed"));
    let small = Disk {
        reserve: 100,
        available: 100,
    };
    assert_eq!(
        settings(&database, small).unwrap()["video_effective_cap_bytes"],
        16
    );
    for (index, target) in [&first, &second, &failed].into_iter().enumerate() {
        let last = std::cell::Cell::new(false);
        let reply = active
            .append(
                &mut database,
                &owner(),
                &folder,
                chunk(index as i64 + 1, b"more"),
                NOW + 10,
                || Ok(if last.replace(true) { FREE } else { small }),
            )
            .unwrap();
        assert_eq!(reply.0, StatusCode::OK);
        assert_eq!(target.index(&database, NOW + 10).unwrap()["evicted"], true);
        assert_eq!(
            target
                .download(&database, &folder, NOW + 10)
                .err()
                .unwrap()
                .0,
            StatusCode::GONE
        );
        assert_eq!(settings(&database, FREE).unwrap()["video_usage_bytes"], 16);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 3 - index);
    }
    let (status, reason) = active
        .append(
            &mut database,
            &owner(),
            &folder,
            chunk(4, b"more"),
            NOW + 10,
            || Ok(small),
        )
        .unwrap();
    assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE);
    assert_eq!(reason["reason"], "storage-full");
    assert_eq!(
        active.index(&database, NOW + 10).unwrap()["endReason"],
        "storage-full"
    );
    assert_eq!(
        active
            .download(&database, &folder, NOW + 10)
            .unwrap()
            .length,
        16
    );
}

#[test]
fn shortening_retention_only_removes_finished_passed_videos() {
    let scratch = tempfile::tempdir().unwrap();
    let history = History::open(scratch.path(), NOW).unwrap();
    let database = history.database();
    let failed = open(&database, NOW);
    let passed = open(&database, NOW);
    let active = open(&database, NOW);
    done(&failed, &database, NOW, "failed");
    done(&passed, &database, NOW, "passed");
    prune(&database, NOW + 86400).unwrap();
    assert_eq!(passed.index(&database, NOW).unwrap()["evicted"], false);
    configure(&database, &json!({"video_pass_retention_days":0}), NOW).unwrap();
    assert_eq!(passed.index(&database, NOW).unwrap()["evicted"], true);
    for retained in [active, failed] {
        assert_eq!(retained.index(&database, NOW).unwrap()["evicted"], false);
    }
}

#[test]
fn flow_size_limit_and_failed_index_commits_do_not_publish_partial_bytes() {
    let scratch = tempfile::tempdir().unwrap();
    let history = History::open(scratch.path(), NOW).unwrap();
    let mut database = history.database();
    let folder = library::folder(&history);
    let target = open(&database, NOW);
    target
        .append(
            &mut database,
            &owner(),
            &folder,
            chunk(0, b"ok"),
            NOW,
            || Ok(FREE),
        )
        .unwrap();
    database.execute_batch("CREATE TRIGGER reject_chunk BEFORE INSERT ON video_chunks BEGIN SELECT RAISE(ABORT, 'test'); END;").unwrap();
    assert!(
        target
            .append(
                &mut database,
                &owner(),
                &folder,
                chunk(1, b"oops"),
                NOW,
                || Ok(FREE)
            )
            .is_err()
    );
    let video = target.download(&database, &folder, NOW).unwrap();
    assert_eq!(video.file.unwrap().metadata().unwrap().len(), 2);
    database
        .execute("UPDATE flow_videos SET bytes=?1", [MAX_BYTES])
        .unwrap();
    let (status, body) = target
        .append(
            &mut database,
            &owner(),
            &folder,
            chunk(1, b"x"),
            NOW,
            || panic!(),
        )
        .unwrap();
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(body["reason"], "size-limit");
    assert_eq!(
        target.index(&database, NOW).unwrap()["endReason"],
        "size-limit"
    );
}
