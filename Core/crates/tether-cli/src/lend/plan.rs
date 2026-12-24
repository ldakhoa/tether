//! What this Mac can lend, worked out from what it is and what is installed on it. Nothing here
//! looks at the machine or changes it.

use std::path::Path;

use serde_json::{Value, json};

/// What `tether-fleet worker` counts with by itself (`limits` of a workers file).
const RESERVE_GB: f64 = 6.0;
const IOS_GB: f64 = 3.0;
const ANDROID_GB: f64 = 4.0;
pub const FREE_DISK_GB: f64 = 30.0;
/// The most slots a workers file has.
pub const MOST: u8 = 16;
/// Below this no device is worth planning.
const LEAST_GB: f64 = 0.5;

/// How to let a Mac lend iPhones whose Simulator copies every pasteboard to the Mac's.
pub const PASTEBOARD_STEP: &str =
    "Turn off Edit > Automatically Sync Pasteboard in Simulator and run tether lend again.";

/// What the Mac is and has.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub memory_gb: Option<f64>,
    pub cores: usize,
    pub free_disk_gb: Option<f64>,
    /// The iOS versions installed here, oldest first, each with the models it runs. None when
    /// Xcode did not answer.
    pub simulators: Option<Vec<(String, Vec<String>)>>,
    /// The API levels of the Android images that start here, lowest first.
    pub emulators: Vec<u32>,
    /// Whether Simulator keeps the Mac's clipboard and each simulator's pasteboard the same.
    pub syncs_pasteboard: bool,
}

/// How many devices at once, and what each is counted with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    pub total: u8,
    pub ios: u8,
    pub android: u8,
    pub ios_gb: f64,
    pub android_gb: f64,
}

/// What `tether lend` sets up.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub room: Room,
    /// Whether borrowers may install builds.
    pub installs: bool,
    /// What the person should know before saying yes.
    pub notes: Vec<String>,
}

impl Plan {
    pub fn lends_ios(&self) -> bool {
        self.room.ios > 0
    }

    pub fn lends_android(&self) -> bool {
        self.room.android > 0
    }

    fn platform(&self) -> &'static str {
        match (self.lends_ios(), self.lends_android()) {
            (true, true) => "any",
            (true, false) => "ios",
            _ => "android",
        }
    }
}

fn whole(value: f64) -> u8 {
    value.floor().clamp(0.0, f64::from(MOST)) as u8
}

/// How many devices a machine runs at once: as many as fit into its memory after what is kept for
/// the person, and no more than its processor starts without crawling. `asked` replaces the
/// number; memory is measured again before every device whatever was planned here. The sentence
/// says what is wrong with a number above the machine's own.
pub fn room(
    memory_gb: Option<f64>,
    cores: usize,
    (ios, android): (bool, bool),
    asked: Option<u8>,
) -> Result<(Room, Option<String>), String> {
    // A machine that does not say how much memory it has gets one device.
    let free = memory_gb.map_or(ANDROID_GB, |memory| memory - RESERVE_GB);
    let fit = |possible: bool, each: f64, cores_each: usize| {
        if possible {
            whole(free / each)
                .min(whole((cores / cores_each) as f64))
                .max(1)
        } else {
            0
        }
    };
    let (own_ios, own_android) = (fit(ios, IOS_GB, 2), fit(android, ANDROID_GB, 4));
    let own = own_ios.max(own_android);
    let mut room = Room {
        total: own,
        ios: own_ios,
        android: own_android,
        ios_gb: IOS_GB,
        android_gb: ANDROID_GB,
    };
    if let Some(asked) = asked {
        room.total = asked;
        if asked > own {
            if ios {
                room.ios = asked;
            } else {
                room.android = asked;
            }
        }
        room.ios = room.ios.min(asked);
        room.android = room.android.min(asked);
    }
    let each = if ios { IOS_GB } else { ANDROID_GB };
    let needed = f64::from(room.total) * each;
    let mut note = None;
    if needed > free {
        let share = (free / f64::from(room.total) * 10.0).floor() / 10.0;
        if share < LEAST_GB {
            return Err(format!(
                "This Mac has too little memory for {} beside what is kept for you ({RESERVE_GB:.0} GB).{}",
                devices(room.total),
                if room.total > 1 {
                    " Give --devices a smaller number."
                } else {
                    ""
                }
            ));
        }
        // With the usual numbers the workers would never open that many slots.
        (room.ios_gb, room.android_gb) = (share, share);
        note = Some(format!(
            "{} need about {needed:.0} GB of memory, and {free:.0} GB are left beside what is kept for you. They may run slowly, and while memory is short no new one is made.",
            capitalized(&devices(room.total))
        ));
    } else if room.total > own {
        note = Some(format!(
            "This Mac's processor suits {}. With {} at once each may run slowly.",
            devices(own),
            room.total
        ));
    }
    Ok((room, note))
}

pub fn devices(count: u8) -> String {
    match count {
        1 => "1 device".into(),
        count => format!("{count} devices"),
    }
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// What to lend, or why there is nothing to.
pub fn plan(facts: &Facts, asked: Option<u8>, installs: bool) -> Result<Plan, String> {
    let has_ios = (facts.simulators.as_ref()).is_some_and(|systems| !systems.is_empty());
    let ios = has_ios && !facts.syncs_pasteboard;
    let android = !facts.emulators.is_empty();
    if !ios && !android {
        return Err(if has_ios {
            format!(
                "No iPhone can be lent while Simulator copies each simulator's pasteboard to this Mac's clipboard: a borrower would read what you copy. {PASTEBOARD_STEP}"
            )
        } else {
            "There is no iOS system and no Android image here to make a device from. Install one with tether-fleet component install, or in Xcode or Android Studio, and run tether lend again.".into()
        });
    }
    let (room, note) = room(facts.memory_gb, facts.cores, (ios, android), asked)?;
    let mut notes = Vec::from_iter(note);
    if has_ios && !ios {
        notes.push(format!(
            "iPhones and iPads are left out: Simulator copies each simulator's pasteboard to this Mac's clipboard, so a borrower would read what you copy. {PASTEBOARD_STEP}"
        ));
    }
    if facts.simulators.is_none() && cfg!(target_os = "macos") {
        notes.push("iPhones and iPads are left out: Xcode did not say which iOS systems are installed. xcrun simctl list runtimes shows why.".into());
    }
    if let Some(free) = facts.free_disk_gb
        && free < FREE_DISK_GB
    {
        notes.push(format!(
            "{free:.0} GB of the disk are free. No device is made below {FREE_DISK_GB:.0} GB."
        ));
    }
    Ok(Plan {
        room,
        installs,
        notes,
    })
}

/// The workers file for `plan`: one kind of slot that makes whatever is asked for and installed.
pub fn workers_file(plan: &Plan, hub: &str, folder: &Path) -> Value {
    let room = &plan.room;
    // The tools that no worker can ask a person about: it has nobody to ask.
    let mut approve = vec!["open_url"];
    if plan.installs {
        approve.push("install_app");
    }
    json!({
        "version": 1,
        "hub": hub,
        "pool": folder.join("pool"),
        "state": folder.join("state"),
        "tokens": folder.join("tokens"),
        "limits": {
            "total": room.total,
            "ios": room.ios,
            "android": room.android,
            "reserve_gb": RESERVE_GB,
            "ios_gb": room.ios_gb,
            "android_gb": room.android_gb,
            "free_disk_gb": FREE_DISK_GB,
            "fill_delay": "2s",
            "approve": approve,
        },
        "targets": [{
            "create": {"platform": plan.platform(), "models": ["*"], "os": ["*"]},
            "slots": room.total,
        }],
    })
}

/// "iPhone 17 Pro, iPhone Air and 12 more".
fn some(names: &[String]) -> String {
    const SHOWN: usize = 3;
    if names.len() <= SHOWN + 1 {
        return names.join(", ");
    }
    format!(
        "{} and {} more",
        names[..SHOWN].join(", "),
        names.len() - SHOWN
    )
}

/// The systems and models the plan lends, one line each.
pub fn systems(facts: &Facts, plan: &Plan) -> Vec<String> {
    let mut lines = Vec::new();
    if plan.lends_ios() {
        for (version, models) in facts.simulators.iter().flatten() {
            lines.push(format!("iOS {version}: {}", some(models)));
        }
    }
    if plan.lends_android() {
        for level in &facts.emulators {
            lines.push(format!(
                "Android API {level}: Pixel phones, foldables and tablets"
            ));
        }
    }
    lines
}

/// Why it is this many.
pub fn reason(facts: &Facts, plan: &Plan) -> String {
    let room = &plan.room;
    let mut text = format!("Up to {} at once", devices(room.total));
    if plan.lends_ios() && room.android > 0 && room.android < room.total {
        text += &format!(", at most {} of them Android", room.android);
    }
    text += ".";
    if let Some(memory) = facts.memory_gb {
        text += &format!(
            " This Mac has {memory:.0} GB of memory and {} processor cores; {RESERVE_GB:.0} GB stay for you.",
            facts.cores
        );
    }
    text
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn facts() -> Facts {
        let names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        Facts {
            memory_gb: Some(16.0),
            cores: 10,
            free_disk_gb: Some(200.0),
            simulators: Some(vec![
                ("26.3".into(), names(&["iPhone 16", "iPhone 17 Pro"])),
                (
                    "27.0".into(),
                    names(&[
                        "iPhone 17",
                        "iPhone 17 Pro",
                        "iPhone Air",
                        "iPad mini",
                        "iPad Air",
                    ]),
                ),
            ]),
            emulators: vec![36],
            syncs_pasteboard: false,
        }
    }

    const BOTH: (bool, bool) = (true, true);

    fn counts(memory: f64, cores: usize, kinds: (bool, bool), asked: Option<u8>) -> [u8; 3] {
        let (room, _) = room(Some(memory), cores, kinds, asked).unwrap();
        // What a workers file for either platform needs.
        if kinds == BOTH {
            assert!(room.ios >= 1 && room.android >= 1);
            assert!(room.ios + room.android >= room.total);
        }
        assert!(room.ios.max(room.android) <= room.total);
        [room.total, room.ios, room.android]
    }

    #[test]
    fn a_mac_lends_what_its_memory_and_its_processor_carry() {
        assert_eq!(counts(16.0, 10, BOTH, None), [3, 3, 2]);
        assert_eq!(counts(8.0, 8, BOTH, None), [1, 1, 1]);
        assert_eq!(counts(24.0, 10, BOTH, None), [5, 5, 2], "the processor");
        assert_eq!(counts(64.0, 16, BOTH, None), [8, 8, 4]);
        assert_eq!(counts(512.0, 128, BOTH, None), [16, 16, 16]);
        assert_eq!(counts(16.0, 10, (true, false), None), [3, 3, 0]);
        assert_eq!(counts(16.0, 10, (false, true), None), [2, 0, 2]);
        assert_eq!(counts(16.0, 1, BOTH, None), [1, 1, 1], "at least one");
        let (unknown, _) = room(None, 10, BOTH, None).unwrap();
        assert_eq!(unknown.total, 1);
    }

    #[test]
    fn a_number_that_was_asked_for_counts_and_is_explained_above_the_macs_own() {
        assert_eq!(counts(16.0, 10, BOTH, Some(1)), [1, 1, 1]);
        assert_eq!(counts(16.0, 10, BOTH, Some(2)), [2, 2, 2]);
        assert_eq!(counts(16.0, 10, BOTH, Some(5)), [5, 5, 2]);
        assert_eq!(counts(16.0, 10, (false, true), Some(4)), [4, 0, 4]);
        for asked in [None, Some(1), Some(3)] {
            assert_eq!(room(Some(16.0), 10, BOTH, asked).unwrap().1, None);
        }

        // The workers must open that many slots, so each is counted with its share.
        let (more, note) = room(Some(16.0), 10, BOTH, Some(5)).unwrap();
        assert_eq!((more.ios_gb, more.android_gb), (2.0, 2.0));
        assert!(note.unwrap().starts_with("5 devices need about 15 GB"));
        let (crowded, note) = room(Some(64.0), 4, BOTH, Some(4)).unwrap();
        assert_eq!(crowded.ios_gb, IOS_GB);
        assert!(note.unwrap().contains("processor suits 2 devices"));

        // One device on a small Mac is less than the usual share, and still one.
        let (small, note) = room(Some(8.0), 8, BOTH, None).unwrap();
        assert_eq!((small.total, small.ios_gb), (1, 2.0));
        assert!(note.is_some());
        let refused = room(Some(8.0), 8, BOTH, Some(16)).unwrap_err();
        assert!(refused.contains("--devices"), "{refused}");
        let refused = room(Some(6.0), 8, BOTH, None).unwrap_err();
        assert!(!refused.contains("--devices"), "{refused}");
    }

    #[test]
    fn it_lends_every_platform_that_is_installed_and_safe_to_lend() {
        let mut facts = facts();
        assert_eq!(plan(&facts, None, false).unwrap().platform(), "any");

        facts.syncs_pasteboard = true;
        let android = plan(&facts, None, false).unwrap();
        assert_eq!(android.platform(), "android");
        assert!(
            android
                .notes
                .iter()
                .any(|note| note.contains(PASTEBOARD_STEP))
        );
        facts.emulators.clear();
        assert!(
            plan(&facts, None, false)
                .unwrap_err()
                .contains(PASTEBOARD_STEP)
        );

        facts.syncs_pasteboard = false;
        assert_eq!(plan(&facts, None, false).unwrap().platform(), "ios");
        for nothing in [None, Some(Vec::new())] {
            facts.simulators = nothing;
            let refused = plan(&facts, None, false).unwrap_err();
            assert!(
                refused.contains("tether-fleet component install"),
                "{refused}"
            );
        }
    }

    #[test]
    fn a_borrower_installs_builds_only_when_the_owner_says_so() {
        let facts = facts();
        let approved = |installs| {
            let plan = plan(&facts, None, installs).unwrap();
            workers_file(&plan, "http://127.0.0.1:48640", Path::new("/x"))["limits"]["approve"]
                .clone()
        };
        assert_eq!(approved(false), json!(["open_url"]));
        assert_eq!(approved(true), json!(["open_url", "install_app"]));
    }

    #[test]
    fn the_proposal_names_systems_models_and_the_reason() {
        let facts = facts();
        let plan = plan(&facts, None, false).unwrap();
        assert_eq!(
            systems(&facts, &plan),
            [
                "iOS 26.3: iPhone 16, iPhone 17 Pro",
                "iOS 27.0: iPhone 17, iPhone 17 Pro, iPhone Air and 2 more",
                "Android API 36: Pixel phones, foldables and tablets",
            ]
        );
        assert_eq!(
            reason(&facts, &plan),
            "Up to 3 devices at once, at most 2 of them Android. This Mac has 16 GB of memory and 10 processor cores; 6 GB stay for you."
        );
    }
}
