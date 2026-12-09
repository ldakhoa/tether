//! `start_browser_pairing`: lets a person elsewhere see and control this Mac's devices in a web
//! browser, for a Mac nobody sits at (a build machine, Tether running headless).
//!
//! The call turns remote control and browser access on until Tether quits, without saving
//! anything in the person's settings, opens a pairing code and returns the page's links with the
//! code in their fragment. Because it lets someone outside this Mac in, it asks every time unless
//! the person named it in `--allow`; nothing is ever saved for it, and "Don't ask again", `--allow
//! all`, the session and the questions being off never cover it
//! ([`super::catalog::Asking::EveryTimeUnlessNamed`]).

use std::time::SystemTime;

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Map, Value, json};

use super::args::Args;
use super::{ToolFailure, ToolHost, ToolOutput};
use crate::browser_host::{BrowserPairing, BrowserPairingRequest};

pub const NAME: &str = "start_browser_pairing";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserCall {
    pub request: BrowserPairingRequest,
}

// MARK: Catalog entries

pub fn name() -> &'static str {
    NAME
}

pub fn title() -> &'static str {
    "Open browser pairing"
}

pub fn description() -> &'static str {
    "Let a person elsewhere see and control this Mac's devices in a web browser, after the user approves. Turns remote control and browser access on until Tether quits (the person's saved settings stay as they are), opens a pairing code and returns JSON: the link on this Mac with the code in it (open it through an SSH forward of the port; ssh_forward is the command), the HTTPS links on the local network and the certificate fingerprint when network is true, the code, when it expires and how many tries it takes. The code works for five minutes and a few tries, and pairs one browser; calling again while it has time left returns the same code, and the call is refused while another pairing code (such as one for the iPhone app) is open. Use it only when the user asks for someone to watch or drive a device from elsewhere, and give that person the link and the code."
}

pub fn input_schema() -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert(
        "network".into(),
        json!({"type": "boolean", "description": "Also serve the page over HTTPS to other machines on this Mac's local network, until Tether quits. Default false: the page is on this Mac only, for an SSH forward or a proxy on this Mac."}),
    );
    properties.insert(
        "allow_hosts".into(),
        json!({"type": "array", "items": {"type": "string"}, "description": "Host names of a proxy on this Mac that forwards to the page (for example mac.example.ts.net, optionally with :port), allowed until Tether quits in addition to the names in Settings."}),
    );
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    schema
}

// MARK: Parsing

impl BrowserCall {
    pub fn parse(args: &Args) -> Result<Self, ToolFailure> {
        let network = args.bool("network")?.unwrap_or(false);
        let mut allow_hosts: Vec<String> = Vec::new();
        for entry in args.string_array("allow_hosts")?.unwrap_or_default() {
            let name = entry.trim();
            if name.is_empty() {
                continue;
            }
            if !is_plausible_host(name) {
                return Err(ToolFailure::Invalid(format!(
                    "{NAME}: \"{name}\" is not a host name; give the proxy's name, such as mac.example.ts.net, without a scheme or path."
                )));
            }
            if !allow_hosts
                .iter()
                .any(|known| known.eq_ignore_ascii_case(name))
            {
                allow_hosts.push(name.to_owned());
            }
        }
        Ok(Self {
            request: BrowserPairingRequest {
                network,
                allow_hosts,
            },
        })
    }

    /// The line shown in the activity feed while the call runs.
    pub fn summary(&self) -> String {
        if self.request.network {
            "Open browser pairing on this network".into()
        } else {
            "Open browser pairing".into()
        }
    }

    /// The question: title, detail and what completes "The user declined to …".
    pub fn approval(&self, client: &str) -> (String, String, String) {
        let mut detail = format!(
            "{client} wants to let a web browser see and control this Mac's devices. If remote control is off, this turns it on until Tether quits, and while it is on the Mac is also advertised on the local network to the iPhone app (which still has to pair on its own). Browser access stays on until Tether quits too, and whoever gets the link and the code in the next five minutes can pair."
        );
        if self.request.network {
            detail.push_str(" The page is also served to other machines on this network.");
        }
        if !self.request.allow_hosts.is_empty() {
            detail.push_str(&format!(
                " It also answers under {}.",
                list(&self.request.allow_hosts)
            ));
        }
        (
            "Let a web browser control this Mac's devices?".into(),
            detail,
            "open browser pairing".into(),
        )
    }
}

/// A rough check before anyone is asked: a name, optionally with a port, and nothing a person
/// would paste from an address bar (a scheme, a path, spaces). The app checks the name properly.
pub fn is_plausible_host(name: &str) -> bool {
    !name.contains("://")
        && !name.contains('/')
        && !name.contains(char::is_whitespace)
        && !name.starts_with(':')
        && name.chars().all(|c| c.is_ascii_graphic())
}

fn list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

// MARK: Running

pub async fn run(host: &ToolHost, call: &BrowserCall) -> Result<ToolOutput, ToolFailure> {
    let browser = host.browser.as_ref().ok_or_else(|| {
        ToolFailure::Failed("This Tether cannot serve remote control to a web browser.".into())
    })?;
    let pairing = browser
        .start_browser_pairing(call.request.clone())
        .await
        .map_err(ToolFailure::Failed)?;
    let summary = if pairing.network_links.is_empty() {
        "Opened browser pairing"
    } else {
        "Opened browser pairing on this network"
    };
    Ok(ToolOutput::text(render(&pairing, SystemTime::now())).with_summary(summary))
}

/// The command that forwards the page's port from another machine.
pub fn ssh_forward(port: u16) -> String {
    format!("ssh -L {port}:localhost:{port} <this Mac>")
}

/// The result as JSON, `now` being when the code was opened.
pub fn render(pairing: &BrowserPairing, now: SystemTime) -> String {
    let expires_in = pairing
        .expires_at
        .duration_since(now)
        .map_or(0, |left| left.as_secs());
    let mut links = Map::new();
    links.insert("local".into(), json!(pairing.local_link));
    links.insert("network".into(), json!(pairing.network_links));
    let mut object = Map::new();
    object.insert("code".into(), json!(pairing.code));
    object.insert(
        "expires_at".into(),
        json!(DateTime::<Utc>::from(pairing.expires_at).to_rfc3339_opts(SecondsFormat::Secs, true)),
    );
    object.insert("expires_in_seconds".into(), json!(expires_in));
    object.insert("attempts_left".into(), json!(pairing.attempts_left));
    object.insert("links".into(), Value::Object(links));
    object.insert("port".into(), json!(pairing.port));
    object.insert("ssh_forward".into(), json!(ssh_forward(pairing.port)));
    if let Some(fingerprint) = &pairing.certificate_fingerprint {
        object.insert("certificate_fingerprint".into(), json!(fingerprint));
    }
    if let Some(problem) = &pairing.network_problem {
        object.insert("network_problem".into(), json!(problem));
    }
    object.insert("allowed_hosts".into(), json!(pairing.allowed_hosts));
    object.insert("turned_on_remote".into(), json!(pairing.turned_on_remote));
    object.insert(
        "note".into(),
        json!("Give the person a link and the code. The code pairs one browser and works until it expires or runs out of tries; calling again before then returns the same code. Remote control stays on until Tether quits."),
    );
    serde_json::to_string_pretty(&Value::Object(object)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::browser_host::fake::pairing;
    use crate::tools::catalog::{Asking, Tool, parse_allow};

    fn parse(args: Value) -> Result<BrowserCall, ToolFailure> {
        BrowserCall::parse(&Args::new(NAME, args.as_object().unwrap()))
    }

    #[test]
    fn the_catalog_entry_asks_every_time_and_is_left_out_of_allow_all() {
        let tool = Tool::StartBrowserPairing;
        assert_eq!(tool.name(), "start_browser_pairing");
        assert_eq!(Tool::from_name(NAME), Some(tool));
        assert!(tool.needs_approval());
        assert!(!tool.erases_data());
        assert!(!tool.is_serialized());
        assert_eq!(tool.asking(false), Asking::EveryTimeUnlessNamed);
        assert!(!tool.asking(false).can_stop_asking());
        assert_eq!(tool.action_key(false), NAME);
        let annotations = tool.annotations();
        assert!(!annotations.read_only);
        assert_eq!(annotations.destructive, Some(false));
        assert_eq!(annotations.idempotent, Some(false));
        assert!(annotations.open_world);
        // Not by `all`; only by name.
        let all = parse_allow("all").unwrap();
        assert!(!all.tools.contains(&tool) && all.left_out.contains(&tool));
        let named = parse_allow("start_browser_pairing").unwrap();
        assert_eq!(named.tools, [tool]);
        assert_eq!(named.named_every_time, [tool]);
        assert_eq!(named.names(), NAME);
    }

    #[test]
    fn the_schema_takes_network_and_host_names() {
        let schema = input_schema();
        assert_eq!(schema["properties"]["network"]["type"], "boolean");
        assert_eq!(schema["properties"]["allow_hosts"]["type"], "array");
        assert!(!schema.contains_key("required"));
        assert!(crate::tools::catalog::instructions().contains(NAME));
    }

    #[test]
    fn parsing_reads_network_and_deduplicates_hosts() {
        assert_eq!(
            parse(json!({})).unwrap().request,
            BrowserPairingRequest::default()
        );
        let call = parse(json!({
            "network": true,
            "allow_hosts": ["mac.example.ts.net", " MAC.example.ts.net ", "", "proxy.example.com:8443"]
        }))
        .unwrap();
        assert!(call.request.network);
        assert_eq!(
            call.request.allow_hosts,
            ["mac.example.ts.net", "proxy.example.com:8443"]
        );
        assert_eq!(call.summary(), "Open browser pairing on this network");
    }

    #[test]
    fn parsing_refuses_addresses_that_are_not_host_names() {
        for bad in [
            "https://mac.example.ts.net",
            "mac.example.ts.net/path",
            "two words",
            ":8443",
        ] {
            let error = parse(json!({"allow_hosts": [bad]})).unwrap_err();
            assert!(
                matches!(&error, ToolFailure::Invalid(message) if message.contains("is not a host name")),
                "{bad}: {error:?}"
            );
        }
        assert!(matches!(
            parse(json!({"network": "yes please"})),
            Err(ToolFailure::Invalid(_))
        ));
        assert!(matches!(
            parse(json!({"allow_hosts": "mac.example.ts.net"})),
            Err(ToolFailure::Invalid(_))
        ));
    }

    #[test]
    fn the_question_says_what_opens_and_for_how_long() {
        let plain = parse(json!({})).unwrap();
        let (title, detail, what) = plain.approval("Claude Code");
        assert_eq!(title, "Let a web browser control this Mac's devices?");
        assert!(detail.starts_with("Claude Code wants to let a web browser"));
        assert!(
            detail.contains("turns it on until Tether quits"),
            "{detail}"
        );
        assert!(
            detail.contains("advertised on the local network to the iPhone app"),
            "{detail}"
        );
        assert!(!detail.contains("other machines on this network"));
        assert_eq!(what, "open browser pairing");
        let wide = parse(json!({"network": true, "allow_hosts": ["a.example.com", "b.example.com", "c.example.com"]})).unwrap();
        let (_, detail, _) = wide.approval("tether-cli");
        assert!(
            detail.contains("other machines on this network"),
            "{detail}"
        );
        assert!(
            detail
                .ends_with("It also answers under a.example.com, b.example.com and c.example.com."),
            "{detail}"
        );
    }

    #[test]
    fn the_result_carries_the_links_code_and_expiry() {
        let request = BrowserPairingRequest {
            network: true,
            allow_hosts: vec!["mac.example.ts.net".into()],
        };
        let answer = pairing(&request);
        let now = answer.expires_at - Duration::from_secs(300);
        let value: Value = serde_json::from_str(&render(&answer, now)).unwrap();
        assert_eq!(value["code"], "428913");
        assert_eq!(value["expires_in_seconds"], 300);
        assert_eq!(value["expires_at"], "2026-11-30T00:58:20Z");
        assert_eq!(value["attempts_left"], 5);
        assert_eq!(
            value["links"]["local"],
            "http://localhost:48632/#pair=428913"
        );
        assert_eq!(
            value["links"]["network"][1],
            "https://192.0.2.4:48634/#pair=428913"
        );
        assert_eq!(value["port"], 48632);
        assert_eq!(
            value["ssh_forward"],
            "ssh -L 48632:localhost:48632 <this Mac>"
        );
        assert_eq!(value["certificate_fingerprint"], "AB CD EF 01");
        assert_eq!(value["allowed_hosts"], json!(["mac.example.ts.net"]));
        assert_eq!(value["turned_on_remote"], true);
        assert!(value.get("network_problem").is_none());

        // On this Mac only, the network fields are empty or left out; an expired code reads 0.
        let local = pairing(&BrowserPairingRequest::default());
        let value: Value =
            serde_json::from_str(&render(&local, local.expires_at + Duration::from_secs(1)))
                .unwrap();
        assert_eq!(value["links"]["network"], json!([]));
        assert!(value.get("certificate_fingerprint").is_none());
        assert_eq!(value["expires_in_seconds"], 0);
    }
}
