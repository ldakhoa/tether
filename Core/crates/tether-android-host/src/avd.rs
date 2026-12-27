//! Virtual devices the worker creates for a lease, written straight into its private AVD folder.
//! Writing the two files `avdmanager` would write needs no Java on the machine.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;

use crate::HostError;
use crate::sdk::SystemImage;
use crate::world::{AVD_PREFIX, TEST_AVD_PREFIX, World, is_worker_avd_name};

/// A device model: the size and density of its screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Profile {
    /// The name a lease asks for.
    pub name: &'static str,
    /// The emulator's own hardware profile id.
    pub device: &'static str,
    pub display_name: &'static str,
    pub width: u32,
    pub height: u32,
    pub density: u32,
}

pub const PROFILES: [Profile; 5] = [
    Profile {
        name: "phone",
        device: "pixel_5",
        display_name: "Pixel 5",
        width: 1080,
        height: 2340,
        density: 440,
    },
    // Same aspect ratio and size in dp as phone, fewer pixels for the CPU to draw.
    Profile {
        name: "phone-live",
        device: "pixel_5",
        display_name: "Pixel 5 Live",
        width: 648,
        height: 1404,
        density: 264,
    },
    Profile {
        name: "pixel-9",
        device: "pixel_9",
        display_name: "Pixel 9",
        width: 1080,
        height: 2424,
        density: 420,
    },
    Profile {
        name: "small-phone",
        device: "pixel",
        display_name: "Pixel",
        width: 720,
        height: 1280,
        density: 320,
    },
    Profile {
        name: "tablet",
        device: "pixel_c",
        display_name: "Pixel C",
        width: 1600,
        height: 2560,
        density: 320,
    },
];

impl Profile {
    pub fn named(name: &str) -> Result<Self, HostError> {
        PROFILES
            .iter()
            .find(|profile| profile.name == name)
            .copied()
            .ok_or_else(|| {
                let names: Vec<&str> = PROFILES.iter().map(|profile| profile.name).collect();
                HostError::Setup(format!(
                    "There is no device model named {name}. Choose one of: {}.",
                    names.join(", ")
                ))
            })
    }
}

/// How the emulator draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuMode {
    /// The host's GPU (`-gpu host`).
    Hardware,
    /// The CPU, for a machine without a usable GPU, with one of the modes `emulator -help-gpu`
    /// lists: Lavapipe on Linux and SwiftShader on macOS. On x86-64 Linux the code that emulator
    /// 37.3.10 lets SwiftShader make reads outside its memory while apps draw, which ends the
    /// emulator in the middle of a lease.
    Software,
}

impl GpuMode {
    pub fn emulator_value(self) -> &'static str {
        match self {
            Self::Hardware => "host",
            Self::Software if cfg!(target_os = "linux") => "lavapipe",
            Self::Software => "swiftshader",
        }
    }

    /// The mode for this machine: the GPU on macOS, the CPU on Linux, where a server's GPU
    /// driver is the most common reason an emulator does not start. A start with the GPU that
    /// fails is tried once more with the CPU.
    pub fn automatic() -> Self {
        if cfg!(target_os = "macos") {
            Self::Hardware
        } else {
            Self::Software
        }
    }
}

/// What one virtual device is made of.
#[derive(Debug, Clone, PartialEq)]
pub struct AvdSpec {
    pub image: SystemImage,
    pub profile: Profile,
    pub memory_mb: u32,
    pub cores: u32,
    pub gpu: GpuMode,
    /// Cuts the device off from every network, the host's loopback included. adb, the console
    /// and gRPC still work: they do not go through the guest's network.
    pub block_network: bool,
}

/// A virtual device the worker made, deleted again with [`World::delete_avd`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Avd {
    pub name: String,
    pub folder: PathBuf,
}

/// A new, unused name. `test` gives the `TetherTest-` form that test runs on a shared machine
/// must use.
pub fn new_name(test: bool) -> String {
    let prefix = if test { TEST_AVD_PREFIX } else { AVD_PREFIX };
    format!("{prefix}{}", uuid::Uuid::new_v4().hyphenated())
}

/// Writes the AVD's pointer file and its `config.ini` into the world's AVD folder.
pub fn create(world: &World, name: &str, spec: &AvdSpec) -> Result<Avd, HostError> {
    if !is_worker_avd_name(name) {
        return Err(HostError::Setup(format!(
            "{name} is not a name a worker gives a virtual device."
        )));
    }
    let folder = world.avd_home().join(format!("{name}.avd"));
    fs::DirBuilder::new().mode(0o700).create(&folder)?;
    let result = (|| {
        write_new(&folder.join("config.ini"), &config(name, spec).into_bytes())?;
        let pointer = format!(
            "avd.ini.encoding=UTF-8\npath={}\npath.rel=avd/{name}.avd\ntarget={}\n",
            folder.display(),
            spec.image.platform
        );
        write_new(
            &world.avd_home().join(format!("{name}.ini")),
            pointer.as_bytes(),
        )
    })();
    if let Err(error) = result {
        let _ = world.delete_avd(name);
        return Err(error);
    }
    Ok(Avd {
        name: name.to_owned(),
        folder,
    })
}

fn write_new(path: &std::path::Path, data: &[u8]) -> Result<(), HostError> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(data)?;
    Ok(())
}

/// The `config.ini` of a device: no audio, no cameras, no SD card, no Play Store sign-in, and a
/// hardware keyboard so that typed text reaches fields without the on-screen keyboard's help.
pub fn config(name: &str, spec: &AvdSpec) -> String {
    let image = &spec.image;
    let cpu = if image.abi.starts_with("arm64") {
        "arm64"
    } else {
        "x86_64"
    };
    let lines = [
        format!("AvdId={name}"),
        format!("avd.ini.displayname={name}"),
        format!("abi.type={}", image.abi),
        format!("hw.cpu.arch={cpu}"),
        format!("hw.cpu.ncore={}", spec.cores),
        format!("hw.ramSize={}", spec.memory_mb),
        "vm.heapSize=256".into(),
        "disk.dataPartition.size=4G".into(),
        format!("image.sysdir.1={}", image.relative_folder()),
        format!("tag.id={}", image.tag),
        format!(
            "tag.display={}",
            image.tag_display.as_deref().unwrap_or(&image.tag)
        ),
        format!("hw.device.name={}", spec.profile.device),
        "hw.device.manufacturer=Google".into(),
        format!("hw.lcd.width={}", spec.profile.width),
        format!("hw.lcd.height={}", spec.profile.height),
        format!("hw.lcd.density={}", spec.profile.density),
        "hw.keyboard=yes".into(),
        "hw.mainKeys=no".into(),
        "hw.gpu.enabled=yes".into(),
        format!("hw.gpu.mode={}", spec.gpu.emulator_value()),
        "hw.audioInput=no".into(),
        "hw.audioOutput=no".into(),
        "hw.camera.back=none".into(),
        "hw.camera.front=none".into(),
        "hw.sdCard=no".into(),
        "hw.accelerometer=yes".into(),
        "hw.gps=yes".into(),
        "hw.sensors.orientation=yes".into(),
        "showDeviceFrame=no".into(),
        "PlayStore.enabled=false".into(),
        "fastboot.forceColdBoot=yes".into(),
    ];
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdk::Sdk;

    fn spec(sdk: &Sdk) -> AvdSpec {
        AvdSpec {
            image: sdk.image(Some("android-35"), "arm64-v8a").unwrap(),
            profile: Profile::named("phone").unwrap(),
            memory_mb: 2048,
            cores: 2,
            gpu: GpuMode::Software,
            block_network: false,
        }
    }

    #[test]
    fn writes_a_device_the_emulator_can_start() {
        let folder = tempfile::tempdir().unwrap();
        let sdk = crate::sdk::tests::fake_sdk(&folder.path().join("sdk"));
        let (world, _) = World::open(&folder.path().join("world")).unwrap();
        let name = new_name(true);
        let avd = create(&world, &name, &spec(&sdk)).unwrap();
        let config = fs::read_to_string(avd.folder.join("config.ini")).unwrap();
        assert!(
            config.contains("image.sysdir.1=system-images/android-35/google_apis/arm64-v8a/\n")
        );
        assert!(config.contains("hw.lcd.density=440\n"));
        let software = GpuMode::Software.emulator_value();
        assert!(config.contains(&format!("hw.gpu.mode={software}\n")));
        let pointer = fs::read_to_string(world.avd_home().join(format!("{name}.ini"))).unwrap();
        assert!(pointer.contains(&format!("path.rel=avd/{name}.avd\n")));
        assert!(pointer.contains("target=android-35\n"));
        world.delete_avd(&name).unwrap();
        assert!(!avd.folder.exists());
    }

    #[test]
    fn the_live_profile_preserves_the_layout_and_changes_the_raster() {
        let phone = Profile::named("phone").unwrap();
        let live = Profile::named("phone-live").unwrap();
        assert_eq!(
            (phone.width, phone.height, phone.density),
            (1080, 2340, 440)
        );
        assert_eq!((live.width, live.height, live.density), (648, 1404, 264));
        assert_eq!(live.width * phone.density, phone.width * live.density);
        assert_eq!(live.height * phone.density, phone.height * live.density);
        assert_ne!(live.display_name, phone.display_name);
        let folder = tempfile::tempdir().unwrap();
        let sdk = crate::sdk::tests::fake_sdk(&folder.path().join("sdk"));
        let mut request = spec(&sdk);
        request.profile = live;
        let avd = config(&new_name(true), &request);
        for entry in [
            "hw.lcd.width=648",
            "hw.lcd.height=1404",
            "hw.lcd.density=264",
        ] {
            assert!(avd.lines().any(|line| line == entry), "{entry}");
        }
        if cfg!(target_os = "linux") {
            assert!(avd.lines().any(|line| line == "hw.gpu.mode=lavapipe"));
        }
    }

    #[test]
    fn refuses_a_name_a_worker_would_not_give() {
        let folder = tempfile::tempdir().unwrap();
        let sdk = crate::sdk::tests::fake_sdk(&folder.path().join("sdk"));
        let (world, _) = World::open(&folder.path().join("world")).unwrap();
        for name in [
            "Pixel_9_Pro_Fold",
            "Fleet-CI-../escape",
            "TetherTest-Android",
        ] {
            assert!(create(&world, name, &spec(&sdk)).is_err(), "{name}");
        }
        assert!(Profile::named("watch").is_err());
    }
}
