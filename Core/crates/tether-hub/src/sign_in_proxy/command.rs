//! `tether-hub sign-in-proxy check|test|link|unlink|list` (the same under `tether hub`).

use std::io::{Read, Write};

use super::config;
use super::token::{self, Expected};
use crate::accounts::Team;
use crate::accounts::sign_in_proxy::{self as accounts, Decision};
use crate::command::Settings;
use crate::fleet::now;

/// What `sign-in-proxy` does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    /// Reads `sign-in-proxy.json` and says what it means.
    Check,
    /// Reads a token on standard input and says whose it is and where it would get in.
    Test,
    /// Links the account with this email to the proxy's identity `subject`.
    Link { email: String, subject: String },
    /// Unlinks every sign-in of the account with this email.
    Unlink { email: String },
    /// The accounts with linked sign-ins, and how many removed people are remembered.
    List,
}

impl Operation {
    pub(crate) fn parse(words: &[&str]) -> Option<Self> {
        Some(match words {
            ["check"] => Self::Check,
            ["test"] => Self::Test,
            ["link", email, subject] => Self::Link {
                email: (*email).to_owned(),
                subject: (*subject).to_owned(),
            },
            ["unlink", email] => Self::Unlink {
                email: (*email).to_owned(),
            },
            ["list"] => Self::List,
            _ => return None,
        })
    }
}

fn written(result: std::io::Result<()>) -> Result<(), String> {
    result.map_err(|error| error.to_string())
}

pub(crate) async fn run(
    operation: &Operation,
    settings: &Settings,
    out: &mut impl Write,
) -> Result<(), String> {
    let state = settings.open_state()?;
    let rules = || {
        config::read(state.path())?.ok_or_else(|| {
            format!(
                "There is no {} in {}. See docs/fleet-proxy.md.",
                config::FILE,
                state.path().display()
            )
        })
    };
    match operation {
        Operation::Check => {
            let rules = rules()?;
            for line in rules.describe() {
                written(writeln!(out, "{line}"))?;
            }
            match rules.keys_url.fetch().await {
                Ok(keys) => written(writeln!(
                    out,
                    "The key address answered with {} usable key{}.",
                    keys.len(),
                    if keys.len() == 1 { "" } else { "s" }
                )),
                Err(why) => Err(format!("The key address did not give usable keys: {why}.")),
            }
        }
        Operation::Test => {
            let rules = rules()?;
            let mut text = String::new();
            std::io::stdin()
                .take(token::MAX_TOKEN as u64 + 2)
                .read_to_string(&mut text)
                .map_err(|_| "Give the token on standard input, as text.".to_owned())?;
            // The token is never printed: it signs someone in until it expires.
            let text = text.trim();
            let text = text
                .strip_prefix("Bearer ")
                .or_else(|| text.strip_prefix("bearer "))
                .unwrap_or(text);
            let refused = |reason: token::Reason| {
                format!("Refused ({}): {}", reason.as_str(), reason.sentence())
            };
            let parsed = token::parse(text).map_err(refused)?;
            let keys = rules
                .keys_url
                .fetch()
                .await
                .map_err(|why| format!("The key address did not give usable keys: {why}."))?;
            parsed.verify(&keys).map_err(refused)?;
            let identity = parsed
                .identity(
                    &Expected {
                        issuer: &rules.issuer,
                        audience: &rules.audience,
                    },
                    now(),
                )
                .map_err(refused)?;
            written(writeln!(
                out,
                "The token is good until {} (seconds since 1970).",
                identity.expires
            ))?;
            written(writeln!(out, "Subject: {}", identity.subject))?;
            written(writeln!(out, "Email: {}", identity.email))?;
            let team = state.load().map_err(|error| error.to_string())?.team;
            let line = match team.decide(&rules, &identity, now()) {
                Decision::Existing(key) => format!(
                    "Signs in to the linked account of {}.",
                    team.email_of(&key).unwrap_or("?")
                ),
                Decision::Link { email } => {
                    format!("Links to the account of {email} on first sign-in.")
                }
                Decision::Invitation(role) => {
                    format!(
                        "Accepts the open invitation, as {}.",
                        accounts::role_name(role)
                    )
                }
                Decision::Rule { number, role } => format!(
                    "Joins the team through rule {}, as {}.",
                    number,
                    accounts::role_name(role)
                ),
                Decision::Refused(reason) => refused(reason),
            };
            written(writeln!(out, "{line}"))
        }
        Operation::Link { email, subject } => {
            let rules = rules()?;
            let linked = accounts::link(&state, email, &rules.issuer, subject)
                .map_err(|error| error.to_string())?;
            written(writeln!(
                out,
                "{}",
                if linked.sign_ins > 0 {
                    "Linked. That person signs in to this account through the proxy now."
                } else {
                    "Already linked."
                }
            ))
        }
        Operation::Unlink { email } => {
            let removed = accounts::unlink(&state, email)
                .map_err(|error| error.to_string())?
                .sign_ins;
            written(writeln!(
                out,
                "Unlinked {removed} sign-in{}.",
                if removed == 1 { "" } else { "s" }
            ))
        }
        Operation::List => {
            let team = state.load().map_err(|error| error.to_string())?.team;
            written(write_list(&team, out))
        }
    }
}

/// What `sign-in-proxy list` prints.
pub(crate) fn write_list(team: &Team, out: &mut impl Write) -> std::io::Result<()> {
    let links = team.sign_in_links();
    if links.is_empty() {
        writeln!(out, "No account has a linked sign-in.")?;
    }
    for (email, role, issuer, subject, linked) in links {
        writeln!(
            out,
            "{email}\t{}\t{issuer}\t{subject}\tlinked {linked}",
            accounts::role_name(role)
        )?;
    }
    let (removed, full) = team.removed_people();
    writeln!(
        out,
        "{removed} removed {} remembered{}.",
        if removed == 1 { "person" } else { "people" },
        if full {
            "; the list is full, so from now on only invited people join through the proxy, and the new_people rules let nobody in"
        } else {
            ""
        }
    )
}
