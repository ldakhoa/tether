//! Operator policy for the device-control API. Bind both ends to account
//! token IDs. A replacement Mac with the same display name gets no grants.
use std::collections::HashMap;
use std::io::{self, Read};
use std::num::NonZeroU32;
use std::path::Path;

use tether_hub_link::lease::port_list::PortList;

pub(crate) mod compare;
pub(super) mod live;

/// The file's name in the state folder.
pub(crate) const FILE: &str = "device-pools.json";

#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Mode {
    Shared,
    AgentsOnly,
    SingleUse,
}

#[derive(serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Grant {
    mac: String,
    mode: Mode,
    tokens: Vec<Token>,
    /// The operator's declaration for this worker, including devices it could make.
    #[serde(default, deserialize_with = "present")]
    device_location: Option<tether_hub_link::device_filter::DeviceLocation>,
    #[serde(default, deserialize_with = "limit")]
    max_lease_seconds: Option<NonZeroU32>,
    #[serde(default)]
    profiles: Vec<Profile>,
    /// What a hold's lease channel may do on this Mac's devices, among what the Mac offers.
    /// Absent allows whatever the Mac's owner turned on; an empty list allows nothing.
    #[serde(default)]
    allow: Option<Vec<tether_hub_link::lease::Feature>>,
    /// What narrows the channel of a hold on this Mac further.
    #[serde(default, deserialize_with = "present")]
    limits: Option<Limits>,
    /// The enrolled lab phones of this Mac its tokens may hold: aliases (`lab-ios-0123abcd`) or
    /// `tag:<tag>`. Only for a Mac in `agents_only` mode. Without this list no token gets a real
    /// device from the Mac.
    #[serde(default)]
    lab_phones: Vec<String>,
    /// Only the devices that have all of these tags, from their Mac or from the hub. This narrows
    /// what the row grants and never adds to it.
    #[serde(default)]
    tags: Vec<String>,
    /// Whether a booking may have this Mac install a system it lacks. The hub's and the Mac's own
    /// settings must allow it as well.
    #[serde(default = "yes")]
    downloads: bool,
}

fn yes() -> bool {
    true
}

#[derive(serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Limits {
    /// The only ports of a held device that port rules may name. Absent allows any.
    #[serde(default, deserialize_with = "present")]
    ports: Option<PortList>,
}

/// A key that is written has a value: null is refused and never read as "no limit".
fn present<'de, D: serde::Deserializer<'de>, T: serde::Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// A device token of a pool: its id alone, or with how many devices it may hold and wait for.
#[derive(serde::Deserialize, PartialEq)]
#[serde(untagged)]
enum Token {
    Id(String),
    Limited(Limited),
}

#[derive(serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Limited {
    id: String,
    /// The most devices the token holds and waits for at once, over all Macs.
    max_held: usize,
}

impl Token {
    fn id(&self) -> &str {
        match self {
            Self::Id(id) => id,
            Self::Limited(token) => &token.id,
        }
    }

    fn valid(&self) -> bool {
        valid(self.id())
            && match self {
                Self::Id(_) => true,
                Self::Limited(token) => (1..=MAX_HELD).contains(&token.max_held),
            }
    }
}

/// The highest `max_held`.
const MAX_HELD: usize = 512;

#[derive(serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Profile {
    session_id: String,
    model: String,
    os_version: String,
    /// The operator permits an explicit, one-session clean start for this
    /// virtual device. Pool names and capability labels confer no permission.
    #[serde(default)]
    disposable_qa: bool,
    #[serde(deserialize_with = "traits")]
    traits: std::collections::BTreeMap<String, String>,
}

fn traits<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<std::collections::BTreeMap<String, String>, D::Error> {
    let text: String = serde::Deserialize::deserialize(d)?;
    let values =
        tether_hub_link::device_filter::profile_traits(&text).map_err(serde::de::Error::custom)?;
    if values.contains_key("isolation") {
        return Err(serde::de::Error::custom("Isolation cannot be declared."));
    }
    if values.contains_key("device_location") || values.contains_key("egress") {
        return Err(serde::de::Error::custom(
            "A profile cannot declare a worker's location or egress support.",
        ));
    }
    // What becomes of a device after a lease follows from how its Mac runs.
    if values.contains_key("retention") {
        return Err(serde::de::Error::custom("Retention cannot be declared."));
    }
    Ok(values)
}

// Only omission disables the cap. Never silently turn a null, zero or
// malformed limit into an unlimited lease.
fn limit<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<NonZeroU32>, D::Error> {
    serde::Deserialize::deserialize(d).map(Some)
}

#[derive(PartialEq)]
pub(super) struct Pools(Option<HashMap<String, Grant>>, Names);

/// The operator's names for groups of Macs, by Mac. A name chooses among the Macs a token may use
/// and gives no right to any.
type Names = HashMap<String, Vec<String>>;

/// The file: the rows alone, or the rows with names for groups of their Macs.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum File {
    Rows(Vec<Grant>),
    Named(Named),
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    pools: Vec<Grant>,
    #[serde(default)]
    names: Groups,
}

/// The Macs of each name. A name given twice is refused, not merged.
#[derive(Default)]
struct Groups(Vec<(String, Vec<String>)>);

impl<'de> serde::Deserialize<'de> for Groups {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Groups;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("names, each with a list of Mac IDs")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Groups, A::Error> {
                let mut groups: Vec<(String, Vec<String>)> = Vec::new();
                while let Some((name, macs)) = map.next_entry::<String, Vec<String>>()? {
                    if groups.iter().any(|(other, _)| *other == name) {
                        return Err(serde::de::Error::custom("A name is given twice."));
                    }
                    groups.push((name, macs));
                }
                Ok(Groups(groups))
            }
        }
        d.deserialize_map(Visitor)
    }
}

/// The most names a file may give.
const MAX_NAMES: usize = 64;

/// The names by Mac, sorted; None when one is malformed or lists a Mac without a row.
fn names(groups: Groups, grants: &HashMap<String, Grant>) -> Option<Names> {
    if groups.0.len() > MAX_NAMES {
        return None;
    }
    let mut names = Names::new();
    for (name, macs) in groups.0 {
        if !tether_hub_link::choice::valid_pool_name(&name) || macs.is_empty() {
            return None;
        }
        for mac in macs {
            if !grants.contains_key(&mac) {
                return None;
            }
            let of_mac = names.entry(mac).or_default();
            if of_mac.contains(&name) {
                return None;
            }
            of_mac.push(name.clone());
        }
    }
    for list in names.values_mut() {
        list.sort_unstable();
    }
    Some(names)
}

impl Pools {
    /// The IDs of the Macs that have a row, sorted.
    pub(super) fn rows(&self) -> Vec<String> {
        let mut macs: Vec<String> = self.0.iter().flat_map(HashMap::keys).cloned().collect();
        macs.sort_unstable();
        macs
    }

    pub(super) fn has_row(&self, mac: &str) -> bool {
        (self.0.as_ref()).is_some_and(|rows| rows.contains_key(mac))
    }

    /// Every name the file gives a group of Macs, sorted.
    pub(super) fn names(&self) -> Vec<String> {
        let names: std::collections::BTreeSet<&String> = self.1.values().flatten().collect();
        names.into_iter().cloned().collect()
    }

    /// The IDs of the Macs the file names `name`, sorted; none without the name.
    pub(super) fn macs_named(&self, name: &str) -> Vec<String> {
        let mut macs: Vec<String> = (self.1.iter())
            .filter(|(_, names)| names.iter().any(|other| other == name))
            .map(|(mac, _)| mac.clone())
            .collect();
        macs.sort_unstable();
        macs
    }

    pub(super) fn load(root: &Path, required: bool) -> io::Result<Self> {
        let path = root.join(FILE);
        match path.symlink_metadata() {
            Err(error) if !required && error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self(None, Names::new()));
            }
            Err(error) => return Err(error),
            Ok(meta) if !meta.is_file() => return Err(invalid()),
            Ok(_) => {}
        }
        let mut data = Vec::new();
        std::fs::File::open(path)?
            .take(65537)
            .read_to_end(&mut data)?;
        Self::parse(&data)
    }

    /// Reads and checks the content of a file.
    pub(super) fn parse(data: &[u8]) -> io::Result<Self> {
        if data.len() > 65536 {
            return Err(invalid());
        }
        let (rows, groups) = match serde_json::from_slice(data).map_err(|_| invalid())? {
            File::Rows(rows) => (rows, Groups::default()),
            File::Named(file) => (file.pools, file.names),
        };
        let mut grants = HashMap::new();
        for row in rows {
            let mut seen = std::collections::HashSet::new();
            for profile in &row.profiles {
                if profile.session_id.len() != 43
                    || !crate::secrets::well_formed(&profile.session_id)
                    || !seen.insert(&profile.session_id)
                    || profile.model.trim().is_empty()
                    || profile.os_version.trim().is_empty()
                {
                    return Err(invalid());
                }
            }
            let lab_entry = |entry: &String| {
                tether_hub_link::lab::valid_alias(entry)
                    || entry
                        .strip_prefix("tag:")
                        .is_some_and(tether_hub_link::lab::valid_tag)
            };
            if (!row.lab_phones.is_empty() && row.mode != Mode::AgentsOnly)
                || row.lab_phones.len() > 256
                || !row.lab_phones.iter().all(lab_entry)
                || row.tags.len() > tether_hub_link::mac::MAX_TAGS
                || !row
                    .tags
                    .iter()
                    .all(|tag| tether_hub_link::mac::valid_tag(tag))
                || !valid_mac(&row.mac)
                || !row.tokens.iter().all(Token::valid)
                || grants.insert(row.mac.clone(), row).is_some()
            {
                return Err(invalid());
            }
        }
        let names = names(groups, &grants).ok_or_else(invalid)?;
        Ok(Self(Some(grants), names))
    }

    pub(super) fn device_location(
        &self,
        mac: Option<&str>,
    ) -> Option<tether_hub_link::device_filter::DeviceLocation> {
        self.0.as_ref()?.get(mac?)?.device_location
    }

    pub(super) fn profile(
        &self,
        mac: Option<&str>,
        host: &str,
        device: &tether_hub_link::DeviceSummary,
    ) -> Option<&std::collections::BTreeMap<String, String>> {
        self.matching_profile(mac, host, device).map(|p| &p.traits)
    }

    pub(super) fn disposable_qa(
        &self,
        mac: Option<&str>,
        host: &str,
        device: &tether_hub_link::DeviceSummary,
    ) -> bool {
        mac.and_then(|id| self.0.as_ref()?.get(id))
            .is_some_and(|grant| grant.mode == Mode::Shared)
            && matches!(device.kind.as_str(), "simulator" | "emulator")
            && self
                .matching_profile(mac, host, device)
                .is_some_and(|p| p.disposable_qa)
    }

    fn matching_profile(
        &self,
        mac: Option<&str>,
        host: &str,
        device: &tether_hub_link::DeviceSummary,
    ) -> Option<&Profile> {
        let grant = self.0.as_ref()?.get(mac?)?;
        if grant.profiles.is_empty() {
            return None;
        }
        let session = crate::secrets::hash(&format!("fleet-device:{host}/{}", device.id));
        let model = device.model.as_deref()?;
        let os = device.os_version.as_deref()?;
        grant
            .profiles
            .iter()
            .find(|p| p.session_id == session && p.model == model && p.os_version == os)
    }

    /// The names of the groups Mac `mac` is in.
    pub(super) fn names_of(&self, mac: Option<&str>) -> &[String] {
        mac.and_then(|id| self.1.get(id)).map_or(&[], Vec::as_slice)
    }

    /// Whether the operator wrote a pool file at all.
    pub(super) fn configured(&self) -> bool {
        self.0.is_some()
    }

    /// Whether `token` may hold the lab phone `device` of `mac`: the pool file exists, the Mac
    /// serves agents only, the token is listed, and the grant names the phone or one of its tags.
    /// No file, or no grant, gives no real device.
    pub(super) fn allows_lab(
        &self,
        mac: Option<&str>,
        token: &str,
        device: &tether_hub_link::DeviceSummary,
    ) -> bool {
        let Some(lab) = device.lab.as_ref() else {
            return false;
        };
        let Some(grant) = mac.and_then(|id| self.0.as_ref()?.get(id)) else {
            return false;
        };
        grant.mode == Mode::AgentsOnly
            && grant.tokens.iter().any(|entry| entry.id() == token)
            && grant.lab_phones.iter().any(|entry| {
                *entry == device.id
                    || entry
                        .strip_prefix("tag:")
                        .is_some_and(|tag| lab.tags.iter().any(|known| known == tag))
            })
    }

    /// Whether `device` carries the tags the row of `mac` asks for, from its Mac or from the hub.
    /// A lab phone's enrolled tags do not count.
    pub(super) fn allows_tags(
        &self,
        mac: Option<&str>,
        device: &tether_hub_link::DeviceSummary,
    ) -> bool {
        mac.and_then(|id| self.0.as_ref()?.get(id))
            .is_none_or(|grant| grant.tags.iter().all(|tag| device.tags.contains(tag)))
    }

    /// Whether nothing here keeps a booking from having `mac` install a system.
    pub(super) fn downloads(&self, mac: Option<&str>) -> bool {
        mac.and_then(|id| self.0.as_ref()?.get(id))
            .is_none_or(|grant| grant.downloads)
    }

    /// Whether the row of `mac` lends only devices with certain tags.
    pub(super) fn wants_tags(&self, mac: Option<&str>) -> bool {
        mac.and_then(|id| self.0.as_ref()?.get(id))
            .is_some_and(|grant| !grant.tags.is_empty())
    }

    /// How many devices `token` may hold and wait for at once, over all Macs: the smallest
    /// `max_held` any of its entries gives. None is no limit.
    pub(super) fn max_held(&self, token: &str) -> Option<usize> {
        self.0
            .as_ref()?
            .values()
            .flat_map(|grant| &grant.tokens)
            .filter_map(|entry| match entry {
                Token::Limited(limited) if limited.id == token => Some(limited.max_held),
                _ => None,
            })
            .min()
    }

    pub(super) fn max_lease_seconds(&self, mac: Option<&str>) -> Option<NonZeroU32> {
        self.0.as_ref()?.get(mac?)?.max_lease_seconds
    }

    /// What the pool of Mac `mac` lets a lease channel do, or None for whatever the Mac offers:
    /// without a pools file, or in a row without `allow`. A Mac the file does not name gets nothing.
    pub(super) fn lease_allow(
        &self,
        mac: Option<&str>,
    ) -> Option<&[tether_hub_link::lease::Feature]> {
        let grants = self.0.as_ref()?;
        match mac.and_then(|id| grants.get(id)) {
            Some(grant) => grant.allow.as_deref(),
            None => Some(&[]),
        }
    }

    /// The only ports the pool of Mac `mac` lets port rules name, or None for any.
    pub(super) fn lease_ports(&self, mac: Option<&str>) -> Option<&PortList> {
        let grant = self.0.as_ref()?.get(mac?)?;
        grant.limits.as_ref()?.ports.as_ref()
    }

    /// Whether the pool of Mac `mac` lets a holder save its device as a version that every token
    /// of the pool can book. Unlike the features of a lease channel, only a row whose `allow`
    /// names `baselines` does.
    pub(super) fn saves_baselines(&self, mac: Option<&str>) -> bool {
        let grant = mac.and_then(|id| self.0.as_ref()?.get(id));
        grant
            .and_then(|grant| grant.allow.as_ref())
            .is_some_and(|allow| allow.contains(&tether_hub_link::lease::Feature::Baselines))
    }

    /// The mode of the grant that names both `mac` and `token`. None without a file.
    pub(super) fn mode_for(&self, mac: Option<&str>, token: &str) -> Option<Mode> {
        let grant = self.0.as_ref()?.get(mac?)?;
        let named = grant.tokens.iter().any(|entry| entry.id() == token);
        named.then_some(grant.mode)
    }

    pub(super) fn allows(&self, mac: Option<&str>, token: &str, mode: Mode) -> bool {
        let Some(grants) = &self.0 else { return true };
        mac.and_then(|id| grants.get(id)).is_some_and(|grant| {
            grant.mode == mode && grant.tokens.iter().any(|entry| entry.id() == token)
        })
    }
}

fn valid(id: &str) -> bool {
    id.len() == 22
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// A Mac's token ID, or the id of a Mac that belongs to nobody.
fn valid_mac(id: &str) -> bool {
    valid(id) || crate::store::slug(id).as_deref() == Some(id)
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid device-pools.json. Check Mac IDs, modes, device token IDs, max_held from 1 to 512, profiles, optional positive lease limits, allow lists, port limits and tags. Names have 1 to 32 letters, digits, dots, hyphens or underscores, and list Macs that have a row.",
    )
}

#[test]
fn absent_policy_preserves_access_but_empty_and_malformed_never_open_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("device-pools.json");
    let load = || Pools::load(dir.path(), false);
    assert!(Pools::load(dir.path(), true).is_err());
    assert!(load().unwrap().allows(None, "legacy", Mode::Shared));
    std::fs::write(&file, "[]").unwrap();
    assert!(!load().unwrap().allows(None, "legacy", Mode::Shared));
    let row = r#"{"mac":"0123456789012345678901","tokens":["abcdefghijabcdefghij_-"],"mode":"single_use"}"#;
    for bad in [
        "null".into(),
        format!("[{row},{row}]"),
        format!("[{}]", row.replace("single_use", "any")),
        format!("[{}]", row.replace("abcdefghij", " ")),
        format!("[{}]", row.replace("tokens", "token")),
        " ".repeat(65536) + "[]",
    ] {
        std::fs::write(&file, bad).unwrap();
        assert!(load().is_err());
    }
    std::fs::write(&file, format!("[{row}]")).unwrap();
    let pools = load().unwrap();
    let mac = Some("0123456789012345678901");
    let id = "abcdefghijabcdefghij_-";
    assert!(pools.allows(mac, id, Mode::SingleUse));
    assert!(!pools.allows(mac, id, Mode::AgentsOnly));
    assert!(!pools.allows(mac, id, Mode::Shared));
    assert!(!pools.allows(None, id, Mode::SingleUse));
    assert!(!pools.allows(mac, "other", Mode::SingleUse));
}

#[test]
fn a_name_groups_macs_that_have_a_row_and_grants_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (first, second) = ("0123456789012345678901", "0123456789012345678902");
    let token = "abcdefghijabcdefghij_-";
    let rows = serde_json::json!([
        {"mac": first, "mode": "shared", "tokens": [token]},
        {"mac": second, "mode": "shared", "tokens": []},
    ]);
    let load = |text: String| {
        std::fs::write(dir.path().join("device-pools.json"), text).unwrap();
        Pools::load(dir.path(), true)
    };
    let named = |names: &str| load(format!(r#"{{"pools":{rows},"names":{names}}}"#));
    let pools = named(&format!(
        r#"{{"nightly":["{first}"],"mobile":["{first}","{second}"]}}"#
    ))
    .unwrap();
    assert_eq!(pools.names_of(Some(first)), ["mobile", "nightly"]);
    assert_eq!(pools.names_of(Some(second)), ["mobile"]);
    assert!(pools.names_of(None).is_empty());
    assert!(pools.allows(Some(first), token, Mode::Shared));
    assert!(!pools.allows(Some(second), token, Mode::Shared));
    // The rows alone, as before, and rows in the new form without a name.
    for text in [rows.to_string(), format!(r#"{{"pools":{rows}}}"#)] {
        let pools = load(text).unwrap();
        assert!(pools.names_of(Some(first)).is_empty());
        assert!(pools.allows(Some(first), token, Mode::Shared));
    }
    let long = "n".repeat(33);
    for bad in [
        format!(r#"{{"{long}":["{first}"]}}"#),
        format!(r#"{{"":["{first}"]}}"#),
        format!(r#"{{"no name":["{first}"]}}"#),
        format!(r#"{{"a":["{first}","{first}"]}}"#),
        format!(r#"{{"a":["{first}"],"a":["{second}"]}}"#),
        r#"{"a":["0123456789012345678903"]}"#.to_owned(),
        r#"{"a":[]}"#.to_owned(),
        r#"{"a":"0123456789012345678901"}"#.to_owned(),
    ] {
        assert!(named(&bad).is_err(), "{bad}");
    }
    assert!(load(format!(r#"{{"names":{{}},"rows":{rows}}}"#)).is_err());
}

#[test]
fn a_token_entry_may_carry_a_limit_and_the_smallest_one_counts() {
    let dir = tempfile::tempdir().unwrap();
    let token = "abcdefghijabcdefghij_-";
    let load = |first: serde_json::Value, second: serde_json::Value| {
        let rows = serde_json::json!([
            {"mac": "0123456789012345678901", "mode": "shared", "tokens": [first]},
            {"mac": "0123456789012345678902", "mode": "shared", "tokens": [second]},
        ]);
        std::fs::write(dir.path().join("device-pools.json"), rows.to_string()).unwrap();
        Pools::load(dir.path(), true)
    };
    let limited = |n: serde_json::Value| serde_json::json!({"id": token, "max_held": n});
    let plain = serde_json::json!(token);
    assert_eq!(
        load(plain.clone(), plain.clone()).unwrap().max_held(token),
        None
    );
    let pools = load(limited(512.into()), limited(2.into())).unwrap();
    assert_eq!(pools.max_held(token), Some(2));
    assert_eq!(pools.max_held("other"), None);
    assert!(pools.allows(Some("0123456789012345678901"), token, Mode::Shared));
    assert_eq!(
        load(limited(1.into()), plain.clone())
            .unwrap()
            .max_held(token),
        Some(1)
    );
    for bad in [
        serde_json::json!(0),
        serde_json::json!(513),
        serde_json::json!(-1),
        serde_json::json!("2"),
        serde_json::json!(null),
    ] {
        assert!(load(limited(bad), plain.clone()).is_err());
    }
    assert!(load(serde_json::json!({"id": token}), plain.clone()).is_err());
    assert!(
        load(
            serde_json::json!({"id": token, "max_held": 1, "x": 1}),
            plain
        )
        .is_err()
    );
}

#[test]
fn a_mac_the_pools_do_not_name_gets_no_lease_channel() {
    use tether_hub_link::lease::Feature;
    let dir = tempfile::tempdir().unwrap();
    let named = Some("0123456789012345678901");
    let other = Some("other67890123456789012");
    assert_eq!(
        Pools::load(dir.path(), false).unwrap().lease_allow(named),
        None
    );
    let load = |rows: &str| {
        std::fs::write(dir.path().join("device-pools.json"), rows).unwrap();
        Pools::load(dir.path(), true).unwrap()
    };
    let row = |extra: &str| {
        load(&format!(
            r#"[{{"mac":"0123456789012345678901","tokens":[],"mode":"shared"{extra}}}]"#
        ))
    };
    assert_eq!(row("").lease_allow(named), None);
    assert_eq!(row(r#","allow":[]"#).lease_allow(named), Some(&[][..]));
    let files = row(r#","allow":["files"]"#);
    assert_eq!(files.lease_allow(named), Some(&[Feature::Files][..]));
    for pools in [files, row(""), load("[]")] {
        for mac in [other, None] {
            assert_eq!(pools.lease_allow(mac), Some(&[][..]), "{mac:?}");
        }
    }
}

#[test]
fn a_port_limit_names_ports_of_one_mac_and_a_wrong_one_loads_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let named = Some("0123456789012345678901");
    let load = |extra: &str| {
        let row =
            format!(r#"[{{"mac":"0123456789012345678901","tokens":[],"mode":"shared"{extra}}}]"#);
        std::fs::write(dir.path().join("device-pools.json"), row).unwrap();
        Pools::load(dir.path(), true)
    };
    for extra in ["", r#","limits":{}"#] {
        assert_eq!(load(extra).unwrap().lease_ports(named), None, "{extra}");
    }
    let limited = load(r#","limits":{"ports":[8081,"3000-3999"]}"#).unwrap();
    assert_eq!(
        limited.lease_ports(named),
        Some(&PortList::parse("8081,3000-3999").unwrap())
    );
    assert_eq!(limited.lease_ports(Some("other67890123456789012")), None);
    let none = load(r#","limits":{"ports":[]}"#).unwrap();
    assert!(!none.lease_ports(named).unwrap().contains(8081));
    for bad in [
        r#","limits":null"#,
        r#","limits":{"ports":null}"#,
        r#","limits":{"ports":[80]}"#,
        r#","limits":{"ports":"8081"}"#,
        r#","limits":{"port":[8081]}"#,
    ] {
        assert!(load(bad).is_err(), "{bad}");
    }
}

#[test]
fn saving_a_held_device_needs_a_pool_that_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let named = Some("0123456789012345678901");
    let load = |rows: &str| {
        std::fs::write(dir.path().join("device-pools.json"), rows).unwrap();
        Pools::load(dir.path(), true).unwrap()
    };
    let row = |extra: &str| {
        load(&format!(
            r#"[{{"mac":"0123456789012345678901","tokens":[],"mode":"single_use"{extra}}}]"#
        ))
    };
    // No file, no row and no list are no permission, though they are one for a lease channel.
    let none = Pools::load(tempfile::tempdir().unwrap().path(), false).unwrap();
    assert!(!none.saves_baselines(named));
    for pools in [row(""), row(r#","allow":["files"]"#), load("[]")] {
        assert!(!pools.saves_baselines(named));
    }
    let pools = row(r#","allow":["files","baselines"]"#);
    assert!(pools.saves_baselines(named));
    assert!(!pools.saves_baselines(None));
    assert!(!pools.saves_baselines(Some("other67890123456789012")));
}

#[test]
fn lab_phones_are_named_by_alias_or_tag_and_only_for_agents_only_macs() {
    let dir = tempfile::tempdir().unwrap();
    let mac = "0123456789012345678901";
    let token = "abcdefghijabcdefghij_-";
    let load = |mode: &str, phones: serde_json::Value| {
        let data = serde_json::json!([{"mac": mac, "mode": mode, "tokens": [token], "lab_phones": phones}]);
        std::fs::write(dir.path().join("device-pools.json"), data.to_string()).unwrap();
        Pools::load(dir.path(), true)
    };
    for bad in [
        serde_json::json!(["00000000-0000-0000-0000-00000000A001"]),
        serde_json::json!(["tag:Not a tag"]),
        serde_json::json!(["lab-ios-XYZ"]),
        serde_json::json!("lab-ios-0123abcd"),
    ] {
        assert!(load("agents_only", bad).is_err());
    }
    assert!(load("shared", serde_json::json!(["lab-ios-0123abcd"])).is_err());
    assert!(load("single_use", serde_json::json!(["tag:ci"])).is_err());
    let pools = load(
        "agents_only",
        serde_json::json!(["lab-ios-0123abcd", "tag:ci"]),
    )
    .unwrap();
    let phone = |id: &str, tags: &[&str]| tether_hub_link::DeviceSummary {
        id: id.into(),
        name: id.into(),
        kind: "physical".into(),
        platform: "iOS".into(),
        os_version: None,
        service_tier: None,
        worker_image: None,
        capabilities: Default::default(),
        state: "booted".into(),
        session: None,
        start: None,
        model: None,
        unavailable_reason: None,
        lab: Some(tether_hub_link::lab::LabSummary {
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            state: "ready".into(),
            reason: None,
            form: None,
        }),
        tags: Vec::new(),
        traits: Default::default(),
    };
    assert!(pools.allows_lab(Some(mac), token, &phone("lab-ios-0123abcd", &[])));
    assert!(pools.allows_lab(Some(mac), token, &phone("lab-ios-ffffffff", &["ci"])));
    assert!(!pools.allows_lab(Some(mac), token, &phone("lab-ios-ffffffff", &["other"])));
    assert!(!pools.allows_lab(Some(mac), "other", &phone("lab-ios-0123abcd", &[])));
    assert!(!pools.allows_lab(None, token, &phone("lab-ios-0123abcd", &[])));
    let mut virtual_row = phone("lab-ios-0123abcd", &["ci"]);
    virtual_row.lab = None;
    assert!(!pools.allows_lab(Some(mac), token, &virtual_row));
    // No file: no real device for anyone, although virtual access stays open.
    std::fs::remove_file(dir.path().join("device-pools.json")).unwrap();
    let none = Pools::load(dir.path(), false).unwrap();
    assert!(!none.configured());
    assert!(!none.allows_lab(Some(mac), token, &phone("lab-ios-0123abcd", &["ci"])));
}

#[test]
fn only_omission_permits_unlimited_leases() {
    let dir = tempfile::tempdir().unwrap();
    let mac = "0123456789012345678901";
    let load = |extra: &str| {
        let data = format!(r#"[{{"mac":"{mac}","tokens":[],"mode":"shared"{extra}}}]"#);
        std::fs::write(dir.path().join("device-pools.json"), data).unwrap();
        Pools::load(dir.path(), true)
    };
    assert_eq!(load("").unwrap().max_lease_seconds(Some(mac)), None);
    for value in ["0", "-1", "1.5", "null", "false", "4294967296", r#""1""#] {
        assert!(load(&format!(r#","max_lease_seconds":{value}"#)).is_err());
    }
    let pools = load(r#","max_lease_seconds":3600"#).unwrap();
    assert_eq!(pools.max_lease_seconds(Some(mac)), NonZeroU32::new(3600));
    assert_eq!(pools.max_lease_seconds(None), None);
}

#[test]
fn invalid_or_ambiguous_profiles_never_load() {
    let dir = tempfile::tempdir().unwrap();
    let entry = serde_json::json!({"session_id":"a".repeat(43),"model":"Test","os_version":"1","traits":"abi=arm64"});
    let load = |profiles: serde_json::Value| {
        let file = serde_json::json!([{"mac":"a".repeat(22),"tokens":[],"mode":"shared","profiles":profiles}]);
        std::fs::write(dir.path().join("device-pools.json"), file.to_string()).unwrap();
        Pools::load(dir.path(), true)
    };
    assert!(load(serde_json::json!([entry])).is_ok());
    assert!(load(serde_json::json!([entry, entry])).is_err());
    for bad in [
        "isolation=host",
        "isolation=single_use",
        "isolation=vm",
        "retention=kept",
        "device_location=eu",
        "egress=system_proxy",
        "modelKey=Pixel 9",
        "abi=x,abi=y",
        "admin=yes",
        "adb=1",
        "network=a/b",
    ] {
        let mut changed = entry.clone();
        changed["traits"] = bad.into();
        assert!(load(serde_json::json!([changed])).is_err());
    }
}

#[test]
fn location_is_optional_and_has_one_value_per_worker() {
    use tether_hub_link::device_filter::DeviceLocation;
    let mac = "0123456789012345678901";
    let load = |extra: &str| {
        let data = format!(r#"[{{"mac":"{mac}","tokens":[],"mode":"shared"{extra}}}]"#);
        Pools::parse(data.as_bytes())
    };
    assert_eq!(load("").unwrap().device_location(Some(mac)), None);
    for (word, expected) in [("eu", DeviceLocation::Eu), ("us", DeviceLocation::Us)] {
        let pools = load(&format!(r#","device_location":"{word}""#)).unwrap();
        assert_eq!(pools.device_location(Some(mac)), Some(expected));
        assert_eq!(pools.device_location(None), None);
    }
    for value in [
        "null",
        "2",
        r#"{"eu":null}"#,
        r#""EU""#,
        r#""any""#,
        r#""eu","device_location":"us""#,
    ] {
        assert!(
            load(&format!(r#","device_location":{value}"#)).is_err(),
            "{value}"
        );
    }
}

#[test]
fn a_pools_tags_are_bounded_names() {
    let dir = tempfile::tempdir().unwrap();
    let load = |tags: serde_json::Value| {
        let data = serde_json::json!([{"mac": "0123456789012345678901", "mode": "shared",
            "tokens": ["abcdefghijabcdefghij_-"], "tags": tags}]);
        std::fs::write(dir.path().join("device-pools.json"), data.to_string()).unwrap();
        Pools::load(dir.path(), true)
    };
    let many = |count: usize| (0..count).map(|i| format!("t{i}")).collect::<Vec<_>>();
    assert!(load(serde_json::json!(["ci", "gpu.m4"])).is_ok());
    assert!(load(serde_json::json!(many(16))).is_ok());
    for bad in [
        serde_json::json!(["Not a tag"]),
        serde_json::json!([""]),
        serde_json::json!("ci"),
        serde_json::json!(many(17)),
    ] {
        assert!(load(bad).is_err());
    }
}

#[test]
fn only_a_row_that_says_so_keeps_bookings_from_installing_a_system() {
    let dir = tempfile::tempdir().unwrap();
    let mac = "0123456789012345678901";
    let load = |row: serde_json::Value| {
        let text = serde_json::json!([row]).to_string();
        std::fs::write(dir.path().join("device-pools.json"), text).unwrap();
        Pools::load(dir.path(), false)
    };
    let row = serde_json::json!({"mac": mac, "mode": "single_use", "tokens": []});
    assert!(load(row.clone()).unwrap().downloads(Some(mac)));
    let with = |value: serde_json::Value| {
        let mut row = row.clone();
        row["downloads"] = value;
        load(row)
    };
    let closed = with(false.into()).unwrap();
    assert!(!closed.downloads(Some(mac)));
    // The Mac that installs often has no row: its own setting speaks for it.
    assert!(closed.downloads(Some("0123456789012345678902")) && closed.downloads(None));
    assert!(with(true.into()).unwrap().downloads(Some(mac)));
    assert!(with("no".into()).is_err());
}
