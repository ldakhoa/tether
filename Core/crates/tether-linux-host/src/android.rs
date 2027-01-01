//! Each requested slot has a private worker folder. Only AndroidHost knows about adb, the
//! emulator process, recovery markers or AVD files. Never enumerate the user's devices.
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use tether_android_host::{AndroidHost, HostOptions, LeaseRequest, avd::Profile, check, sdk::Sdk};
use tether_core::device::DeviceBackend;

#[derive(Debug, PartialEq, Eq)]
pub struct Slot {
    pub name: String,
    profile: String,
    image: Option<String>,
}

impl Slot {
    pub fn parse(text: &str) -> Result<Self, String> {
        let (name, rest) = text.split_once('=').ok_or(
            "On Linux use --boot-avd slot=profile@image, for example left=phone@android-35.",
        )?;
        if name.is_empty()
            || name.len() > 24
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(
                "Use 1 to 24 lowercase letters, digits or hyphens for the Android slot.".into(),
            );
        }
        let (profile, image) = match rest.split_once('@') {
            Some((profile, image))
                if image.starts_with("android-")
                    && image
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_;".contains(&b)) =>
            {
                (profile, Some(image.to_owned()))
            }
            Some(_) => return Err("Choose an installed Android image such as android-35.".into()),
            None => (rest, None),
        };
        Profile::named(profile).map_err(|e| e.to_string())?;
        Ok(Self {
            name: name.into(),
            profile: profile.into(),
            image,
        })
    }
}

fn in_wsl() -> bool {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .is_ok_and(|s| s.to_lowercase().contains("microsoft"))
}

pub fn check_installation(state: &Path, slots: &[Slot]) -> Result<Sdk, String> {
    if !cfg!(all(target_arch = "x86_64", target_os = "linux")) {
        return Err("Standalone Android requires x86-64 Linux and KVM.".into());
    }
    let mut inputs = check::CheckInputs::new(
        Sdk::usual_root(),
        state
            .ancestors()
            .find(|p| p.is_dir())
            .unwrap_or(Path::new(".")),
    );
    if in_wsl() {
        inputs.wsl = Some(check::Distribution {
            systemd: Path::new("/run/systemd/system").exists(),
        });
    }
    let mut errors: Vec<_> = check::run(&inputs)
        .into_iter()
        .filter(|line| line.status == check::Status::Fail && line.id != "serve_image")
        .map(|line| line.message)
        .collect();
    let sdk = Sdk::locate(inputs.sdk.as_deref())
        .map_err(|_| "No Android SDK found. Set ANDROID_HOME to an installed SDK.".to_owned());
    match &sdk {
        Err(error) => errors.push(error.clone()),
        Ok(sdk) => {
            for (name, path) in [
                ("platform-tools/adb", sdk.adb()),
                ("emulator/emulator", sdk.emulator()),
            ] {
                if !path
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                {
                    errors.push(format!("Install {name} in the Android SDK."));
                }
            }
            if slots.is_empty()
                && let Err(e) = sdk.image(None, "x86_64")
            {
                errors.push(e.to_string());
            }
            for slot in slots {
                if let Err(e) = sdk.image(slot.image.as_deref(), "x86_64") {
                    errors.push(format!("{}: {e}", slot.name));
                }
            }
        }
    }
    if errors.is_empty() {
        sdk
    } else {
        Err(errors.join("\n"))
    }
}

pub struct Instance {
    pub host: Arc<AndroidHost>,
    pub id: String,
    pub slot: String,
}

pub async fn prepare(state: &Path, slots: &[Slot]) -> Result<Vec<Instance>, String> {
    if slots.is_empty() {
        return Ok(vec![]);
    }
    let sdk = check_installation(state, slots)?;
    let mut instances = Vec::new();
    for slot in slots {
        let root = state.join(format!("android-{}", slot.name));
        let result = prepare_one(&root, slot, &sdk).await;
        match result {
            Ok(instance) => instances.push(instance),
            Err(reason) => {
                stop(&instances).await?;
                return Err(format!("{}: {reason}", slot.name));
            }
        }
    }
    Ok(instances)
}

async fn prepare_one(root: &Path, slot: &Slot, sdk: &Sdk) -> Result<Instance, String> {
    super::private_folder(root)?;
    let mut options = HostOptions::new(root.to_owned());
    options.sdk = Some(sdk.root.clone());
    options.test_names = true;
    let host = Arc::new(
        AndroidHost::open(options)
            .await
            .map_err(|e| e.to_string())?,
    );
    let request = LeaseRequest {
        profile: slot.profile.clone(),
        image: slot.image.clone(),
        block_network: true,
        ..Default::default()
    };
    let made = if !host.recovery().kept.is_empty() {
        Err("Cannot prove ownership of a previous emulator. Check the slot's private state.".into())
    } else {
        host.prepare(&request, None)
            .await
            .map_err(|e| e.to_string())
    };
    match made {
        Ok(made) => Ok(Instance {
            host,
            id: made.descriptor.id,
            slot: slot.name.clone(),
        }),
        Err(e) => {
            host.shut_down()
                .await
                .map_err(|cleanup| format!("{e}. Cleanup failed: {cleanup}"))?;
            Err(e)
        }
    }
}

pub fn boot(instances: &[Instance], json: bool) -> tokio::task::JoinSet<()> {
    let mut jobs = tokio::task::JoinSet::new();
    // Two simultaneous cold starts under nested virtualization can leave
    // Android's system UI unresponsive even after the launcher first draws.
    // Limit just these starts. Both running devices remain usable together.
    let turns = in_wsl().then(|| Arc::new(tokio::sync::Mutex::new(())));
    for Instance { host, id, slot } in instances {
        let (host, id, slot) = (host.clone(), id.clone(), slot.clone());
        let selected = host
            .registered_device()
            .filter(|(device, token)| device.id == id && !token.is_empty());
        let turns = turns.clone();
        jobs.spawn(async move {
            let _turn = match turns {
                Some(turns) => Some(turns.lock_owned().await),
                None => None,
            };
            let result = match selected {
                Some((_, token)) => tether_core::device::with_registration(&id, &token, host.boot(&id)).await,
                None => Err(tether_core::model::DeviceError::DeviceNotFound(id.clone())),
            };
            let state = if result.is_ok() { "booted" } else { "failed" };
            if json {
                println!("{}",serde_json::json!({"event":"android","slot":slot,"device":id,"state":state}));
            } else {
                println!("Android {slot}: {state} ({id})");
            }
            if let Err(reason) = result {
                eprintln!("{slot}: {reason}. Check the device and retry only this boot with tether boot {id}.");
            }
        });
    }
    jobs
}

pub async fn stop(instances: &[Instance]) -> Result<(), String> {
    let mut errors = vec![];
    for instance in instances {
        if let Err(reason) = instance.host.shut_down().await {
            errors.push(format!("{}: {reason}", instance.slot));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_managed_slots_with_known_profiles() {
        for bad in [
            "Work",
            "../work=phone",
            "=phone",
            "office=real",
            "one=phone@../sdk",
            "one=tablet@",
        ] {
            assert!(Slot::parse(bad).is_err(), "{bad}");
        }
        let slot = Slot::parse("left=phone@android-35;google_apis;x86_64").unwrap();
        assert_eq!(slot.name, "left");
        assert_eq!(slot.image.as_deref(), Some("android-35;google_apis;x86_64"));
    }
}
