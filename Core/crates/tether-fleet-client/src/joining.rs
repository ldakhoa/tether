//! Exchanging the link of Add Mac for a token, for `tether join` and `tether-fleet join`.

use serde_json::{Value, json};
use tether_hub_link::administration::Verb;
use tether_hub_link::mac_join::{self, Link};

use crate::http_client::HttpClient;

/// What the hub answers a link with.
pub struct Joined {
    /// The entry's id and name in the fleet.
    pub id: String,
    pub name: String,
    pub token: String,
}

/// Asks the hub for the token the link stands for. `otherwise` is the command that joins with a
/// token, for a hub that knows no links.
pub fn exchange(link: &Link, otherwise: &str) -> Result<Joined, String> {
    let client = HttpClient::hub_without_token(&link.origin, "The link")?;
    let body = json!({"secret": link.secret}).to_string();
    let answer = client
        .administer(Verb::Post, mac_join::PATH, Some(body))
        .map_err(|problem| {
            let problem = problem.to_string();
            format!(
                "Could not use the link: {}. If it is refused the next time, ask for a new one.",
                problem.trim_end_matches('.')
            )
        })?;
    joined(answer.status, &answer.answer, &link.origin, otherwise)
}

/// Reads the hub's answer to a link.
fn joined(status: u16, answer: &Value, origin: &str, otherwise: &str) -> Result<Joined, String> {
    if status == 404 {
        return Err(format!(
            "The hub at {origin} knows no such links. Update it, or join with a token: {otherwise}."
        ));
    }
    if status != 200 {
        // The hub's own words, as one plain line.
        let said = answer["error"].as_str().unwrap_or_default();
        let said: String = said.chars().filter(|c| !c.is_control()).take(300).collect();
        return Err(if said.is_empty() {
            format!("The hub refused the link with status {status}.")
        } else {
            said
        });
    }
    let text = |value: &Value, longest: usize| {
        (value.as_str())
            .filter(|text| {
                !text.is_empty() && text.len() <= longest && !text.chars().any(char::is_control)
            })
            .map(str::to_owned)
    };
    (|| {
        Some(Joined {
            id: text(&answer["host"]["id"], 100)?,
            name: text(&answer["host"]["name"], 200)?,
            token: text(&answer["token"], 200)?,
        })
    })()
    .ok_or_else(|| {
        "The hub's answer to the link was not understood. Update Tether on this computer."
            .to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HUB: &str = "https://fleet.example.com";

    #[test]
    fn the_hubs_answer_is_checked() {
        let good = json!({"host": {"id": "studio", "name": "Studio"}, "token": "thub_host_x"});
        assert_eq!(
            joined(200, &good, HUB, "x")
                .unwrap_or_else(|e| panic!("{e}"))
                .id,
            "studio"
        );
        let mut bad = good.clone();
        bad["host"]["name"] = "a\x1b[2J".into();
        for (status, answer, told) in [
            (200, bad, "Update Tether"),
            (200, json!({}), "Update Tether"),
            (404, Value::Null, "--hub-token-file"),
            (403, json!({"error": "Used\x07 up."}), "Used up."),
            (502, Value::Null, "502"),
        ] {
            let Err(said) = joined(status, &answer, HUB, "tether serve --hub-token-file") else {
                panic!("{told}: taken");
            };
            assert!(said.contains(told), "{said}");
        }
    }
}
