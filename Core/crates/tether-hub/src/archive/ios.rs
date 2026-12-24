use std::fs::File;
use std::io::{self, Cursor, Read};

use flate2::read::DeflateDecoder;
use plist::Value;
use plist::stream::{Event, Reader};
use rawzip::{RECOMMENDED_BUFFER_SIZE, ZipArchive};

use super::{Metadata, Result, text};

const BAD_PLIST: &str = "The app must have a readable Info.plist.";
const BAD_EXECUTABLE: &str = "The app has a missing or invalid executable.";
const MIXED: &str =
    "This build mixes simulator and device slices. Upload one build for each of them.";
const UNSIGNED: &str = "This build is for real devices and has no provisioning profile. Sign it with a profile that contains the test phones.";

/// Reads what the hub shows of an app. `profile` says whether the app holds a provisioning
/// profile; a build for real devices without one cannot be installed anywhere.
pub(super) fn metadata(bytes: &[u8], app: &str, profile: bool, ipa: File) -> Result<Metadata> {
    let plist = read_plist(bytes)?;
    let fields = plist.as_dictionary().ok_or(BAD_PLIST)?;
    let string = |key: &str| fields.get(key).and_then(Value::as_string).and_then(text);
    let executable = match fields.get("CFBundleExecutable") {
        None => app.trim_end_matches(".app"),
        Some(value) => value.as_string().ok_or(BAD_EXECUTABLE)?,
    };
    if executable.is_empty() || executable.contains(['/', '\\']) || executable == "Info.plist" {
        return Err(BAD_EXECUTABLE.into());
    }
    let slices = check_executable(ipa, &format!("Payload/{app}/{executable}"))?;
    let device = match slices {
        Slices {
            simulator: true,
            device: true,
        } => return Err(MIXED.into()),
        Slices {
            simulator: false,
            device: false,
        } => profile,
        Slices { device, .. } => device,
    };
    if device && !profile {
        return Err(UNSIGNED.into());
    }
    let version = |key: &str| {
        string(key).or_else(|| {
            fields
                .get(key)?
                .as_unsigned_integer()
                .map(|number| number.to_string())
        })
    };
    Ok(Metadata {
        platform: "ios",
        name: string("CFBundleDisplayName").or_else(|| string("CFBundleName")),
        bundle_id: string("CFBundleIdentifier"),
        process_name: text(executable).filter(|name| name.len() <= 255 && name == executable),
        version: version("CFBundleShortVersionString"),
        number: version("CFBundleVersion"),
        abis: None,
        target: Some(if device { "device" } else { "simulator" }),
        minimum_os: string("MinimumOSVersion").filter(|value| plain_version(value)),
    })
}

/// Whether this is a version of up to three numbers, such as `17.4`.
fn plain_version(value: &str) -> bool {
    value.split('.').count() <= 3
        && value.split('.').all(|part| {
            (1..=4).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit())
        })
}

/// What the slices of an executable say they were built for. A slice from before iOS 12, or in
/// a format this does not read, says nothing.
#[derive(Default, Clone, Copy)]
struct Slices {
    simulator: bool,
    device: bool,
}

fn read_plist(bytes: &[u8]) -> Result<Value> {
    let mut events = Vec::new();
    let mut depth = 0usize;
    let mut budget = 16 * 1024 * 1024usize;
    for event in Reader::new(Cursor::new(bytes)) {
        let event = event.map_err(|_| BAD_PLIST)?;
        let cost = match &event {
            Event::StartDictionary(length) | Event::StartArray(length) => {
                depth += 1;
                if depth > 64 || length.unwrap_or_default() > 100_000 {
                    return Err(BAD_PLIST.into());
                }
                64 * length.unwrap_or_default() as usize
            }
            Event::EndCollection => {
                depth = depth.checked_sub(1).ok_or(BAD_PLIST)?;
                0
            }
            Event::Data(data) => data.len(),
            Event::String(string) => string.len(),
            _ => 0,
        };
        budget = budget.checked_sub(cost + 128).ok_or(BAD_PLIST)?;
        events.push(Ok(event));
    }
    Value::from_events(events).map_err(|_| BAD_PLIST.into())
}

fn check_executable(ipa: File, executable: &str) -> Result<Slices> {
    let mut buffer = vec![0; RECOMMENDED_BUFFER_SIZE];
    let archive = ZipArchive::from_file(ipa, &mut buffer)?;
    let mut entries = archive.entries(&mut buffer);
    while let Some(header) = entries.next_entry()? {
        if header.file_path().as_bytes() == executable.as_bytes() {
            let entry = archive.get_entry(header.wayfinder())?;
            let mut reader = DeflateDecoder::new(entry.reader());
            return check_platforms(&mut reader, header.uncompressed_size_hint());
        }
    }
    Err(BAD_EXECUTABLE.into())
}

const FAT_MAGIC: u32 = 0xcafebabe;
const FAT_MAGIC_64: u32 = 0xcafebabf;
const MH_MAGIC: u32 = 0xfeedface;
const MH_MAGIC_64: u32 = 0xfeedfacf;
const LC_BUILD_VERSION: u32 = 0x32;
const PLATFORM_IOS: u32 = 2;
const PLATFORM_IOSSIMULATOR: u32 = 7;

fn word(reader: &mut dyn Read, little: bool) -> io::Result<u32> {
    let mut bytes = [0; 4];
    reader.read_exact(&mut bytes)?;
    Ok(if little {
        u32::from_le_bytes(bytes)
    } else {
        u32::from_be_bytes(bytes)
    })
}

fn skip(reader: &mut dyn Read, count: u64) -> Result<()> {
    if io::copy(&mut reader.take(count), &mut io::sink())? != count {
        return Err(BAD_EXECUTABLE.into());
    }
    Ok(())
}

fn check_platforms(reader: &mut dyn Read, size: u64) -> Result<Slices> {
    let mut found = Slices::default();
    if size < 4 {
        return Ok(found);
    }
    let magic = word(reader, false)?;
    let little = matches!(magic.swap_bytes(), FAT_MAGIC | FAT_MAGIC_64);
    let fat = if little { magic.swap_bytes() } else { magic };
    if !matches!(fat, FAT_MAGIC | FAT_MAGIC_64) {
        check_slice(reader, magic, size, &mut found)?;
        return Ok(found);
    }
    let count = word(reader, little)?;
    if !(1..=64).contains(&count) {
        return Err(BAD_EXECUTABLE.into());
    }
    let read_size = |reader: &mut dyn Read| -> io::Result<u64> {
        if fat == FAT_MAGIC {
            return word(reader, little).map(u64::from);
        }
        let mut bytes = [0; 8];
        reader.read_exact(&mut bytes)?;
        Ok(if little {
            u64::from_le_bytes(bytes)
        } else {
            u64::from_be_bytes(bytes)
        })
    };
    let mut slices = Vec::new();
    for _ in 0..count {
        skip(reader, 8)?;
        slices.push((read_size(reader)?, read_size(reader)?));
        skip(reader, if fat == FAT_MAGIC { 4 } else { 8 })?;
    }
    slices.sort_unstable();
    let mut position = 8 + u64::from(count) * if fat == FAT_MAGIC { 20 } else { 32 };
    let mut previous_end = position;
    for (offset, length) in slices {
        if offset < previous_end || offset > size || length < 4 || length > size - offset {
            return Err(BAD_EXECUTABLE.into());
        }
        skip(reader, offset - position)?;
        let mut slice = reader.take(length);
        let magic = word(&mut slice, false)?;
        check_slice(&mut slice, magic, length, &mut found)?;
        previous_end = offset + length;
        position = previous_end - slice.limit();
    }
    Ok(found)
}

fn check_slice(reader: &mut dyn Read, magic: u32, size: u64, found: &mut Slices) -> Result<()> {
    let little = matches!(magic.swap_bytes(), MH_MAGIC | MH_MAGIC_64);
    let header_size = match if little { magic.swap_bytes() } else { magic } {
        MH_MAGIC => 28,
        MH_MAGIC_64 => 32,
        _ => return Ok(()),
    };
    skip(reader, 12)?;
    let count = word(reader, little)?;
    let mut remaining = word(reader, little)?;
    if count > 8192 || header_size + u64::from(remaining) > size {
        return Err(BAD_EXECUTABLE.into());
    }
    skip(reader, header_size - 24)?;
    for _ in 0..count {
        let command = word(reader, little)?;
        let length = word(reader, little)?;
        if length < 8 || length > remaining {
            return Err(BAD_EXECUTABLE.into());
        }
        remaining -= length;
        if command == LC_BUILD_VERSION {
            if length < 24 {
                return Err(BAD_EXECUTABLE.into());
            }
            let platform = word(reader, little)?;
            let minimum = word(reader, little)?;
            match platform {
                PLATFORM_IOS => found.device |= minimum == 0 || minimum >> 16 >= 12,
                PLATFORM_IOSSIMULATOR => found.simulator = true,
                _ => return Err("This executable was not built for iOS.".into()),
            }
            skip(reader, u64::from(length - 16))?;
        } else {
            skip(reader, u64::from(length - 8))?;
        }
    }
    Ok(())
}
