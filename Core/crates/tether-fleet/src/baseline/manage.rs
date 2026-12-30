//! `baseline prepare`, `save`, `check` and `remove`: a device that a person sets up once and
//! every later worker gets a copy of.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use tether_fleet_client::render::print_json;
use tether_fleet_client::session::exit;
use tether_fleet_client::worker::installed::Stale;
use tether_fleet_client::worker::{self, Baseline, Held, Kind, Platform, hold};

use super::prepare::{self, Preparation, Source, Start};
use crate::workers::recover::System;
use crate::workers::{config, host, named, now_ms};

/// Said before every save, because a copy of a device is also a copy of what is signed in on it.
const SHARED: &str = "Every copy of a saved device starts with the same accounts, app data and \
     identifiers, so save only a device that uses test accounts.";

const PREPARE_OPTIONS: &[&str] = &[
    "--from",
    "--install",
    "--run-flow",
    "--daemon",
    "--platform",
    "--model",
    "--os",
    "--image-tag",
];

/// The words of one command, sorted: what is neither a flag nor the value of one is a position.
struct Words<'a> {
    positions: Vec<&'a str>,
    flags: Vec<&'a str>,
    values: Vec<(&'a str, &'a str)>,
}

impl<'a> Words<'a> {
    fn read(words: &[&'a str], flags: &[&str], values: &[&str]) -> Option<Self> {
        let mut read = Self {
            positions: Vec::new(),
            flags: Vec::new(),
            values: Vec::new(),
        };
        let mut words = words.iter().copied();
        while let Some(word) = words.next() {
            if flags.contains(&word) && !read.flags.contains(&word) {
                read.flags.push(word);
            } else if values.contains(&word) {
                read.values.push((word, words.next()?));
            } else if word.starts_with("--") {
                return None;
            } else {
                read.positions.push(word);
            }
        }
        Some(read)
    }

    fn has(&self, flag: &str) -> bool {
        self.flags.contains(&flag)
    }

    /// The value of an option that may be given once. The outer `None` means it was repeated.
    fn one(&self, name: &str) -> Option<Option<&'a str>> {
        let mut found = self.values.iter().filter(|(option, _)| *option == name);
        let first = found.next().map(|(_, value)| *value);
        found.next().is_none().then_some(first)
    }

    fn source(&self) -> Option<Source<'a>> {
        match (
            self.one("--from")?,
            self.one("--platform")?,
            self.one("--model")?,
            self.one("--os")?,
            self.one("--image-tag")?,
        ) {
            (Some(pin), None, None, None, None) => Some(Source::Version(pin)),
            (None, Some("ios"), Some(model), Some(os), None) => Some(Source::Kind {
                platform: Platform::Ios,
                model,
                os,
                image_tag: None,
            }),
            (None, Some("android"), Some(model), Some(os), image_tag) => Some(Source::Kind {
                platform: Platform::Android,
                model,
                os,
                image_tag,
            }),
            _ => None,
        }
    }
}

/// Runs one of this file's commands. `None` when the words are not one of them.
pub fn run(words: &[&str], json: bool) -> Option<Result<i32, String>> {
    let (command, rest) = words.split_first()?;
    Some(match *command {
        "prepare" => {
            let words = Words::read(rest, &["--discard"], PREPARE_OPTIONS)?;
            let [pool, id] = words.positions[..] else {
                return None;
            };
            let daemon = words.one("--daemon")?.map(PathBuf::from);
            match (words.source(), words.has("--discard")) {
                (None, true) if words.values.is_empty() => discard(Path::new(pool), id, json),
                (Some(from), false) => {
                    let steps = words
                        .values
                        .iter()
                        .copied()
                        .filter(|(option, _)| matches!(*option, "--install" | "--run-flow"))
                        .collect::<Vec<_>>();
                    prepare(Path::new(pool), id, from, daemon, &steps, json)
                }
                _ => return None,
            }
        }
        "save" => {
            let words = Words::read(rest, &["--yes"], &[])?;
            let [pool, id] = words.positions[..] else {
                return None;
            };
            save(Path::new(pool), id, words.has("--yes"), json)
        }
        "check" => {
            let words = Words::read(rest, &[], &["--max-age"])?;
            let (pool, id) = match words.positions[..] {
                [pool] => (pool, None),
                [pool, id] => (pool, Some(id)),
                _ => return None,
            };
            check(Path::new(pool), id, words.one("--max-age")?, json)
        }
        "remove" => {
            let words = Words::read(rest, &["--apply", "--recipe", "--image"], &[])?;
            let [pool, id] = words.positions[..] else {
                return None;
            };
            let kind = match (words.has("--recipe"), words.has("--image")) {
                (true, true) => return None,
                (true, false) => Some(Kind::Recipe),
                (false, true) => Some(Kind::Image),
                (false, false) => None,
            };
            remove(Path::new(pool), id, kind, words.has("--apply"), json)
        }
        _ => return None,
    })
}

fn needs_a_mac() -> Result<(), String> {
    if cfg!(target_os = "macos") {
        Ok(())
    } else {
        Err("Devices are prepared and saved on the Mac that hosts them; it needs macOS.".into())
    }
}

/// `tether install` or `tether flow run` for the prepared device, and no other.
fn step(program: &Path, socket: &Path, device: &str, option: &str, value: &str) -> Command {
    let mut command = Command::new(program);
    command
        .arg("--socket")
        .arg(socket)
        // Without the preparation's own process the command must fail, not start the app.
        .args(["--no-launch", "--device", device]);
    match option {
        "--install" => command.args(["install", value]),
        _ => command.args(["flow", "run", value]),
    };
    command.stdin(Stdio::null());
    command
}

fn prepare(
    pool: &Path,
    id: &str,
    from: Source<'_>,
    daemon: Option<PathBuf>,
    steps: &[(&str, &str)],
    json: bool,
) -> Result<i32, String> {
    needs_a_mac()?;
    let program = daemon.unwrap_or_else(config::default_program);
    if !program.is_absolute() {
        return Err("Give --daemon an absolute path.".into());
    }
    let mut prep = Preparation::start(&Start {
        pool,
        id,
        from,
        program: &program,
        installed: &host::installed(),
    })?;
    eprintln!("Making the device and waiting for it to become quiet. This can take some minutes.");
    let device = match prep.wait_until_ready() {
        Ok(device) => device,
        Err(error) => {
            return Err(match prep.remove(&System) {
                Ok(()) => format!("{error} Nothing of it was left."),
                Err(left) => format!(
                    "{error} {left} When that is settled, remove it with baseline prepare --discard."
                ),
            });
        }
    };
    for (option, value) in steps {
        let mut command = step(&program, &prep.socket(), &device, option, value);
        if json {
            // What the steps print is for a person; the one JSON answer stays alone on stdout.
            use std::os::fd::AsFd;
            if let Ok(fd) = std::io::stderr().as_fd().try_clone_to_owned() {
                command.stdout(fd);
            }
        }
        if !command.status().is_ok_and(|status| status.success()) {
            eprintln!(
                "tether-fleet: {option} {value} failed. The device still runs: finish it by hand and save it, or remove it with baseline prepare --discard."
            );
            return Ok(exit::FAILED);
        }
    }
    if json {
        print_json(
            &json!({"id": id, "from": prep.record.from, "device": device,
            "socket": prep.socket()}),
        );
    } else {
        println!("Device {device} is ready to set up. It is on no hub, so nobody can lease it.");
        println!("Use it with these options of the tether command:");
        println!(
            "  tether --socket {} --no-launch --device {device} <command>",
            quoted(&prep.socket().to_string_lossy())
        );
        println!(
            "Save it as {id} with tether-fleet baseline save, or remove it with tether-fleet baseline prepare --discard."
        );
    }
    Ok(exit::OK)
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn discard(pool: &Path, id: &str, json: bool) -> Result<i32, String> {
    needs_a_mac()?;
    prepare::discard(pool, id, &System)?;
    if json {
        print_json(&json!({"id": id, "discarded": true}));
    } else {
        println!("Removed the preparation of {id} and its device.");
    }
    Ok(exit::OK)
}

fn agreed(yes: bool) -> Result<bool, String> {
    eprintln!("{SHARED}");
    if yes {
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        return Err("Add --yes to save this device without a question.".into());
    }
    eprint!("Save it? [y/N] ");
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|_| "Cannot read the answer.")?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

fn save(pool: &Path, id: &str, yes: bool, json: bool) -> Result<i32, String> {
    needs_a_mac()?;
    let mut prep = Preparation::open(pool, id)?;
    if !agreed(yes)? {
        eprintln!("Nothing was saved. The device stays as it is.");
        return Ok(exit::OK);
    }
    eprintln!("Waiting for the device to become quiet, then shutting it down and saving it.");
    let saved = prep.save(&System, &mut |_| Ok(()));
    let baseline = match saved {
        Ok(baseline) => baseline,
        Err(error) => {
            eprintln!("tether-fleet: {}", prepare::kept(&error));
            if json {
                print_json(&json!({"event": "baseline_save_failed", "id": id, "reason": error}));
            }
            return Ok(exit::FAILED);
        }
    };
    // The version is complete here, whatever happens to the device it came from.
    let left = prep.remove(&System).err();
    if let Some(left) = &left {
        eprintln!(
            "tether-fleet: {id} is saved, but the device it was made from was not removed. {left} Try baseline prepare --discard."
        );
    }
    let image = baseline.image();
    if json {
        let mut data = json!(baseline);
        data["pin"] = baseline.pin().into();
        data["kind"] = baseline.kind().as_str().into();
        data["preparation_removed"] = left.is_none().into();
        print_json(&data);
    } else {
        println!(
            "Saved {id} ({}{}).",
            size(image.map_or(0, |image| image.bytes)),
            if image.is_some_and(|image| image.quiet) {
                ""
            } else {
                ", before the device became quiet"
            }
        );
        println!("  --fleet-baseline {}", baseline.pin());
    }
    Ok(exit::OK)
}

pub fn size(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1.0 {
        format!("{gb:.1} GB")
    } else {
        format!("{:.0} MB", bytes as f64 / 1e6)
    }
}

/// What `check` found out about one baseline.
struct Checked {
    baseline: Baseline,
    stale: Option<Stale>,
    /// Why its saved files cannot be used.
    damaged: Option<&'static str>,
}

impl Checked {
    fn startable(&self) -> bool {
        self.damaged.is_none() && !self.stale.is_some_and(Stale::blocks)
    }

    fn row(&self, now: u64) -> Value {
        let mut row = json!({"id": self.baseline.id(), "kind": self.baseline.kind().as_str(),
            "platform": match self.baseline.platform() {
                Platform::Ios => "ios",
                Platform::Android => "android",
            }, "ok": self.startable()});
        row["pin"] = self.baseline.pin().into();
        if let Some(image) = self.baseline.image() {
            row["ageSeconds"] = now.saturating_sub(image.created_at).into();
            row["serviceTier"] = image.tier.as_deref().unwrap_or("stock").into();
            row["quiet"] = image.quiet.into();
            if !image.quiet {
                row["note"] = "Saved before the device became quiet.".into();
            }
        }
        if let Some(stale) = self.stale {
            row["stale"] = stale.as_str().into();
            row["reason"] = stale.sentence().into();
        }
        if let Some(damaged) = self.damaged {
            row["damaged"] = true.into();
            row["reason"] = damaged.into();
        }
        row
    }
}

fn check(pool: &Path, id: Option<&str>, max_age: Option<&str>, json: bool) -> Result<i32, String> {
    let max_age = max_age
        .map(|text| config::age(text, "--max-age"))
        .transpose()?;
    let baselines = match id {
        Some(id) => vec![Baseline::load(pool, id)?],
        None => Baseline::list(pool)?,
    };
    let installed = host::installed();
    let now = now_ms() / 1000;
    let checked = baselines
        .into_iter()
        .map(|baseline| Checked {
            stale: installed.stale(&baseline, max_age, now),
            damaged: (baseline.kind() == Kind::Image)
                .then(|| {
                    hold(pool, &baseline.pin())
                        .and_then(|held: Held| held.verify())
                        .err()
                })
                .flatten(),
            baseline,
        })
        .collect::<Vec<_>>();
    let fine = checked.iter().all(Checked::startable);
    if json {
        let items = checked.iter().map(|one| one.row(now)).collect::<Vec<_>>();
        print_json(&json!({"valid": fine, "items": items}));
    } else if checked.is_empty() {
        println!("No baselines in this pool.");
    } else {
        for one in &checked {
            let id = one.baseline.id();
            match (one.damaged, one.stale) {
                (Some(damaged), _) => println!("{id}: {damaged}"),
                (None, Some(stale)) => println!("{id}: {}", stale.sentence()),
                (None, None) => println!("{id}: fits this Mac."),
            }
        }
    }
    Ok(if fine { exit::OK } else { exit::FAILED })
}

/// Why a version stays in its pool.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Stays {
    Missing,
    /// Something of the pool uses it, as the sentence says.
    InUse(String),
    Other(String),
}

impl Stays {
    fn sentence(self) -> String {
        match self {
            Self::Missing => worker::MISSING.into(),
            Self::InUse(sentence) | Self::Other(sentence) => sentence,
        }
    }
}

/// Removes a version that no device, preparation, supervisor or workers file of the pool uses, or
/// without `apply` only says that nothing does. Everything that removes one goes through here.
pub(crate) fn remove_unused(
    pool: &Path,
    id: &str,
    kind: Option<Kind>,
    apply: bool,
) -> Result<Kind, Stays> {
    remove_with(pool, id, kind, apply, worker::remove)
}

pub(super) fn remove_with(
    pool: &Path,
    id: &str,
    kind: Option<Kind>,
    apply: bool,
    remove: impl FnOnce(&Path, &str, Option<Kind>, bool) -> Result<Kind, &'static str>,
) -> Result<Kind, Stays> {
    worker::version(id).map_err(|error| Stays::Other(error.into()))?;
    // Keep the scan valid through removal. A preparation cannot publish its first
    // record meanwhile, and two repairs cannot each count the other kind as retained.
    // Taking this lock can create the recipe store, so a preview must skip it.
    let _change = if apply {
        Some(worker::changing(pool).map_err(|error| Stays::Other(error.into()))?)
    } else {
        None
    };
    // Repairing a collision can unblock a workers file. A preparation, even a stopped one,
    // still needs its exact source. Only its pin can prove it uses the version we keep.
    let preparations = prepare::list(pool).map_err(Stays::Other)?;
    let retained = kind.and_then(|remove| {
        let all = Baseline::list(pool).ok()?;
        let removed = all
            .iter()
            .find(|one| one.id() == id && one.kind() == remove)?;
        let kept = all
            .iter()
            .find(|one| one.id() == id && one.kind() != remove)?;
        let pin = kept.pin();
        (pin != removed.pin()).then_some(pin)
    });
    for (record, _) in preparations {
        let from = record
            .from
            .split_once('#')
            .map_or(record.from.as_str(), |(id, _)| id);
        if from != id || retained.as_deref() == Some(record.from.as_str()) {
            continue;
        }
        let remedy = if retained.is_some() {
            "Remove only the other kind if its pin permits it, or discard the preparation first."
        } else {
            "Save or discard it first."
        };
        return Err(Stays::InUse(format!(
            "The preparation of {} is made from this baseline. {remedy}",
            record.id
        )));
    }
    if retained.is_none() && named::names(pool, id).map_err(Stays::Other)? {
        return Err(Stays::InUse(
            "A workers file of this pool names this baseline. Change that target first.".into(),
        ));
    }
    remove(pool, id, kind, apply).map_err(|error| match error {
        worker::MISSING => Stays::Missing,
        worker::IN_USE => Stays::InUse(error.into()),
        _ => Stays::Other(error.into()),
    })
}

fn remove(
    pool: &Path,
    id: &str,
    kind: Option<Kind>,
    apply: bool,
    json: bool,
) -> Result<i32, String> {
    let kind = remove_unused(pool, id, kind, apply).map_err(Stays::sentence)?;
    if json {
        print_json(&json!({"id": id, "kind": kind.as_str(), "removed": apply}));
    } else {
        let what = match kind {
            Kind::Recipe => "recipe",
            Kind::Image => "saved device",
        };
        if apply {
            println!("Removed the {what} {id}.");
        } else {
            println!("Nothing uses the {what} {id}. Add --apply to remove it.");
        }
    }
    Ok(exit::OK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_steps_always_target_the_private_socket_and_confirmed_device() {
        for option in ["--install", "--run-flow"] {
            let command = step(
                Path::new("tether"),
                Path::new("private/s"),
                "one",
                option,
                "sample",
            );
            assert!(command.get_args().take(5).eq([
                "--socket",
                "private/s",
                "--no-launch",
                "--device",
                "one"
            ]));
        }
    }

    #[test]
    fn a_saved_devices_check_reports_its_pin_tier_age_settling_and_invalidation() {
        use std::os::unix::fs::PermissionsExt;
        use tether_fleet_client::worker::image::{self, Facts};
        let dir = tempfile::tempdir().unwrap();
        let pool = dir.path();
        let device = pool.join("1");
        std::fs::create_dir(&device).unwrap();
        for path in [pool, &device] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::fs::write(device.join("device.plist"), "private sample").unwrap();
        let spec = "com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-27-0";
        let recipe = Baseline::create(pool, "phone@1", Platform::Ios, spec).unwrap();
        let facts = Facts {
            source: "sample-device".into(),
            build: "24A434".into(),
            tier: Some("slim".into()),
            quiet: false,
            tether: "1.0.0".into(),
        };
        let baseline = image::seal(pool, "shop@1", &recipe, &device, facts).unwrap();
        let when = baseline.image().unwrap().created_at;
        let pin = baseline.pin();
        let checked = Checked {
            baseline,
            stale: Some(Stale::TooOld),
            damaged: None,
        };
        let row = checked.row(when + 60);
        assert_eq!(row["id"], "shop@1");
        assert_eq!(row["pin"], pin);
        assert_eq!(row["kind"], "image");
        assert_eq!(row["serviceTier"], "slim");
        assert_eq!(row["ageSeconds"], 60);
        assert_eq!(row["quiet"], false);
        assert_eq!(row["stale"], "too_old");
        assert!(row["note"].is_string() && row["reason"].is_string());
        assert_eq!(checked.row(when - 1)["ageSeconds"], 0);
        assert!(!row.to_string().contains("sample-device"));
    }

    #[test]
    fn preparation_requires_one_exact_source_or_one_complete_kind() {
        fn source<'a>(args: &[&'a str]) -> Option<Source<'a>> {
            Words::read(args, &["--discard"], PREPARE_OPTIONS)?.source()
        }
        assert!(matches!(
            source(&["--from", "shop@1"]),
            Some(Source::Version("shop@1"))
        ));
        let ios = ["--platform", "ios", "--model", "iPhone 17", "--os", "27"];
        assert!(matches!(
            source(&ios),
            Some(Source::Kind {
                platform: Platform::Ios,
                model: "iPhone 17",
                os: "27",
                image_tag: None,
            })
        ));
        let android = [
            "--platform",
            "android",
            "--model",
            "pixel-9",
            "--os",
            "36",
            "--image-tag",
            "default",
        ];
        assert!(matches!(
            source(&android),
            Some(Source::Kind {
                platform: Platform::Android,
                model: "pixel-9",
                os: "36",
                image_tag: Some("default"),
            })
        ));
        for option in android.as_chunks::<2>().0 {
            assert!(source(&[&["--from", "shop@1"][..], option].concat()).is_none());
            assert!(source(&[&android[..], option].concat()).is_none());
        }
        assert!(source(&[&ios[..], &android[6..]].concat()).is_none());
        assert!(source(&ios[..4]).is_none());
        assert!(source(&["--from", "a@1", "--from", "b@1"]).is_none());
    }

    #[test]
    fn words_are_flags_options_or_positions_and_an_unknown_option_is_refused() {
        let read = Words::read(
            &[
                "pool",
                "shop@1",
                "--install",
                "a",
                "--discard",
                "--install",
                "b",
            ],
            &["--discard"],
            &["--install", "--from"],
        )
        .unwrap();
        assert_eq!(read.positions, ["pool", "shop@1"]);
        assert!(read.has("--discard"));
        assert_eq!(read.values, [("--install", "a"), ("--install", "b")]);
        assert_eq!(read.one("--install"), None);
        assert_eq!(read.one("--from"), Some(None));
        assert!(Words::read(&["--from"], &[], &["--from"]).is_none());
        assert!(Words::read(&["--force"], &[], &[]).is_none());
        assert!(Words::read(&["--yes", "--yes"], &["--yes"], &[]).is_none());
        assert_eq!(quoted("a'b"), r"'a'\''b'");
        assert_eq!(
            (size(2_340_000_000), size(12_000_000)),
            ("2.3 GB".into(), "12 MB".into())
        );
    }
}
