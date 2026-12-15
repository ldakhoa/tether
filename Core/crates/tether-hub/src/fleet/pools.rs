//! Operator policy for the device-control API. Bind both ends to account
//! token IDs. A replacement Mac with the same display name gets no grants.
use std::collections::HashMap;
use std::io::{self, Read};
use std::num::NonZeroU32;
use std::path::Path;

#[derive(Clone, Copy, Debug, serde::Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Mode {
    Shared,
    AgentsOnly,
    SingleUse,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    mac: String,
    mode: Mode,
    tokens: Vec<String>,
    #[serde(default, deserialize_with = "limit")]
    max_lease_seconds: Option<NonZeroU32>,
}

// Only omission disables the cap. Never silently turn a null, zero or
// malformed limit into an unlimited lease.
fn limit<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<NonZeroU32>, D::Error> {
    serde::Deserialize::deserialize(d).map(Some)
}

pub(super) struct Pools(Option<HashMap<String, Grant>>);

impl Pools {
    pub(super) fn load(root: &Path, required: bool) -> io::Result<Self> {
        let path = root.join("device-pools.json");
        match path.symlink_metadata() {
            Err(error) if !required && error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self(None));
            }
            Err(error) => return Err(error),
            Ok(meta) if !meta.is_file() => return Err(invalid()),
            Ok(_) => {}
        }
        let mut data = Vec::new();
        std::fs::File::open(path)?
            .take(65537)
            .read_to_end(&mut data)?;
        if data.len() > 65536 {
            return Err(invalid());
        }
        let rows: Vec<Grant> = serde_json::from_slice(&data).map_err(|_| invalid())?;
        let mut grants = HashMap::new();
        for row in rows {
            if !valid(&row.mac)
                || !row.tokens.iter().all(|id| valid(id))
                || grants.insert(row.mac.clone(), row).is_some()
            {
                return Err(invalid());
            }
        }
        Ok(Self(Some(grants)))
    }

    pub(super) fn max_lease_seconds(&self, mac: Option<&str>) -> Option<NonZeroU32> {
        self.0.as_ref()?.get(mac?)?.max_lease_seconds
    }

    pub(super) fn allows(&self, mac: Option<&str>, token: &str, mode: Mode) -> bool {
        let Some(grants) = &self.0 else { return true };
        mac.and_then(|id| grants.get(id))
            .is_some_and(|grant| grant.mode == mode && grant.tokens.iter().any(|id| id == token))
    }
}

fn valid(id: &str) -> bool {
    id.len() == 22
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid device-pools.json. Check Mac IDs, modes, device token IDs and optional positive lease limits.",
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
