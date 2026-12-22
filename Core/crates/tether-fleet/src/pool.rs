//! Local maintenance of the same private, numbered directories used by FleetWorkerPool.
//! The only mutable name is the drain marker. Occupancy is observed, never cleared.
use rustix::fs::{AtFlags, CWD, Mode, mkdirat, statat, unlinkat};
use rustix::io::Errno;
use serde_json::{Value, json};
use std::os::fd::OwnedFd;
use std::path::Path;
use tether_fleet_client::render::print_json;
use tether_fleet_client::session::exit;
use tether_fleet_client::worker::private_dir;

const HELP: &str = "Usage: tether-fleet pool status|drain|resume <absolute-path> [--json]
Use the private --fleet-worker-pool directory on this host. Drain denies new work,
lets current jobs finish and retires idle guests. Resume permits future starts.
Status lists reserved slots. Verify guest retirement separately before maintenance.";
const MARKER: &str = ".tether-drain";
const INVALID: &str =
    "Use a private worker pool owned by this account with private numbered slots 1 through 16.";
const UNCONFIRMED: &str = "Cannot confirm pool admission. Inspect the private .tether-drain directory and run pool status.";

fn present(dir: &OwnedFd, name: &str) -> Result<bool, &'static str> {
    match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => Ok(true),
        Err(Errno::NOENT) => Ok(false),
        Err(_) => Err(UNCONFIRMED),
    }
}

struct Snapshot {
    slots: usize,
    occupied: Vec<usize>,
    restrictions: Vec<Value>,
}

fn slot_rules(slot: &OwnedFd, index: usize) -> Result<Option<Value>, ()> {
    let marker = |name: &str| match private_dir(slot, Path::new(name)) {
        Ok(_) => Ok(true),
        Err(Errno::NOENT) => Ok(false),
        Err(_) => Err(()),
    };
    let on_demand = marker(".tether-on-demand")?;
    let platform = match (marker(".tether-ios-only")?, marker(".tether-android-only")?) {
        (true, true) => return Err(()),
        (true, false) => "ios",
        (false, true) => "android",
        (false, false) if on_demand => "any",
        _ => return Ok(None),
    };
    Ok(Some(
        json!({"slot":index, "platform":platform, "onDemandOnly":on_demand}),
    ))
}

fn snapshot(pool: &OwnedFd) -> Result<Snapshot, &'static str> {
    let mut slots = 0;
    let mut occupied = Vec::new();
    let mut restrictions = Vec::new();
    for index in 1..=16 {
        let name = index.to_string();
        let slot = match private_dir(pool, Path::new(&name)) {
            Ok(slot) => slot,
            Err(Errno::NOENT) => continue,
            Err(_) => return Err(INVALID),
        };
        slots += 1;
        // Even a broken reservation must allow the operator to drain a pool.
        match slot_rules(&slot, index) {
            Ok(Some(rule)) => restrictions.push(rule),
            Err(()) => restrictions.push(json!({"slot":index, "invalid":true})),
            Ok(None) => {}
        }
        if present(&slot, ".tether-occupied")? {
            occupied.push(index);
        }
    }
    if slots == 0 {
        return Err(INVALID);
    }
    Ok(Snapshot {
        slots,
        occupied,
        restrictions,
    })
}

pub fn run(args: &[String]) -> Result<i32, String> {
    let words: Vec<_> = args
        .iter()
        .map(String::as_str)
        .filter(|w| *w != "--json")
        .collect();
    if matches!(words.as_slice(), ["pool", "--help" | "-h"]) {
        println!("{HELP}");
        return Ok(exit::OK);
    }
    let ["pool", action @ ("status" | "drain" | "resume"), root] = words.as_slice() else {
        return Err(HELP.into());
    };
    let path = Path::new(root);
    if !path.is_absolute() || args.len() > words.len() + 1 {
        return Err(HELP.into());
    }
    let pool = private_dir(CWD, path).map_err(|_| INVALID)?;
    let Snapshot {
        slots,
        occupied,
        restrictions,
    } = snapshot(&pool)?;
    let blocked = restrictions.iter().any(|item| item["invalid"] == true);
    if *action == "resume" && blocked {
        return Err("Check the pool's slot restrictions before resuming.".into());
    }
    let before = present(&pool, MARKER)?;
    match (*action, before) {
        ("drain", false) => mkdirat(&pool, MARKER, Mode::RWXU).map_err(|_| UNCONFIRMED)?,
        ("resume", true) => {
            // Reject files, links and markers owned by another account. REMOVEDIR
            // refuses a nonempty directory even if someone adds a file concurrently.
            private_dir(&pool, Path::new(MARKER)).map_err(|_| UNCONFIRMED)?;
            unlinkat(&pool, MARKER, AtFlags::REMOVEDIR).map_err(|_| UNCONFIRMED)?;
        }
        _ => {}
    }
    let draining = present(&pool, MARKER)?;
    if (*action == "drain" && !draining) || (*action == "resume" && draining) {
        return Err(UNCONFIRMED.into());
    }
    if words.len() < args.len() {
        let mut status = json!({"draining":draining, "slots":slots, "occupied":occupied});
        if !restrictions.is_empty() {
            status["restrictions"] = restrictions.into();
        }
        print_json(&status);
    } else {
        let state = if draining {
            "draining"
        } else if blocked {
            "blocked by invalid slot restrictions"
        } else {
            "accepting"
        };
        println!(
            "Pool {state}. {} of {slots} slots marked occupied.",
            occupied.len()
        );
        for rule in restrictions {
            let slot = &rule["slot"];
            if rule["invalid"] == true {
                println!("Slot {slot} has invalid restrictions.");
                continue;
            }
            let platform = match rule["platform"].as_str() {
                Some("ios") => "iOS",
                Some("android") => "Android",
                _ => "either platform",
            };
            let mode = if rule["onDemandOnly"] == true {
                "on demand only"
            } else {
                "warm or on demand"
            };
            println!("Slot {slot} supports {platform}, {mode}.");
        }
    }
    Ok(exit::OK)
}
