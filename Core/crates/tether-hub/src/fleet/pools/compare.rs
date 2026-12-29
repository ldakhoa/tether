//! What other pool rules would change, in names, before anybody saves them: for each Mac, which
//! tokens get to its devices or lose them, and what that means for the people who use the Mac
//! from the fleet page.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Value, json};

use super::super::{Shared, lock, now};
use super::{Grant, Mode, Pools, Token};
use crate::accounts::administrator::Listed;
use crate::store::{Fleet, HostRecord};

/// The most entries of one list in an answer; a count says how many there are.
const NAMED: usize = 100;

/// What a change of the rules does.
pub(crate) struct Comparison {
    /// One entry for each Mac something changes for.
    pub changes: Vec<Value>,
    /// Each thing somebody has now and would not have any more, in a sentence.
    pub losses: Vec<String>,
}

/// The Macs and the device tokens of the fleet as the rules name them.
struct Known {
    macs: Vec<Mac>,
    /// The device tokens that work now, by id.
    tokens: BTreeMap<String, Listed>,
}

struct Mac {
    /// The id of its token, which is what a row names. None when that token works no more.
    id: Option<String>,
    host: String,
    name: String,
    /// How the Mac runs, or None for one the hub has not seen lately.
    mode: Option<Mode>,
}

impl Mode {
    pub(in crate::fleet) fn word(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::AgentsOnly => "agents_only",
            Self::SingleUse => "single_use",
        }
    }
}

impl Known {
    fn token(&self, id: &str) -> Value {
        match self.tokens.get(id) {
            Some(token) => json!({
                "id": id, "name": token.label, "person": token.person_name,
            }),
            None => json!({"id": id, "name": null, "person": null}),
        }
    }

    /// `ci of Ada`, for a sentence.
    fn called(&self, id: &str) -> String {
        match self.tokens.get(id) {
            Some(token) => format!("{} of {}", token.label, token.person_name),
            None => id.to_owned(),
        }
    }

    fn list<'a>(&self, ids: impl Iterator<Item = &'a String>) -> Vec<Value> {
        ids.take(NAMED).map(|id| self.token(id)).collect()
    }

    /// The tokens that get to devices of `mac` by `rules`.
    fn reached(&self, rules: &Pools, mac: &Mac) -> BTreeSet<String> {
        let row = rules.row(mac.id.as_deref());
        // A Mac nobody has seen lately is taken to run the way its row says.
        let Some(mode) = mac.mode.or(row.map(|row| row.mode)) else {
            return if rules.configured() {
                BTreeSet::new()
            } else {
                self.tokens.keys().cloned().collect()
            };
        };
        (self.tokens.keys())
            .filter(|token| rules.allows(mac.id.as_deref(), token, mode))
            .cloned()
            .collect()
    }
}

impl Pools {
    fn row(&self, mac: Option<&str>) -> Option<&Grant> {
        self.0.as_ref()?.get(mac?)
    }
}

/// The highest number of devices each token of a row may hold, where the row says one.
fn most_held(row: Option<&Grant>) -> HashMap<&str, usize> {
    (row.into_iter().flat_map(|row| &row.tokens))
        .filter_map(|token| match token {
            Token::Limited(limited) => Some((limited.id.as_str(), limited.max_held)),
            Token::Id(_) => None,
        })
        .collect()
}

/// The parts of the row of a Mac that are different, besides its tokens and mode. The names are
/// the ones in the file.
fn settings_changed(old: Option<&Grant>, new: Option<&Grant>) -> Vec<&'static str> {
    macro_rules! differs {
        ($($field:ident),+) => {
            [$((stringify!($field), match (old, new) {
                (Some(old), Some(new)) => old.$field != new.$field,
                _ => false,
            })),+]
        };
    }
    let mut changed: Vec<&'static str> = differs!(
        device_location,
        max_lease_seconds,
        profiles,
        allow,
        limits,
        lab_phones,
        tags,
        downloads
    )
    .into_iter()
    .filter_map(|(name, differs)| differs.then_some(name))
    .collect();
    if old.is_some() && new.is_some() && most_held(old) != most_held(new) {
        changed.push("max_held");
    }
    changed
}

impl Shared {
    fn known(&self) -> Known {
        let fleet = self.fleet();
        let hosts = lock(&self.hosts);
        let mut away = lock(&self.away);
        let macs = (fleet.hosts.iter())
            .map(|record| Mac {
                id: mac_id(&fleet, record).map(str::to_owned),
                host: record.id.clone(),
                name: record.name.clone(),
                mode: (hosts.get(&record.id))
                    .map(super::super::LiveHost::pool_mode)
                    .or_else(|| away.mode(&record.id, &record.token_hash)),
            })
            .collect();
        let tokens = (fleet.team.listed_tokens().into_iter())
            .filter(|token| token.kind == "devices")
            .filter(|token| token.expires.is_none_or(|until| until > now()))
            .map(|token| (token.id.clone(), token))
            .collect();
        Known { macs, tokens }
    }

    /// The Macs and device tokens a row can name, each with its name, and what of the rules in
    /// force has no effect the way things are.
    pub(crate) fn pool_choices(&self) -> Value {
        let known = self.known();
        let macs: Vec<Value> = (known.macs.iter())
            .map(|mac| {
                json!({
                    "id": mac.id, "host": mac.host, "name": mac.name,
                    "mode": mac.mode.map(Mode::word),
                })
            })
            .collect();
        let tokens: Vec<Value> = known.tokens.keys().map(|id| known.token(id)).collect();
        json!({
            "macs": macs, "tokens": tokens, "problems": problems(&known, &self.pools()),
        })
    }

    /// What of `wanted` would have no effect the way things are.
    pub(crate) fn pool_problems(&self, wanted: &Rules) -> Vec<String> {
        problems(&self.known(), &wanted.0)
    }

    /// What it would change for whom to go by `wanted` from now on.
    pub(crate) fn compare_pools(&self, wanted: &Rules) -> Comparison {
        compare(&self.known(), &self.pools(), &wanted.0)
    }
}

/// Rules somebody wants, read and checked like the file.
pub(crate) struct Rules(Pools);

impl Rules {
    /// Reads `content` as the hub would read it from the file.
    pub(crate) fn read(content: &[u8]) -> Result<Self, String> {
        (Pools::parse(content).map(Self)).map_err(|error| error.to_string())
    }
}

fn mac_id<'a>(fleet: &'a Fleet, record: &HostRecord) -> Option<&'a str> {
    (fleet.pool_macs())
        .find(|(hash, _)| *hash == record.token_hash)
        .map(|(_, id)| id)
}

fn problems(known: &Known, rules: &Pools) -> Vec<String> {
    let mut found = Vec::new();
    let mut rows: Vec<&Grant> = rules.0.iter().flat_map(HashMap::values).collect();
    rows.sort_unstable_by(|one, other| one.mac.cmp(&other.mac));
    for row in rows {
        let Some(mac) = (known.macs.iter()).find(|mac| mac.id.as_ref() == Some(&row.mac)) else {
            found.push(format!(
                "The row for {} names no Mac of the fleet, so it lends nothing.",
                row.mac
            ));
            continue;
        };
        if let Some(mode) = mac.mode.filter(|mode| *mode != row.mode) {
            found.push(format!(
                "{} runs as {}, and its row says {}. No token gets its devices until both say the same.",
                mac.name,
                mode.word(),
                row.mode.word()
            ));
        }
        for token in &row.tokens {
            if !known.tokens.contains_key(token.id()) {
                found.push(format!(
                    "The row for {} names the token {}, which is no device token that works now.",
                    mac.name,
                    token.id()
                ));
            }
        }
    }
    found.truncate(NAMED);
    found
}

fn compare(known: &Known, old: &Pools, new: &Pools) -> Comparison {
    let mut changes = Vec::new();
    let mut losses = Vec::new();
    for mac in &known.macs {
        let id = mac.id.as_deref();
        let (was, will) = (known.reached(old, mac), known.reached(new, mac));
        let (old_row, new_row) = (old.row(id), new.row(id));
        let settings = settings_changed(old_row, new_row);
        let modes = (old_row.map(|row| row.mode), new_row.map(|row| row.mode));
        let names = old.names_of(id) != new.names_of(id);
        if was == will && settings.is_empty() && modes.0 == modes.1 && !names {
            continue;
        }
        let gained: Vec<&String> = will.difference(&was).collect();
        let lost: Vec<&String> = was.difference(&will).collect();
        for token in &lost {
            losses.push(format!("{} loses {}", known.called(token), mac.name));
        }
        // Somebody who had the Mac to themself planned with that.
        let alone = (old.configured() && was.len() == 1 && !gained.is_empty())
            .then(|| was.iter().next())
            .flatten()
            .filter(|token| will.contains(*token));
        if let Some(token) = alone {
            losses.push(format!(
                "{} no longer has {} alone",
                known.called(token),
                mac.name
            ));
        }
        if let (Some(old), Some(new)) = (old_row, new_row) {
            // Both choose the devices a token reaches, so fewer may be left without any token
            // leaving the row.
            if new.tags.iter().any(|tag| !old.tags.contains(tag)) {
                losses.push(format!("{} lends only devices with more tags", mac.name));
            }
            if (old.lab_phones.iter()).any(|phone| !new.lab_phones.contains(phone)) {
                losses.push(format!("{} lends fewer lab phones", mac.name));
            }
        }
        let people = people(mac, &was, &will);
        if let Some((sentence, true)) = &people {
            losses.push(format!("{}: {sentence}", mac.name));
        }
        changes.push(json!({
            "mac": mac.id, "host": mac.host, "name": mac.name,
            "gained": known.list(gained.iter().copied()), "gained_count": gained.len(),
            "lost": known.list(lost.iter().copied()), "lost_count": lost.len(),
            "alone_before": alone.map(|token| known.token(token)),
            "mode": {
                "from": modes.0.map(Mode::word), "to": modes.1.map(Mode::word),
                "now": mac.mode.map(Mode::word),
            },
            "settings": settings, "names_changed": names,
            "people": people.map(|(sentence, _)| sentence),
        }));
    }
    Comparison { changes, losses }
}

/// What the change means for the people who use the Mac from the fleet page, and whether they
/// lose something by it.
fn people(
    mac: &Mac,
    was: &BTreeSet<String>,
    will: &BTreeSet<String>,
) -> Option<(&'static str, bool)> {
    match mac.mode {
        // People never reach such a Mac from the page. What is at stake is that it stands idle.
        Some(Mode::AgentsOnly | Mode::SingleUse) if !was.is_empty() && will.is_empty() => Some((
            "Nobody can use this Mac any more: people do not get its devices from the fleet page, and no token would.",
            false,
        )),
        Some(Mode::Shared) if was.is_empty() && !will.is_empty() => Some((
            "People had the devices of this Mac to themselves. They would share them with programs, which can hold a device while somebody wants it.",
            true,
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: &str = "0123456789012345678901";
    const CI: &str = "abcdefghijabcdefghij_-";
    const ADA: &str = "abcdefghijabcdefghij_a";

    fn known(mode: Option<Mode>) -> Known {
        let token = |id: &str, label: &str, person: &str| {
            let listed = Listed {
                id: id.to_owned(),
                label: label.to_owned(),
                kind: "devices",
                person: person.to_lowercase(),
                person_name: person.to_owned(),
                created: None,
                expires: None,
                host: None,
            };
            (id.to_owned(), listed)
        };
        Known {
            macs: vec![Mac {
                id: Some(MAC.to_owned()),
                host: "studio".to_owned(),
                name: "Studio".to_owned(),
                mode,
            }],
            tokens: BTreeMap::from([token(CI, "ci", "Bo"), token(ADA, "laptop", "Ada")]),
        }
    }

    fn rules(tokens: &[&str], mode: &str, more: Value) -> Pools {
        let mut row = json!({"mac": MAC, "mode": mode, "tokens": tokens});
        for (name, value) in more.as_object().unwrap() {
            row[name] = value.clone();
        }
        Pools::parse(json!([row]).to_string().as_bytes()).unwrap()
    }

    #[test]
    fn whoever_loses_a_mac_or_gets_one_is_named() {
        let known = known(Some(Mode::AgentsOnly));
        let old = rules(&[CI], "agents_only", json!({}));
        let new = rules(&[ADA], "agents_only", json!({}));
        let found = compare(&known, &old, &new);
        let change = &found.changes[0];
        assert_eq!(change["gained"][0]["name"], "laptop");
        assert_eq!(change["gained"][0]["person"], "Ada");
        assert_eq!(change["lost"][0]["name"], "ci");
        assert_eq!(
            change["alone_before"],
            Value::Null,
            "it does not keep the Mac"
        );
        assert_eq!(found.losses, ["ci of Bo loses Studio"]);
        assert!(compare(&known, &old, &old).changes.is_empty());
    }

    #[test]
    fn a_mac_somebody_had_alone_is_a_loss_when_others_come() {
        let known = known(Some(Mode::SingleUse));
        let old = rules(&[CI], "single_use", json!({}));
        let new = rules(&[CI, ADA], "single_use", json!({}));
        let found = compare(&known, &old, &new);
        assert_eq!(found.changes[0]["alone_before"]["name"], "ci");
        assert_eq!(found.losses, ["ci of Bo no longer has Studio alone"]);
    }

    #[test]
    fn the_first_rules_take_from_everybody_they_do_not_name() {
        let known = known(Some(Mode::Shared));
        let none = Pools(None, Default::default());
        let found = compare(&known, &none, &rules(&[CI], "shared", json!({})));
        assert_eq!(found.losses, ["laptop of Ada loses Studio"]);
        let closed = Pools::parse(b"[]").unwrap();
        assert_eq!(compare(&known, &none, &closed).losses.len(), 2);
    }

    #[test]
    fn a_mode_the_mac_does_not_run_in_lends_nothing() {
        let known = known(Some(Mode::Shared));
        let old = rules(&[CI], "shared", json!({}));
        let new = rules(&[CI], "single_use", json!({}));
        let found = compare(&known, &old, &new);
        assert_eq!(found.losses, ["ci of Bo loses Studio"]);
        assert_eq!(
            found.changes[0]["mode"],
            json!({"from": "shared", "to": "single_use", "now": "shared"})
        );
        assert!(problems(&known, &new)[0].starts_with("Studio runs as shared"));
        // The same change on a Mac nobody has seen is taken at its word.
        assert!(compare(&self::known(None), &old, &new).losses.is_empty());
    }

    #[test]
    fn people_hear_that_programs_come_and_that_a_mac_stands_idle() {
        let shared = known(Some(Mode::Shared));
        let empty = rules(&[], "shared", json!({}));
        let found = compare(&shared, &empty, &rules(&[CI], "shared", json!({})));
        assert!(found.changes[0]["people"].is_string());
        assert_eq!(found.losses.len(), 1);
        let agents = known(Some(Mode::AgentsOnly));
        let old = rules(&[CI], "agents_only", json!({}));
        let found = compare(&agents, &old, &rules(&[], "agents_only", json!({})));
        assert!(found.changes[0]["people"].is_string());
    }

    #[test]
    fn narrower_devices_ask_too_and_other_settings_are_only_named() {
        let known = known(Some(Mode::AgentsOnly));
        let old = rules(&[CI], "agents_only", json!({"lab_phones": ["tag:ci"]}));
        let new = rules(
            &[CI],
            "agents_only",
            json!({"tags": ["smoke"], "max_lease_seconds": 600}),
        );
        let found = compare(&known, &old, &new);
        assert_eq!(
            found.changes[0]["settings"],
            json!(["max_lease_seconds", "lab_phones", "tags"])
        );
        assert_eq!(found.losses.len(), 2);
    }

    #[test]
    fn a_row_for_nobody_is_a_problem() {
        let known = known(Some(Mode::Shared));
        let row = json!([
            {"mac": MAC, "mode": "shared", "tokens": ["xxxxxxxxxxxxxxxxxxxxxx"]},
            {"mac": "yyyyyyyyyyyyyyyyyyyyyy", "mode": "shared", "tokens": []},
        ]);
        let found = problems(&known, &Pools::parse(row.to_string().as_bytes()).unwrap());
        assert_eq!(found.len(), 2, "{found:?}");
    }
}
