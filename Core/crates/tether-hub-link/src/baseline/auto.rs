//! Recipes made from a model and an OS version, for a target that names no baseline.
//!
//! `auto-<model>-<os>` is made only from what is installed. Nothing is downloaded.

use std::path::Path;

use super::installed::Installed;
use super::{Baseline, Hardware, Platform, version};

/// A dotted version as numbers, or nothing for any other text.
pub fn numbers(text: &str) -> Option<Vec<u32>> {
    let parts = text
        .split('.')
        .map(|part| {
            (part.len() <= 4 && part.bytes().all(|b| b.is_ascii_digit()))
                .then(|| part.parse().ok())
                .flatten()
        })
        .collect::<Option<Vec<u32>>>()?;
    (1..=3).contains(&parts.len()).then_some(parts)
}

/// True when `version` is `wanted` or a more exact version of it: 27.1 fits 27, 27.10 does not
/// fit 27.1.
pub fn fits(version: &str, wanted: &str) -> bool {
    match (numbers(version), numbers(wanted)) {
        (Some(version), Some(wanted)) => version.starts_with(&wanted),
        _ => false,
    }
}

/// Lowercase letters and digits, with one hyphen for anything between them.
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_owned()
}

/// The name of the automatic recipe for a kind, without a version.
pub fn name(model: &str, os: &str) -> Option<String> {
    let name = format!("auto-{}-{}", slug(model), slug(os));
    version(&format!("{name}@1")).ok()?;
    Some(name)
}

/// What an automatic target runs on this Mac.
#[derive(Clone, Debug)]
pub enum Choice {
    /// The newest version, which still says what is installed.
    Made(Box<Baseline>),
    /// A version that does not exist yet.
    New { id: String, spec: String },
}

/// The automatic recipe for a kind on this Mac. Changes nothing. `Ok(None)` when nothing
/// installed fits.
pub fn choose(
    root: &Path,
    platform: Platform,
    model: &str,
    os: &str,
    installed: &Installed,
) -> Result<Option<Choice>, &'static str> {
    let Some(name) = name(model, os) else {
        return Err(
            "Use the name of a device model and an OS version, such as iPhone 17 and 27.0.",
        );
    };
    let spec = match platform {
        Platform::Ios => installed.simulator_spec(model, os),
        Platform::Android => installed.emulator_spec(model, os),
    };
    let Some(spec) = spec else {
        return Ok(None);
    };
    choose_spec(root, &name, spec).map(Some)
}

fn choose_spec(root: &Path, name: &str, spec: String) -> Result<Choice, &'static str> {
    let newest = Baseline::list(root)?
        .into_iter()
        .filter(|one| version(one.id()).is_ok_and(|(found, _)| found == name))
        .max_by_key(|one| version(one.id()).map_or(0, |(_, number)| number));
    let next = match newest {
        Some(one) if one.spec() == spec && one.image().is_none() => {
            return Ok(Choice::Made(Box::new(one)));
        }
        Some(one) => version(one.id())?.1.saturating_add(1),
        None => 1,
    };
    Ok(Choice::New {
        id: format!("{name}@{next}"),
        spec,
    })
}

/// Resolve a private preparation to an immutable native recipe, before starting any guest.
/// A plain kind cannot inherit custom hardware from a previously named recipe.
pub fn for_preparation(
    root: &Path,
    destination: &str,
    platform: Platform,
    model: &str,
    os: &str,
    image_tag: Option<&str>,
    installed: &Installed,
) -> Result<Baseline, &'static str> {
    let spec = installed.preparation_spec(platform, model, os, image_tag)?;
    // A one-off tag must not replace the newest recipe of an automatic worker target.
    let mut name = name(model, os).ok_or("Choose a device model and OS version.")?;
    if let Some(tag) = image_tag {
        name.push('-');
        name.push_str(&slug(tag));
    }
    if version(destination)?.0 == name {
        return Err("Choose a name for the saved device different from its automatic recipe.");
    }
    match choose_spec(root, &name, spec)? {
        Choice::Made(one) if one.platform() == platform && one.hardware().is_empty() => Ok(*one),
        Choice::Made(_) => {
            Err("The existing recipe has different hardware. Select it explicitly with --from.")
        }
        Choice::New { id, spec } => Baseline::create(root, &id, platform, &spec),
    }
}

/// Like [`choose`], and makes the version when it does not exist yet.
pub fn recipe(
    root: &Path,
    platform: Platform,
    model: &str,
    os: &str,
    installed: &Installed,
) -> Result<Option<Baseline>, &'static str> {
    match choose(root, platform, model, os, installed)? {
        None => Ok(None),
        Some(Choice::Made(one)) => Ok(Some(*one)),
        Some(Choice::New { id, spec }) => {
            Baseline::create_with(root, &id, platform, &spec, Hardware::default()).map(Some)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_match_by_whole_numbers_and_names_stay_within_a_baseline_name() {
        assert!(fits("27.1", "27") && fits("27.0", "27.0") && !fits("27.10", "27.1"));
        assert!(!fits("27", "27.0") && !fits("27.0", "") && !fits("27.0", "27.x"));
        assert_eq!(
            name("iPad Pro 13-inch (M4)", "27.0").as_deref(),
            Some("auto-ipad-pro-13-inch-m4-27-0")
        );
        assert_eq!(name(&"long".repeat(20), "27"), None);
    }
}
