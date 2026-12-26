//! The ports of a held device that port rules may name, when the Mac's owner or the Mac's pool
//! narrows them. A list only narrows: what Tether refuses whatever any list says stays refused.

use std::fmt;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::MIN_DEVICE_PORT;

/// The most entries a list has.
pub const MAX_PORT_ENTRIES: usize = 32;

/// What a wrong list is told.
pub const PORT_LIST_FORM: &str = "A list of ports has at most 32 entries, each a port from 1024 to 65535 or a range such as 3000-3999.";

/// The allowed ports, as the ranges the list was written with. An empty list allows none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PortList(Vec<(u16, u16)>);

impl PortList {
    /// Numbers and ranges separated by commas, as an option takes them: `8081,3000-3999`.
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        Self::of(text.split(',').map(str::trim))
    }

    fn of<'a>(entries: impl Iterator<Item = &'a str>) -> Result<Self, &'static str> {
        let mut ranges = Vec::new();
        for entry in entries {
            if ranges.len() == MAX_PORT_ENTRIES {
                return Err(PORT_LIST_FORM);
            }
            let (first, last) = entry.split_once('-').unwrap_or((entry, entry));
            let port = |text: &str| {
                text.bytes()
                    .all(|byte| byte.is_ascii_digit())
                    .then(|| text.parse::<u16>().ok())
                    .flatten()
                    .filter(|port| *port >= MIN_DEVICE_PORT)
                    .ok_or(PORT_LIST_FORM)
            };
            let (first, last) = (port(first)?, port(last)?);
            if first > last {
                return Err(PORT_LIST_FORM);
            }
            ranges.push((first, last));
        }
        Ok(Self(ranges))
    }

    /// How many ports the entries name together.
    pub fn count(&self) -> usize {
        let sizes = self.0.iter().map(|(first, last)| last - first);
        sizes.map(|more| usize::from(more) + 1).sum()
    }

    pub fn contains(&self, port: u16) -> bool {
        self.0
            .iter()
            .any(|(first, last)| (*first..=*last).contains(&port))
    }
}

/// `8081, 3000-3999`, or `none`.
impl fmt::Display for PortList {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        if self.0.is_empty() {
            return formatter.write_str("none");
        }
        for (index, (first, last)) in self.0.iter().enumerate() {
            if index > 0 {
                formatter.write_str(", ")?;
            }
            if first == last {
                write!(formatter, "{first}")?;
            } else {
                write!(formatter, "{first}-{last}")?;
            }
        }
        Ok(())
    }
}

/// An entry as a file writes it: a number, or text such as `"3000-3999"`.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Entry {
    Port(u64),
    Range(String),
}

impl Serialize for PortList {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(|(first, last)| {
            if first == last {
                Entry::Port((*first).into())
            } else {
                Entry::Range(format!("{first}-{last}"))
            }
        }))
    }
}

impl<'de> Deserialize<'de> for PortList {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let entries: Vec<String> = Vec::<Entry>::deserialize(deserializer)?
            .into_iter()
            .map(|entry| match entry {
                Entry::Port(port) => port.to_string(),
                Entry::Range(text) => text,
            })
            .collect();
        Self::of(entries.iter().map(String::as_str)).map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_takes_ports_and_ranges_and_nothing_else() {
        let list = PortList::parse("8081, 3000-3999").unwrap();
        for port in [8081, 3000, 3500, 3999] {
            assert!(list.contains(port), "{port}");
        }
        for port in [2999, 4000, 8080, 8082] {
            assert!(!list.contains(port), "{port}");
        }
        assert_eq!(list.to_string(), "8081, 3000-3999");
        assert_eq!((list.count(), PortList::default().count()), (1001, 0));
        let json = serde_json::json!([8081, "3000-3999"]);
        assert_eq!(
            serde_json::from_value::<PortList>(json.clone()).unwrap(),
            list
        );
        assert_eq!(serde_json::to_value(&list).unwrap(), json);
        let none: PortList = serde_json::from_str("[]").unwrap();
        assert!(!none.contains(8081));
        assert_eq!(none.to_string(), "none");

        let full = vec!["8081"; MAX_PORT_ENTRIES].join(",");
        assert!(PortList::parse(&full).is_ok());
        for bad in [
            "",
            "80",
            "1023",
            "65536",
            "+8081",
            "3999-3000",
            "3000-",
            "-3999",
            "1-2-3",
            "all",
            "8081,",
            &format!("{full},8081"),
        ] {
            assert_eq!(PortList::parse(bad), Err(PORT_LIST_FORM), "{bad}");
        }
        for bad in [
            serde_json::json!([80]),
            serde_json::json!([70000]),
            serde_json::json!([-1]),
            serde_json::json!(["web"]),
            serde_json::json!(8081),
            serde_json::json!(null),
        ] {
            assert!(
                serde_json::from_value::<PortList>(bad.clone()).is_err(),
                "{bad}"
            );
        }
    }
}
