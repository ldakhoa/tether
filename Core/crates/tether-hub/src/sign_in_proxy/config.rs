//! `sign-in-proxy.json` in the state folder: which proxy the hub takes signed tokens from, and
//! who may join the team through it.

use std::path::{Path, PathBuf};

use http::HeaderName;
use serde::Deserialize;
use serde_json::Value;

use super::token::Identity;
use crate::accounts::Role;
use crate::origin::{authority, is_loopback_name};

pub(crate) const FILE: &str = "sign-in-proxy.json";
const MAX_FILE: u64 = 64 * 1024;
const MAX_URL: usize = 2048;
const MAX_RULES: usize = 256;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    version: u32,
    header: String,
    keys_url: String,
    issuer: String,
    audience: String,
    #[serde(default)]
    sign_in_url: Option<String>,
    #[serde(default)]
    sign_out_url: Option<String>,
    #[serde(default)]
    provider_verifies_email: bool,
    #[serde(default)]
    new_people: Vec<RuleSettings>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleSettings {
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_domain: Option<String>,
    #[serde(default)]
    claim: Option<String>,
    #[serde(default)]
    value: Option<String>,
    role: Role,
}

/// The settings, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rules {
    pub(crate) header: HeaderName,
    pub(crate) keys_url: Address,
    pub(crate) issuer: String,
    pub(crate) audience: String,
    pub(crate) sign_in_url: Option<String>,
    pub(crate) sign_out_url: Option<String>,
    /// The operator says that the provider lets nobody use an address it has not checked, so
    /// that an `admin` rule may trust a token without `email_verified`.
    pub(crate) provider_verifies_email: bool,
    pub(crate) new_people: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rule {
    pub(crate) matcher: Matcher,
    pub(crate) role: Role,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Matcher {
    Email(String),
    Domain(String),
    Claim { name: String, value: String },
}

/// An `https://` address, or `http://` on loopback, without a user name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Address {
    pub(crate) secure: bool,
    /// Lowercase; an IPv6 address keeps its brackets.
    host: String,
    pub(crate) port: u16,
    /// The path and query.
    pub(crate) target: String,
}

impl Address {
    pub(crate) fn host_name(&self) -> &str {
        self.host.trim_start_matches('[').trim_end_matches(']')
    }

    pub(crate) fn authority(&self) -> String {
        if self.port == if self.secure { 443 } else { 80 } {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// Reads `text` as an address the hub may send people to or fetch keys from.
pub(crate) fn address(text: &str) -> Result<Address, &'static str> {
    const INVALID: &str = "must be an https:// address, or http:// on localhost, of at most 2,048 characters and without a user name";
    if text.len() > MAX_URL || !text.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(INVALID);
    }
    let (secure, rest) = if let Some(rest) = text.strip_prefix("https://") {
        (true, rest)
    } else {
        (false, text.strip_prefix("http://").ok_or(INVALID)?)
    };
    let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let (place, target) = rest.split_at(end);
    if place.contains('@') || target.starts_with('\\') {
        return Err(INVALID);
    }
    let (host, port) = authority(place).ok_or(INVALID)?;
    if !secure && !is_loopback_name(&host) {
        return Err(INVALID);
    }
    let target = target.split('#').next().unwrap_or_default();
    let target = match target {
        "" => "/".to_owned(),
        query if query.starts_with('?') => format!("/{query}"),
        path => path.to_owned(),
    };
    Ok(Address {
        secure,
        host,
        port: port.unwrap_or(if secure { 443 } else { 80 }),
        target,
    })
}

/// Header names the hub, the connection or a proxy in between needs for itself. `authorization`
/// is allowed for the token, as a bearer value.
pub(crate) fn reserved_header(name: &str) -> bool {
    matches!(
        name,
        "cookie"
            | "host"
            | "origin"
            | "connection"
            | "upgrade"
            | "transfer-encoding"
            | "forwarded"
            | "x-real-ip"
            | "via"
            | "te"
            | "trailer"
            | "keep-alive"
            | "proxy-authorization"
    ) || ["content-", "sec-", "x-forwarded-", "tether-", "proxy-"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

impl Rules {
    pub(crate) fn header_is_authorization(&self) -> bool {
        self.header == http::header::AUTHORIZATION
    }

    /// Whether the email of `identity` is good enough for an `admin` rule: the token or the
    /// operator says it was verified.
    pub(crate) fn trusts_email_of(&self, identity: &Identity) -> bool {
        identity.email_verified || self.provider_verifies_email
    }

    /// The number (from 1) of the `admin` rule for exactly the email of `identity`, if any.
    pub(crate) fn admin_rule_for(&self, identity: &Identity) -> Option<usize> {
        self.new_people
            .iter()
            .position(|rule| {
                rule.role == Role::Admin
                    && matches!(&rule.matcher, Matcher::Email(email) if *email == identity.email)
            })
            .map(|index| index + 1)
    }

    /// The first rule in `new_people` that `identity` matches.
    pub(crate) fn rule_for(&self, identity: &Identity) -> Option<(usize, &Rule)> {
        self.new_people
            .iter()
            .enumerate()
            .find(|(_, rule)| match &rule.matcher {
                Matcher::Email(email) => identity.email == *email,
                Matcher::Domain(domain) => identity
                    .email
                    .rsplit_once('@')
                    .is_some_and(|(_, own)| own == domain),
                Matcher::Claim { name, value } => match identity.claims.get(name) {
                    Some(Value::String(one)) => one == value,
                    Some(Value::Array(many)) => many.iter().any(|one| one.as_str() == Some(value)),
                    _ => false,
                },
            })
    }

    /// What the settings mean, a sentence a line, for `sign-in-proxy check`.
    pub(crate) fn describe(&self) -> Vec<String> {
        let mut lines = vec![
            format!(
                "The hub reads a signed token from the {} header{}.",
                self.header,
                if self.header_is_authorization() {
                    " (a bearer value shaped like a signed token; other bearer values stay hub tokens)"
                } else {
                    ""
                }
            ),
            format!(
                "It takes tokens issued by {} for the audience {}, signed with RS256 or ES256 keys from {}{}.",
                self.issuer,
                self.audience,
                if self.keys_url.secure {
                    "https://"
                } else {
                    "http://"
                },
                self.keys_url.authority(),
            ),
        ];
        lines.push(match &self.sign_in_url {
            Some(url) => format!("People who are signed out are sent to {url}."),
            None => "No sign-in address: signed-out people see the hub's own sign-in.".to_owned(),
        });
        lines.push(match &self.sign_out_url {
            Some(url) => format!("Signing out also opens {url}."),
            None => "No sign-out address: signing out ends only the hub's session.".to_owned(),
        });
        if self.new_people.is_empty() {
            lines.push(
                "No new_people rules: only people with an account or an invitation get in."
                    .to_owned(),
            );
        }
        for (index, rule) in self.new_people.iter().enumerate() {
            let who = match &rule.matcher {
                Matcher::Email(email) => email.clone(),
                Matcher::Domain(domain) => format!("anyone with an email at {domain}"),
                Matcher::Claim { name, value } => {
                    format!("anyone whose {name} claim is or contains {value}")
                }
            };
            let role = match rule.role {
                Role::Admin => "an administrator",
                Role::Developer => "a developer",
                Role::Qa => "QA",
                Role::Viewer => "a viewer",
            };
            lines.push(format!(
                "Rule {}: {who} joins as {role}, on their first sign-in, if no earlier rule matched.",
                index + 1
            ));
            if rule.role == Role::Admin {
                lines.push(format!(
                    "Rule {} makes an administrator without an invitation. Check that this is meant.",
                    index + 1
                ));
                lines.push(if self.provider_verifies_email {
                    format!(
                        "Rule {} takes the email in any token, because provider_verifies_email is true. Check that the provider lets nobody use an address it has not verified.",
                        index + 1
                    )
                } else {
                    format!(
                        "Rule {} needs a token with email_verified: true. If the provider verifies every address but does not send that, set provider_verifies_email to true.",
                        index + 1
                    )
                });
            }
        }
        lines
    }
}

/// Where the settings live in `folder`, as an absolute path.
pub(crate) fn path(folder: &Path) -> PathBuf {
    let file = folder.join(FILE);
    if file.is_absolute() {
        file
    } else {
        std::env::current_dir().unwrap_or_default().join(file)
    }
}

/// Reads the settings in `folder`: none when there is no file.
pub(crate) fn read(folder: &Path) -> Result<Option<Rules>, String> {
    let file = path(folder);
    match file.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        _ => {}
    }
    let bytes = crate::secrets::operator_file(&file, true, MAX_FILE).ok_or(format!(
        "Cannot read {FILE}: it must be a file of at most 64 KiB, not a link, that only the hub's user can read and write (chmod 600)."
    ))?;
    parse(&bytes).map(Some)
}

/// Checks the settings.
pub(crate) fn parse(bytes: &[u8]) -> Result<Rules, String> {
    let settings: Settings = serde_json::from_slice(bytes)
        .map_err(|error| format!("{FILE} is not valid: {error}. See docs/fleet-proxy.md."))?;
    let fail = |what: &str| format!("{FILE}: {what}.");
    if settings.version != 1 {
        return Err(fail(
            "version must be 1; this hub does not know newer settings",
        ));
    }
    let header = settings.header.trim().to_ascii_lowercase();
    let header = HeaderName::from_bytes(header.as_bytes())
        .ok()
        .filter(|name| !reserved_header(name.as_str()))
        .ok_or_else(|| {
            fail("header must be a header name the hub and the connection do not use themselves, such as x-auth-token or authorization")
        })?;
    let keys_url = address(&settings.keys_url).map_err(|why| fail(&format!("keys_url {why}")))?;
    for (name, value) in [
        ("issuer", &settings.issuer),
        ("audience", &settings.audience),
    ] {
        if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
            return Err(fail(&format!("{name} must be 1 to 512 characters")));
        }
    }
    let mut links = Vec::new();
    for (name, value) in [
        ("sign_in_url", &settings.sign_in_url),
        ("sign_out_url", &settings.sign_out_url),
    ] {
        if let Some(value) = value {
            address(&value.replace("{path}", "x")).map_err(|why| fail(&format!("{name} {why}")))?;
            if name == "sign_out_url" && value.contains("{path}") {
                return Err(fail("sign_out_url cannot contain {path}"));
            }
        }
        links.push(value.clone());
    }
    if settings.new_people.len() > MAX_RULES {
        return Err(fail("new_people may hold up to 256 rules"));
    }
    let mut new_people = Vec::new();
    for (index, rule) in settings.new_people.into_iter().enumerate() {
        let number = index + 1;
        let matcher = match (rule.email, rule.email_domain, rule.claim, rule.value) {
            (Some(email), None, None, None) => {
                Matcher::Email(super::email(&email).ok_or_else(|| {
                    fail(&format!("rule {number} in new_people needs a valid email"))
                })?)
            }
            (None, Some(domain), None, None) => {
                let domain = domain.trim().to_ascii_lowercase();
                if authority(&domain).is_none_or(|(host, port)| host != domain || port.is_some()) {
                    return Err(fail(&format!(
                        "rule {number} in new_people needs a domain such as example.com"
                    )));
                }
                Matcher::Domain(domain)
            }
            (None, None, Some(name), Some(value)) => {
                if name.is_empty()
                    || name.len() > 64
                    || value.is_empty()
                    || value.len() > 256
                    || name.chars().chain(value.chars()).any(char::is_control)
                {
                    return Err(fail(&format!(
                        "rule {number} in new_people needs a claim of up to 64 characters and a value of up to 256"
                    )));
                }
                Matcher::Claim { name, value }
            }
            _ => {
                return Err(fail(&format!(
                    "rule {number} in new_people needs exactly one of email, email_domain, or claim with value"
                )));
            }
        };
        if rule.role == Role::Admin && !matches!(matcher, Matcher::Email(_)) {
            return Err(fail(&format!(
                "rule {number} in new_people gives the role admin to more than one exact email; only a rule with one email may make an administrator"
            )));
        }
        new_people.push(Rule {
            matcher,
            role: rule.role,
        });
    }
    let mut links = links.into_iter();
    Ok(Rules {
        header,
        keys_url,
        issuer: settings.issuer,
        audience: settings.audience,
        sign_in_url: links.next().flatten(),
        sign_out_url: links.next().flatten(),
        provider_verifies_email: settings.provider_verifies_email,
        new_people,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn example() -> Value {
        json!({
            "version": 1,
            "header": "X-Auth-Token",
            "keys_url": "https://sso.example.com/keys",
            "issuer": "https://sso.example.com",
            "audience": "fleet",
            "sign_in_url": "https://fleet.example.com/oauth2/start?rd={path}",
            "sign_out_url": "https://sso.example.com/logout",
            "new_people": [
                { "email": "lead@example.com", "role": "admin" },
                { "claim": "groups", "value": "mobile-qa", "role": "qa" },
                { "email_domain": "example.com", "role": "viewer" }
            ]
        })
    }

    fn refused(change: impl FnOnce(&mut Value)) -> String {
        let mut settings = example();
        change(&mut settings);
        parse(settings.to_string().as_bytes()).unwrap_err()
    }

    #[test]
    fn reads_the_example_and_says_what_each_rule_means() {
        let rules = parse(example().to_string().as_bytes()).unwrap();
        assert_eq!(rules.header.as_str(), "x-auth-token");
        assert_eq!(rules.keys_url.target, "/keys");
        assert_eq!(rules.new_people.len(), 3);
        let lines = rules.describe().join("\n");
        assert!(
            lines.contains("Rule 1: lead@example.com joins as an administrator"),
            "{lines}"
        );
        assert!(
            lines.contains("Rule 1 makes an administrator without an invitation"),
            "{lines}"
        );
        assert!(
            lines.contains("Rule 3: anyone with an email at example.com joins as a viewer"),
            "{lines}"
        );
        assert!(
            lines.contains("Rule 1 needs a token with email_verified: true"),
            "{lines}"
        );
        let mut stated = example();
        stated["provider_verifies_email"] = json!(true);
        let lines = parse(stated.to_string().as_bytes()).unwrap().describe();
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("Rule 1 takes the email in any token")),
            "{lines:?}"
        );
    }

    #[test]
    fn refuses_settings_that_would_let_the_wrong_people_in() {
        for (change, expected) in [
            (
                refused(|s| {
                    s["new_people"][0] = json!({"email_domain":"example.com","role":"admin"})
                }),
                "only a rule with one email",
            ),
            (
                refused(|s| {
                    s["new_people"][0] = json!({"claim":"groups","value":"x","role":"admin"})
                }),
                "only a rule with one email",
            ),
            (
                refused(|s| {
                    s["new_people"][0] =
                        json!({"email":"a@example.com","email_domain":"example.com","role":"qa"})
                }),
                "exactly one of",
            ),
            (
                refused(|s| s["new_people"][0]["role"] = json!("owner")),
                "not valid",
            ),
            (refused(|s| s["surprise"] = json!(true)), "not valid"),
            (
                refused(|s| s["provider_verifies_email"] = json!("yes")),
                "not valid",
            ),
            (refused(|s| s["version"] = json!(2)), "version must be 1"),
            (refused(|s| s["header"] = json!("cookie")), "header must be"),
            (
                refused(|s| s["header"] = json!("X-Forwarded-User")),
                "header must be",
            ),
            (
                refused(|s| s["header"] = json!("bad header")),
                "header must be",
            ),
            (
                refused(|s| s["keys_url"] = json!("http://sso.example.com/keys")),
                "keys_url must be",
            ),
            (
                refused(|s| s["keys_url"] = json!("https://user@sso.example.com/keys")),
                "keys_url must be",
            ),
            (
                refused(|s| {
                    s["keys_url"] = json!(format!("https://sso.example.com/{}", "k".repeat(2048)))
                }),
                "keys_url must be",
            ),
            (
                refused(|s| s["sign_in_url"] = json!("javascript:alert(1)")),
                "sign_in_url must be",
            ),
            (
                refused(|s| s["sign_out_url"] = json!("https://a:b@sso.example.com/")),
                "sign_out_url must be",
            ),
            (refused(|s| s["issuer"] = json!("")), "issuer must be"),
        ] {
            assert!(change.contains(expected), "{change}");
        }
        let mut loopback = example();
        loopback["keys_url"] = json!("http://127.0.0.1:9/keys");
        assert!(parse(loopback.to_string().as_bytes()).is_ok());
        let mut authorization = example();
        authorization["header"] = json!("Authorization");
        assert!(
            parse(authorization.to_string().as_bytes())
                .unwrap()
                .header_is_authorization()
        );
    }
}
