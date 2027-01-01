//! Validate both private copies and exact recipients before asking for either installation.
use super::{Failure, Globals, Parsed, Session, exit, remote_connect, render};
use serde_json::json;
use std::{fs, path::Path};
use tether_fleet_client::{devices, session::LocalSession};

fn invalid(message: &str) -> Failure {
    Failure::new(exit::USAGE, message)
}

fn snapshot(from: &Path, to: &Path, depth: usize) -> std::io::Result<()> {
    let meta = from.symlink_metadata()?;
    if meta.is_file() {
        fs::copy(from, to)?;
    } else if meta.is_dir() && depth < 48 {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            snapshot(&entry.path(), &to.join(entry.file_name()), depth + 1)?;
        }
    } else {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    Ok(())
}

fn rows(session: &mut Session) -> Result<Vec<devices::Row>, Failure> {
    let result = session.call("list_devices", Default::default())?;
    if result["isError"] == true {
        return Err(invalid("Could not list recipients."));
    }
    Ok(devices::parse(&render::texts(&result).join("\n")))
}

fn recipient(
    list: &[devices::Row],
    id: &str,
    kind: &str,
    platform: &str,
) -> Result<devices::Row, Failure> {
    let mut matches = list.iter().filter(|d| d.id.eq_ignore_ascii_case(id));
    let device = matches
        .next()
        .filter(|d| d.is_booted() && d.id == id && d.kind == kind && d.platform == platform);
    device
        .filter(|_| matches.next().is_none())
        .cloned()
        .ok_or_else(|| {
            invalid("Select one exact running iPhone simulator and one exact Android emulator.")
        })
}

pub fn run(p: &Parsed, g: &Globals) -> Result<i32, Failure> {
    let value = |key: &str| match p.values(key) {
        [one] if !one.trim().is_empty() => Ok(one.as_str()),
        _ => Err(invalid(&format!("Supply --{key} exactly once."))),
    };
    let [app, apk] = p.positionals.as_slice() else {
        return Err(invalid("Choose a simulator .app and an Android .apk."));
    };
    let ios = value("ios-device")?;
    let android = value("android-device")?;
    let bundle = value("ios-id")?;
    let package = value("android-id")?;
    if ios.eq_ignore_ascii_case(android)
        || g.device.is_some()
        || remote_connect::target(&g.options)?.is_some()
        || !app.ends_with(".app")
        || !apk.ends_with(".apk")
    {
        return Err(invalid(
            "Use only the two explicit local recipient IDs, a simulator .app and an Android .apk.",
        ));
    }
    let stage = tempfile::tempdir().map_err(|_| invalid("Cannot stage builds privately."))?;
    let builds = [
        stage.path().join("Simulator.app"),
        stage.path().join("Android.apk"),
    ];
    for (source, destination) in [app, apk].into_iter().zip(&builds) {
        snapshot(Path::new(source), destination, 0)
            .map_err(|_| invalid("Use readable local builds without symbolic links."))?;
    }
    if tether_device_agent::simulator_app_id(&builds[0]).as_deref() != Some(bundle)
        || tether_device_agent::android_package_id(&builds[1])
            .ok()
            .as_deref()
            != Some(package)
    {
        return Err(invalid(
            "Check both build formats, simulator platform, bundle ID and package ID. Nothing installed.",
        ));
    }
    let mut sessions = [
        Session::open_local(&g.options)?,
        Session::open_local(&g.options)?,
    ];
    if sessions[0].instance().is_none() || sessions[0].instance() != sessions[1].instance() {
        return Err(invalid("Use one up-to-date local host."));
    }
    for s in &sessions {
        s.require("install_app")?;
    }
    let registrations = sessions[0].registrations()?;
    let list = rows(&mut sessions[0])?;
    let selected = [
        recipient(&list, ios, "simulator", "iOS")?,
        recipient(&list, android, "emulator", "android")?,
    ];
    for (session, device) in sessions.iter_mut().zip(&selected) {
        let expected = registrations
            .get(&device.id)
            .ok_or_else(|| invalid("Cannot verify the selected recipient."))?;
        session.pin(&device.id, expected)?;
    }
    for (i, (session, target)) in sessions.iter_mut().zip(&selected).enumerate() {
        let now = rows(session)?;
        let current = session.registrations()?;
        for d in &selected[i..] {
            if recipient(&now, &d.id, &d.kind, &d.platform)? != *d
                || current.get(&d.id) != registrations.get(&d.id)
            {
                return Err(invalid(
                    "Recipient changed. Check the devices before continuing.",
                ));
            }
        }
        let args = serde_json::Map::from_iter([
            ("device".into(), json!(target.id)),
            ("path".into(), json!(builds[i])),
        ]);
        let result = LocalSession::call(session, "install_app", args)?;
        if result["isError"] == true {
            return Ok(render::show(
                &result,
                &render::Output {
                    tool: "install_app",
                    json: g.json,
                    save_to: None,
                    path_only: false,
                },
            ));
        }
        eprintln!("Installed the {} build.", target.platform);
    }
    if g.json {
        println!("{}", json!({"installed":[ios,android]}));
    }
    Ok(exit::OK)
}
