//! Local worker recipes. This command never opens a hub connection.
mod manage;
mod prepare;

use std::path::Path;

use serde_json::json;
use tether_fleet_client::render::print_json;
use tether_fleet_client::session::exit;
use tether_fleet_client::worker::{Baseline, Hardware, Platform};

const HELP: &str = "Usage: tether-fleet baseline list <pool> [--json]
       tether-fleet baseline show <pool> <name@version[#digest]> [--json]
       tether-fleet baseline create <pool> <name@version> --android <profile@image>
           [--cores <1-16>] [--memory-mb <512-65536>] [--gpu auto|host|swiftshader_indirect] [--json]
       tether-fleet baseline create <pool> <name@version> --ios <type@runtime> [--json]
       tether-fleet baseline prepare <pool> <name@version> --from <name@version[#digest]>
           [--install <app>]... [--run-flow <file>]... [--daemon <path to tether>] [--json]
       tether-fleet baseline prepare <pool> <name@version> --discard [--json]
       tether-fleet baseline save <pool> <name@version> [--yes] [--json]
       tether-fleet baseline check <pool> [<name@version>] [--max-age <30d>] [--json]
       tether-fleet baseline remove <pool> <name@version> [--recipe|--image] [--apply] [--json]
Use the absolute path to a private worker pool. create saves a device recipe: a worker
starts from a fresh guest of an installed catalog image. prepare starts one device that no
hub offers, and save keeps it as you set it up: a worker starts from its own copy.";

pub fn run(args: &[String]) -> Result<i32, String> {
    let words = args
        .iter()
        .map(String::as_str)
        .filter(|word| *word != "--json")
        .collect::<Vec<_>>();
    if words.len() + 1 < args.len() {
        return Err(HELP.into());
    }
    if let ["baseline", rest @ ..] = words.as_slice()
        && let ["prepare" | "save" | "check" | "remove", ..] = rest
    {
        return manage::run(rest, words.len() < args.len()).unwrap_or_else(|| Err(HELP.into()));
    }
    let mut list = false;
    let mut preparations = Vec::new();
    let recipes = match words.as_slice() {
        ["baseline", "--help" | "-h"] => {
            println!("{HELP}");
            return Ok(exit::OK);
        }
        ["baseline", "list", pool] => {
            list = true;
            preparations = prepare::list(Path::new(pool))?;
            Baseline::list(Path::new(pool))?
        }
        ["baseline", "show", pool, id] => vec![Baseline::load(Path::new(pool), id)?],
        [
            "baseline",
            "create",
            pool,
            id,
            flag @ ("--ios" | "--android"),
            spec,
            rest @ ..,
        ] => {
            let platform = if *flag == "--ios" {
                Platform::Ios
            } else {
                Platform::Android
            };
            let hardware = hardware(rest)?;
            fits_this_mac(&hardware)?;
            vec![Baseline::create_with(
                Path::new(pool),
                id,
                platform,
                spec,
                hardware,
            )?]
        }
        _ => return Err(HELP.into()),
    };
    if words.len() < args.len() {
        let mut values = recipes.iter().map(|recipe| {
            let mut data = json!(recipe);
            data["pin"] = recipe.pin().into();
            data["kind"] = recipe.kind().as_str().into();
            data
        });
        if list {
            let mut data = json!({"items":values.collect::<Vec<_>>()});
            if !preparations.is_empty() {
                data["preparations"] = preparations
                    .iter()
                    .map(|(one, running)| {
                        json!({"id": one.id, "from": one.from, "device": one.device,
                            "ready": one.ready, "running": running, "created_at": one.created_at})
                    })
                    .collect();
            }
            print_json(&data);
        } else if let Some(one) = values.next() {
            print_json(&one);
        }
    } else {
        if recipes.is_empty() {
            println!("No baselines in this pool.");
        }
        for recipe in recipes {
            let platform = match recipe.platform() {
                Platform::Android => "Android",
                Platform::Ios => "iOS",
            };
            match recipe.hardware().argument() {
                Some(hardware) => {
                    println!("{}  {platform}  {}  {hardware}", recipe.id(), recipe.spec())
                }
                None => println!("{}  {platform}  {}", recipe.id(), recipe.spec()),
            }
            if let Some(image) = recipe.image() {
                println!(
                    "  Saved device, {}{}.",
                    manage::size(image.bytes),
                    if image.quiet {
                        ""
                    } else {
                        ", saved before it became quiet"
                    }
                );
            }
            println!("  --fleet-baseline {}", recipe.pin());
        }
        for (one, running) in preparations {
            let state = match (running, one.ready) {
                (true, true) => "running, to be set up and saved",
                (true, false) => "starting",
                (false, true) => "stopped, can be saved",
                (false, false) => "never started; discard it",
            };
            println!("{}  in preparation: {state}", one.id);
        }
    }
    Ok(exit::OK)
}

/// Reads `--cores`, `--memory-mb` and `--gpu`, each at most once.
fn hardware(words: &[&str]) -> Result<Hardware, String> {
    let mut hardware = Hardware::default();
    let mut words = words.iter();
    while let Some(flag) = words.next() {
        let value = words.next().ok_or(HELP)?;
        let number = || value.parse::<u32>().map_err(|_| HELP.to_owned());
        match *flag {
            "--cores" if hardware.cores.is_none() => {
                hardware.cores = Some(u8::try_from(number()?).map_err(|_| HELP)?)
            }
            "--memory-mb" if hardware.memory_mb.is_none() => hardware.memory_mb = Some(number()?),
            "--gpu" if hardware.gpu.is_none() => hardware.gpu = Some((*value).to_owned()),
            _ => return Err(HELP.into()),
        }
    }
    Ok(hardware)
}

/// A recipe this Mac cannot run would only fail every start. The daemon checks again where the
/// emulator is made, in case the pool moves to a smaller Mac.
fn fits_this_mac(hardware: &Hardware) -> Result<(), String> {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    if hardware.cores.is_some_and(|n| usize::from(n) > cores) {
        return Err(format!("This Mac has {cores} cores; ask for no more."));
    }
    // Off a Mac, or when macOS does not answer, the worker's own check is the one that counts.
    if let Some(wanted) = hardware.memory_mb
        && let Some(total) = physical_memory_mb()
    {
        let half = total / 2;
        if u64::from(wanted) > half {
            return Err(format!(
                "Ask for at most half of this Mac's memory ({half} MB) for one emulator."
            ));
        }
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn physical_memory_mb() -> Option<u64> {
    None
}

#[cfg(target_os = "macos")]
fn physical_memory_mb() -> Option<u64> {
    let mut bytes: u64 = 0;
    let mut size = std::mem::size_of::<u64>();
    // SAFETY: the name is a NUL-terminated literal and the output buffer is a u64 of `size` bytes.
    let status = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut bytes).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (status == 0 && bytes > 0).then_some(bytes >> 20)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_flags_are_read_once_each_and_checked_against_this_mac() {
        let read = hardware(&["--cores", "2", "--memory-mb", "2048", "--gpu", "host"]).unwrap();
        assert_eq!(
            read.argument().as_deref(),
            Some("cores=2,memory=2048,gpu=host")
        );
        assert!(hardware(&["--cores", "2", "--cores", "3"]).is_err());
        assert!(hardware(&["--cores"]).is_err());
        assert!(hardware(&["--cores", "300"]).is_err());
        assert!(hardware(&["--disk", "4"]).is_err());
        if cfg!(target_os = "macos") {
            assert!(physical_memory_mb().is_some_and(|mb| mb > 0));
        }
        let too_many = Hardware {
            cores: Some(16),
            ..Hardware::default()
        };
        let cores = std::thread::available_parallelism().unwrap().get();
        assert_eq!(fits_this_mac(&too_many).is_err(), cores < 16);
        if let Some(total) = physical_memory_mb() {
            let too_much = Hardware {
                memory_mb: Some(u32::try_from(total / 2 + 1).unwrap()),
                ..Hardware::default()
            };
            assert!(fits_this_mac(&too_much).is_err());
        }
    }
}
