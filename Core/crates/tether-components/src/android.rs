//! Android system images as they lie in the SDK, and the virtual devices that use them.

use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::places::Places;
use crate::wire::{Devices, Row, RowState};
use crate::{Component, Platform, Reason, Refusal, Tools};

const MANY: usize = 200;
const DEVICES: usize = 1_000;
const FILES: usize = 10_000;

pub(crate) struct Image {
    pub identity: String,
    pub component: Option<Component>,
    pub row: Row,
}

fn children(folder: &Path, most: usize) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .take(most)
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

fn name(path: &Path) -> Option<&str> {
    path.file_name()?.to_str()
}

/// A small text file, never a pipe or a device.
fn small_file(path: &Path) -> Option<String> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    file.take(64 << 10).read_to_string(&mut text).ok()?;
    Some(text)
}

fn value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        let (name, value) = line.split_once('=')?;
        (name.trim() == key).then_some(value.trim())
    })
}

fn size(folder: &Path) -> u64 {
    let mut total = 0;
    let mut folders = vec![folder.to_owned()];
    let mut left = FILES;
    while let Some(folder) = folders.pop() {
        for path in children(&folder, left) {
            left = left.saturating_sub(1);
            let Ok(info) = path.symlink_metadata() else {
                continue;
            };
            if info.is_dir() {
                folders.push(path);
            } else {
                total += info.blocks() * 512;
            }
        }
    }
    total
}

/// The image folders each virtual device uses, relative to the SDK, or `None` for a device whose
/// configuration cannot be read: it may use any image.
fn devices(folders: &[PathBuf]) -> Vec<Option<Vec<String>>> {
    let mut seen = Vec::new();
    for folder in folders {
        for path in children(folder, DEVICES) {
            let device = match path.extension().and_then(|e| e.to_str()) {
                Some("avd") => path,
                Some("ini") => {
                    let text = small_file(&path).unwrap_or_default();
                    match value(&text, "path") {
                        Some(device) if Path::new(device).is_absolute() => device.into(),
                        _ => continue,
                    }
                }
                _ => continue,
            };
            // A pointer whose device was deleted is not a device.
            if let Ok(device) = fs::canonicalize(&device)
                && !seen.contains(&device)
            {
                seen.push(device);
            }
        }
    }
    seen.iter()
        .map(|device| {
            let text = small_file(&device.join("config.ini"))?;
            let images: Vec<String> = ["image.sysdir.1", "image.sysdir.2"]
                .iter()
                .filter_map(|key| value(&text, key))
                .map(str::to_owned)
                .collect();
            (!images.is_empty()).then_some(images)
        })
        .collect()
}

pub(crate) fn images(tools: &Tools, places: &Places) -> Result<Vec<Image>, Refusal> {
    let root = tools.sdk_root.as_ref().ok_or(Reason::ToolsMissing)?;
    let tether = devices(&places.avd_folders);
    let others = devices(&tools.avd_folders);
    let mut found = Vec::new();
    for platform in children(&root.join("system-images"), MANY) {
        let Some(version) = name(&platform).and_then(|name| name.strip_prefix("android-")) else {
            continue;
        };
        for tag_folder in children(&platform, MANY) {
            for folder in children(&tag_folder, MANY) {
                let (Some(tag), Some(abi)) = (name(&tag_folder), name(&folder)) else {
                    continue;
                };
                let relative = format!("system-images/android-{version}/{tag}/{abi}");
                let uses = |devices: &[Option<Vec<String>>]| {
                    let count = devices
                        .iter()
                        .filter(|images| {
                            images.as_ref().is_none_or(|images| {
                                images.iter().any(|image| {
                                    let image = image.trim_end_matches('/');
                                    image == relative || Path::new(image) == folder
                                })
                            })
                        })
                        .count();
                    u32::try_from(count).unwrap_or(u32::MAX)
                };
                let properties = small_file(&folder.join("source.properties"));
                let package = folder.join("package.xml").metadata().ok();
                let whole = folder.join("system.img").is_file()
                    && properties.is_some()
                    && package.is_some();
                let revision = properties
                    .as_deref()
                    .and_then(|text| value(text, "Pkg.Revision"))
                    .unwrap_or_default();
                found.push(Image {
                    identity: package.map_or_else(String::new, |info| {
                        format!(
                            "{revision}:{}:{}:{}",
                            info.ino(),
                            info.mtime(),
                            info.mtime_nsec()
                        )
                    }),
                    component: (tools.abi == Some(abi))
                        .then(|| Component::parse(Platform::Android, version, Some(tag)).ok())
                        .flatten(),
                    row: Row {
                        platform: Platform::Android,
                        version: version.to_owned(),
                        build: Some(revision.to_owned()).filter(|text| !text.is_empty()),
                        tag: Some(tag.to_owned()),
                        abi: Some(abi.to_owned()),
                        size_bytes: size(&folder),
                        state: if whole {
                            RowState::Installed
                        } else {
                            RowState::Incomplete
                        },
                        installed_at: None,
                        for_booking: false,
                        devices: Devices {
                            tether: uses(&tether),
                            others: uses(&others),
                        },
                    }
                    .checked(),
                });
            }
        }
    }
    found.truncate(MANY);
    Ok(found)
}

/// The licenses named in sdkmanager's output, `License android-sdk-license:` on a line of its
/// own.
pub(crate) fn licences(output: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for line in output.lines() {
        if let Some(id) = line
            .trim()
            .strip_prefix("License ")
            .and_then(|rest| rest.strip_suffix(':'))
            .filter(|id| crate::reason::valid_licence(id))
            && !found.iter().any(|known| known == id)
            && found.len() < 16
        {
            found.push(id.to_owned());
        }
    }
    found
}
