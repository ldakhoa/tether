//! Tags an administrator gives a device from the hub, beside those its Mac gives it.
//!
//! They are kept in `hub.json` with the Mac they belong to, by the id the Mac itself uses for the
//! device, because the session id people see is made from both. They outlast a restart and an
//! absence, and are gone when the Mac is removed.
//!
//! A Mac can delete a device and make another under the same id, as with an emulator's name. So
//! the tags also keep what kind of device they were given to, and wait while another kind of
//! device has the id: an administrator said it of the first one only.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use tether_hub_link::DeviceSummary;
use tether_hub_link::mac::{MAX_TAGS, NONE, valid_tag};

/// The most devices of one Mac that have tags from the hub, so that `hub.json` stays small.
pub(crate) const MAX_TAGGED: usize = 256;

/// Whose word a tag is, as answers say it.
pub(crate) const FROM_MAC: &str = "mac";
pub(crate) const FROM_HUB: &str = "hub";

/// The tags of one device from the hub.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubTags {
    #[serde(default)]
    tags: Vec<String>,
    /// The device's name then, to show it by while its Mac is away. A new name changes nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    /// What the device was. A part that is missing, because the hub had not seen the device or
    /// its Mac did not say, fits every device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    os_version: Option<String>,
}

/// The tags of a device from both sides, with whose word each is.
pub(crate) struct Joined {
    /// The Mac's in its order, then what the hub adds.
    pub tags: Vec<String>,
    pub sources: BTreeMap<String, Vec<&'static str>>,
}

impl HubTags {
    /// `tags`, which were checked, for `device`; None is a device the hub has not seen.
    pub(crate) fn new(mut tags: Vec<String>, device: Option<&DeviceSummary>) -> Self {
        tags.sort_unstable();
        let mut given = Self {
            tags,
            ..Self::default()
        };
        if let Some(device) = device {
            given.name = Some(device.name.clone());
            given.kind = Some(device.kind.clone());
            given.platform = Some(device.platform.clone());
            given.model = device.model.clone();
            // A real device is updated and stays the same device.
            given.os_version = (device.os_version.clone()).filter(|_| device.kind != "physical");
        }
        given
    }

    /// The tags. The file can be edited by hand, so what no command would write is left out.
    pub(crate) fn tags(&self) -> Vec<String> {
        let mut kept: Vec<String> = Vec::new();
        for tag in &self.tags {
            if kept.len() == MAX_TAGS {
                break;
            }
            if valid_tag(tag) && tag != NONE && !kept.contains(tag) {
                kept.push(tag.clone());
            }
        }
        kept
    }

    /// Whether `device` is the one the tags were given to, as far as the hub can tell.
    pub(crate) fn fits(&self, device: &DeviceSummary) -> bool {
        let same = |given: &Option<String>, now: Option<&str>| match (given.as_deref(), now) {
            (Some(given), Some(now)) => given == now,
            _ => true,
        };
        same(&self.kind, Some(&device.kind))
            && same(&self.platform, Some(&device.platform))
            && same(&self.model, device.model.as_deref())
            && same(&self.os_version, device.os_version.as_deref())
    }

    /// The tags of `device` with these; None when these add nothing to say about it.
    pub(crate) fn joined(&self, device: &DeviceSummary) -> Option<Joined> {
        let given = self.tags();
        if given.is_empty() || !self.fits(device) {
            return None;
        }
        let mut tags = device.tags.clone();
        let mut sources: BTreeMap<String, Vec<&'static str>> = (mac_tags(device).into_iter())
            .map(|tag| (tag, vec![FROM_MAC]))
            .collect();
        for tag in given {
            sources.entry(tag.clone()).or_default().push(FROM_HUB);
            if !tags.contains(&tag) {
                tags.push(tag);
            }
        }
        Some(Joined { tags, sources })
    }
}

/// What the Mac says of `device`: its own tags, and those a lab phone was enrolled with.
pub(crate) fn mac_tags(device: &DeviceSummary) -> Vec<String> {
    let mut tags = device.tags.clone();
    for tag in device.lab.iter().flat_map(|lab| &lab.tags) {
        if !tags.contains(tag) {
            tags.push(tag.clone());
        }
    }
    tags
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn device(more: serde_json::Value) -> DeviceSummary {
        let mut row = json!({"id": "Pixel_9", "name": "Test Pixel", "kind": "emulator",
            "platform": "android", "state": "shutdown", "model": "Pixel 9", "os_version": "16"});
        for (name, value) in more.as_object().unwrap() {
            row[name] = value.clone();
        }
        serde_json::from_value(row).unwrap()
    }

    fn given(tags: &[&str], device: Option<&DeviceSummary>) -> HubTags {
        HubTags::new(tags.iter().map(|tag| (*tag).to_owned()).collect(), device)
    }

    #[test]
    fn a_tag_from_both_sides_is_listed_once_with_both_sources() {
        let row = device(json!({"tags": ["gpu", "ci"]}));
        let joined = given(&["gpu", "beta"], Some(&row)).joined(&row).unwrap();
        assert_eq!(joined.tags, ["gpu", "ci", "beta"]);
        assert_eq!(
            json!(joined.sources),
            json!({"beta": ["hub"], "ci": ["mac"], "gpu": ["mac", "hub"]})
        );
        assert!(given(&[], Some(&row)).joined(&row).is_none());
    }

    #[test]
    fn both_sides_have_their_own_limit() {
        use tether_hub_link::mac::MAX_DEVICE_TAGS;
        let many = |count: usize, prefix: &str| -> Vec<String> {
            (0..count).map(|n| format!("{prefix}{n}")).collect()
        };
        let row = device(json!({"tags": many(MAX_DEVICE_TAGS, "m")}));
        let joined = HubTags::new(many(MAX_TAGS, "h"), None).joined(&row);
        assert_eq!(joined.unwrap().tags.len(), MAX_DEVICE_TAGS + MAX_TAGS);
        // A file edited by hand gives no more than a command would.
        let edited: HubTags = serde_json::from_value(json!({
            "tags": ([many(MAX_TAGS + 5, "h"), vec!["Not a tag".into(), "none".into()]].concat())
        }))
        .unwrap();
        assert_eq!(edited.tags().len(), MAX_TAGS);
        let odd: HubTags =
            serde_json::from_value(json!({"tags": ["none", "A B", "ci", "ci"]})).unwrap();
        assert_eq!(odd.tags(), ["ci"]);
    }

    #[test]
    fn the_tags_wait_while_another_device_has_the_id() {
        let first = device(json!({}));
        let tags = given(&["gpu"], Some(&first));
        // The same device under another name, in another state, or from a Mac that says less.
        for same in [
            json!({"name": "Renamed", "state": "booted"}),
            json!({"model": null, "os_version": null}),
        ] {
            assert!(tags.joined(&device(same)).is_some());
        }
        for other in [
            json!({"os_version": "15"}),
            json!({"model": "Pixel Tablet"}),
            json!({"platform": "iOS"}),
            json!({"kind": "simulator"}),
        ] {
            assert!(tags.joined(&device(other.clone())).is_none(), "{other}");
        }
        // Given before the hub ever saw the device: they are for whatever has the id.
        assert!(given(&["gpu"], None).joined(&first).is_some());
        // An update does not make a real device another one.
        let phone = device(json!({"kind": "physical"}));
        let updated = device(json!({"kind": "physical", "os_version": "17"}));
        assert!(given(&["gpu"], Some(&phone)).joined(&updated).is_some());
    }
}
