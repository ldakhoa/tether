//! The hub's address and certificate, for the fleet page: what it says is what somebody needs who
//! wonders why a browser complains, and nothing of keys, files or the DNS provider. All of it is
//! changed on the hub's own computer.

use std::io::{self, Write};
use std::sync::Arc;

use http::StatusCode;
use serde_json::{Value, json};
use tokio::sync::watch::Receiver;

use super::{Answer, ok, refusal};
use crate::fleet::Shared;

pub(super) async fn read(shared: &Arc<Shared>, text: bool) -> Answer {
    let worker = shared.clone();
    let view = tokio::task::spawn_blocking(move || {
        let info = worker.hub_info.get()?;
        let now =
            |state: &Option<Receiver<Value>>| state.as_ref().map(|state| state.borrow().clone());
        let served = now(&info.https);
        let tunnel = now(&info.tunnel);
        Some(json!({
            "origin": info.public_origin,
            // The hub answers over HTTPS itself, or something in front of it does.
            "https": served.is_some(),
            "certificate": crate::access::overview(worker.state.path()),
            "served": served.map(|served| json!({
                "expires": served["expires"], "problem": served["reload_error"],
            })),
            "tunnel": tunnel.map(|tunnel| json!({
                "state": tunnel["state"], "since": tunnel["since"],
                "connected": tunnel["state"] == "up",
            })),
        }))
    })
    .await
    .ok()
    .flatten();
    match view {
        Some(view) => ok(view, text, write),
        None => refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            "The address cannot be read now. Try again in a moment.",
        ),
    }
}

fn write(view: &Value, out: &mut Vec<u8>) -> io::Result<()> {
    writeln!(
        out,
        "{}",
        view["origin"]
            .as_str()
            .unwrap_or("No public address is set.")
    )?;
    let certificate = &view["certificate"];
    if let Some(until) = (certificate["expires"].as_i64())
        .and_then(|until| chrono::DateTime::from_timestamp(until, 0))
    {
        let names: Vec<&str> = (certificate["names"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .collect();
        writeln!(
            out,
            "Certificate for {}, until {}, renewal {}{}",
            names.join(", "),
            until.format("%Y-%m-%dT%H:%M:%SZ"),
            certificate["renewal"].as_str().unwrap_or("?"),
            if certificate["renew_soon"] == true {
                ", due now"
            } else {
                ""
            }
        )?;
    }
    for problem in [&certificate["problem"], &view["served"]["problem"]] {
        if let Some(problem) = problem.as_str() {
            writeln!(out, "{problem}")?;
        }
    }
    match view["tunnel"]["state"].as_str() {
        Some(state) => writeln!(out, "Tunnel: {state}"),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_says_until_when_and_what_is_wrong() {
        let mut out = Vec::new();
        let view = json!({
            "origin": "https://fleet.example.com",
            "certificate": {"names": ["fleet.example.com"], "expires": 1_800_000_000,
                "renewal": "automatic", "renew_soon": true, "problem": null},
            "served": {"expires": 1_800_000_000, "problem": "The certificate chain changed."},
            "tunnel": {"state": "up"},
        });
        write(&view, &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "https://fleet.example.com\nCertificate for fleet.example.com, until 2027-01-15T08:00:00Z, renewal automatic, due now\nThe certificate chain changed.\nTunnel: up\n"
        );
    }
}
