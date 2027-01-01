//! Making, copying and removing a person's simulators.
use std::path::PathBuf;

use tether_core::device::DeviceBackend;
use tether_core::model::{
    DeviceDescriptor, DeviceError, DevicePlatform, DeviceResult, SimulatorCatalog, SimulatorModel,
    SimulatorRuntime, UnavailablePlatform,
};

use crate::control::{Control, ask};
use crate::launcher::{Listed, path_text};
use crate::local::LocalSimulators;
use crate::{failure, is_worker_name};

/// The longest name x86sim's own interface gives a device.
const MAX_NAME: usize = 60;

fn checked(name: &str) -> DeviceResult<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME {
        return Err(DeviceError::OperationFailed(format!(
            "A simulator's name has 1 to {MAX_NAME} characters."
        )));
    }
    if name.starts_with('-') || name.contains(char::is_control) || is_worker_name(name) {
        return Err(failure("x86sim cannot use this name."));
    }
    Ok(name)
}

/// The iPhones and iPads of `x86sim device models`: a name, an identifier such as `iPhone18,1`
/// and the screen, in columns of a fixed width that a long name pushes aside.
fn models(text: &str) -> Vec<(String, DevicePlatform)> {
    text.lines()
        .filter_map(|line| {
            let (at, identifier) = line.split_whitespace().find_map(|word| {
                let (family, _) = word.split_once(',')?;
                let family = family.trim_end_matches(|c: char| c.is_ascii_digit());
                let at = word.as_ptr() as usize - line.as_ptr() as usize;
                matches!(family, "iPhone" | "iPad").then_some((at, family))
            })?;
            let name = line[..at].trim();
            // Apple's firmware itself instead of a simulator, which a session cannot drive.
            if name.is_empty() || name.ends_with("(retail)") {
                return None;
            }
            let platform = if identifier == "iPad" {
                DevicePlatform::IpadOs
            } else {
                DevicePlatform::Ios
            };
            Some((name.to_owned(), platform))
        })
        .collect()
}

/// The iOS runtimes of `x86sim device runtimes`, newest first: the system, its version, its build
/// and its folder, which is what a new device names it by.
fn runtimes(text: &str) -> Vec<SimulatorRuntime> {
    let rows: Vec<[&str; 4]> = text
        .lines()
        .filter_map(|line| line.split_whitespace().collect::<Vec<_>>().try_into().ok())
        .filter(|[system, ..]: &[&str; 4]| *system == "iOS")
        .collect();
    let mut found: Vec<_> = rows
        .iter()
        .map(|[_, version, build, folder]| {
            let twins = rows.iter().filter(|other| other[1] == *version).count();
            let build = (twins > 1).then(|| format!(" ({build})"));
            SimulatorRuntime {
                id: (*folder).to_owned(),
                name: format!("iOS {version}{}", build.unwrap_or_default()),
                platform: DevicePlatform::Ios,
                version: (*version).to_owned(),
            }
        })
        .collect();
    let number = |runtime: &SimulatorRuntime| -> Vec<u32> {
        let parts = runtime.version.split('.');
        parts.map(|part| part.parse().unwrap_or(0)).collect()
    };
    found.sort_by_key(|runtime| std::cmp::Reverse(number(runtime)));
    found
}

impl LocalSimulators {
    pub(crate) async fn catalog(&self) -> DeviceResult<SimulatorCatalog> {
        let (models_text, runtimes_text) = tokio::try_join!(
            ask(&self.launcher, &["device", "models"], 30),
            ask(&self.launcher, &["device", "runtimes"], 30),
        )?;
        let runtimes = runtimes(&runtimes_text);
        if runtimes.is_empty() {
            return Ok(SimulatorCatalog {
                unavailable: vec![UnavailablePlatform {
                    platform: DevicePlatform::Ios,
                    reason: "x86sim has no iOS runtime yet. It downloads one in its own window."
                        .into(),
                }],
                ..Default::default()
            });
        }
        // Which of them runs a model is checked when a device is made, and the answer says so.
        let runtime_ids: Vec<String> = runtimes.iter().map(|runtime| runtime.id.clone()).collect();
        let models = models(&models_text)
            .into_iter()
            .map(|(name, platform)| SimulatorModel {
                id: name.clone(),
                name,
                platform,
                hardware: None,
                runtime_ids: runtime_ids.clone(),
            })
            .collect();
        Ok(SimulatorCatalog {
            models,
            runtimes,
            unavailable: vec![],
        })
    }

    pub(crate) async fn create(
        &self,
        name: &str,
        model: &str,
        version: Option<&str>,
    ) -> DeviceResult<DeviceDescriptor> {
        let name = checked(name)?;
        let catalog = self.catalog().await?;
        if let Some(missing) = catalog.unavailable.first() {
            return Err(DeviceError::OperationFailed(missing.reason.clone()));
        }
        let known = |known: &SimulatorModel| known.name.eq_ignore_ascii_case(model.trim());
        let model = catalog
            .models
            .iter()
            .find(|one| known(one))
            .ok_or_else(|| {
                let names: Vec<_> = catalog.models.iter().map(|one| &*one.name).collect();
                DeviceError::OperationFailed(format!(
                    "There is no device type \"{model}\". There are: {}.",
                    names.join(", ")
                ))
            })?;
        let runtime = version
            .map(|wanted| {
                let bare = wanted.trim().trim_start_matches("iOS ");
                let fits = |one: &&SimulatorRuntime| one.id == bare || one.version == bare;
                catalog.runtimes.iter().find(fits).ok_or_else(|| {
                    let names: Vec<_> = catalog.runtimes.iter().map(|one| &*one.name).collect();
                    DeviceError::OperationFailed(format!(
                        "No runtime for \"{wanted}\" is installed. There are: {}.",
                        names.join(", ")
                    ))
                })
            })
            .transpose()?;
        let mut args = vec!["device", "create", "--model", &model.name];
        // The folder tells two builds of one version apart. Without a wish x86sim takes the one
        // made for the model.
        if let Some(runtime) = runtime {
            let twins = catalog
                .runtimes
                .iter()
                .filter(|one| one.version == runtime.version);
            let exact = twins.count() == 1 || version == Some(&*runtime.id);
            args.extend(["--os", if exact { &runtime.id } else { &runtime.version }]);
        }
        args.push(name);
        // It may copy gigabytes.
        let folder = ask(&self.launcher, &args, 900).await?;
        self.made(&folder).await
    }

    /// The device whose folder a command printed last.
    async fn made(&self, printed: &str) -> DeviceResult<DeviceDescriptor> {
        let folder = PathBuf::from(printed.lines().last().unwrap_or_default().trim());
        let same = |device: &Listed| device.path == folder;
        let device = self.listed_as(same).await?;
        device.ok_or_else(|| failure("x86sim made the simulator and does not list it."))
    }

    pub(crate) async fn rename(&self, id: &str, name: &str) -> DeviceResult<()> {
        let name = checked(name)?;
        let device = self.find(id, true).await?;
        // The file is where x86sim's own interface writes a new name.
        let file = device.path.join("name");
        std::fs::write(file, format!("{name}\n"))
            .map_err(|_| failure("The simulator's name cannot be written."))?;
        self.changed(id).await;
        Ok(())
    }

    pub(crate) async fn clone(&self, id: &str, name: &str) -> DeviceResult<DeviceDescriptor> {
        let name = checked(name)?;
        let control = self.stopped(id).await?;
        let folder = control.text(&["clone", name], 900).await?;
        self.made(&folder).await
    }

    pub(crate) async fn erase(&self, id: &str) -> DeviceResult<()> {
        self.stopped(id).await?.run(&["erase"], 600).await?;
        self.changed(id).await;
        Ok(())
    }

    pub(crate) async fn delete(&self, id: &str) -> DeviceResult<()> {
        let device = self.find(id, true).await?;
        self.stopped(id).await?;
        let gone = ["device", "delete", path_text(&device.path)?];
        let deleted = ask(&self.launcher, &gone, 600).await;
        self.changed(id).await;
        deleted.map(drop)
    }

    /// The control of a device that is off.
    async fn stopped(&self, id: &str) -> DeviceResult<Control> {
        let device = self.find(id, true).await?;
        if device.state != "off" {
            return Err(DeviceError::OperationFailed(format!(
                "Shut down {} first.",
                device.name
            )));
        }
        Ok(Control::new(&self.launcher, &device.path))
    }

    async fn listed_as(
        &self,
        wanted: impl Fn(&Listed) -> bool + Send,
    ) -> DeviceResult<Option<DeviceDescriptor>> {
        let found = self.phones(true).await?.into_iter().find(|one| wanted(one));
        let Some(found) = found else { return Ok(None) };
        let devices = self.devices(false).await?;
        Ok(devices.into_iter().find(|device| device.id == found.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iphones_and_ipads_are_read_from_the_models() {
        let text = "\
iPhone 17 Pro                      iPhone18,1   1206x2622 @3x
iPad Pro (12.9-inch) (6th generation) (16GB) iPad14,5     2048x2732 @2x
Apple Watch Series 11 (46mm)       Watch7,9     416x496 @2x  watchOS
iPhone 14 (retail)                 iPhone14,7   1170x2532 @3x  retail (experimental), iOS 27.3
iPhone18,1
";
        assert_eq!(
            models(text),
            [
                ("iPhone 17 Pro".into(), DevicePlatform::Ios),
                (
                    "iPad Pro (12.9-inch) (6th generation) (16GB)".into(),
                    DevicePlatform::IpadOs
                ),
            ]
        );
    }

    #[test]
    fn runtimes_come_newest_first_and_twins_name_their_build() {
        let text = "\
iOS      26.3   23D127     ios-26.3-23D127-arm64
iOS      27.2   24B8117    ios-27.2-24B8117-arm64
iOS      27.2   24B91016s  ios-27.2-24B91016s-arm64
watchOS  27.2   24S1       watchos-27.2-24S1-arm64
";
        let names: Vec<_> = runtimes(text).into_iter().map(|one| one.name).collect();
        assert_eq!(
            names,
            ["iOS 27.2 (24B8117)", "iOS 27.2 (24B91016s)", "iOS 26.3"]
        );
    }

    #[test]
    fn a_name_is_one_the_launcher_takes_and_no_workers() {
        assert_eq!(checked(" My Phone "), Ok("My Phone"));
        for name in ["", "  ", "--stop", "a\nb", "TetherTest-0123456789abc"] {
            assert!(checked(name).is_err(), "{name}");
        }
        assert!(checked(&"x".repeat(61)).is_err());
    }
}
