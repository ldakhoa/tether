//! What the gateway asks the hub. Every request carries the caller's token, so the hub decides
//! what each caller may see, exactly as it does for the `tether-fleet` command.

use serde_json::Value;
use tether_fleet_client::http_client::HttpClient;
use tether_fleet_client::problem::Problem;
use tether_hub_link::administration::Verb;

use crate::answer::Refusal;

/// The most of a screenshot the hub sends.
const SCREENSHOT_LIMIT: usize = 8 * 1024 * 1024;

/// The fleet hub behind the gateway.
#[derive(Clone)]
pub struct Hub {
    origin: String,
}

impl Hub {
    /// The hub at `origin`: HTTPS, or HTTP on this computer.
    pub fn new(origin: &str) -> Result<Self, String> {
        // The client holds a runtime of its own, which must not end on a thread of another.
        std::thread::scope(|scope| {
            scope
                .spawn(|| HttpClient::hub_without_token(origin, "--hub").map(drop))
                .join()
                .unwrap_or_else(|_| Err("The address of the hub cannot be used.".into()))
        })?;
        Ok(Self {
            origin: origin.to_owned(),
        })
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub async fn devices(&self, token: &str) -> Result<Vec<Value>, Refusal> {
        let mut reply = self.json(token, "/api/v1/devices".into()).await?;
        match reply["items"].take() {
            Value::Array(items) => Ok(items),
            _ => Err(unreadable()),
        }
    }

    pub async fn tree(&self, token: &str, device: &str) -> Result<Value, Refusal> {
        self.json(token, format!("/api/v1/sessions/{device}/ui-tree"))
            .await
    }

    pub async fn screenshot(&self, token: &str, device: &str) -> Result<Vec<u8>, Refusal> {
        let path = format!("/api/v1/sessions/{device}/screenshot");
        self.ask(token, move |client| {
            client
                .get_hub(&path, "image/png", SCREENSHOT_LIMIT)
                .map(|bytes| bytes.to_vec())
                .map_err(|problem| refused(&problem))
        })
        .await
    }

    async fn json(&self, token: &str, path: String) -> Result<Value, Refusal> {
        self.ask(token, move |client| {
            let reply = client
                .administer(Verb::Get, &path, None)
                .map_err(|problem| refused(&problem))?;
            if reply.status == 200 {
                Ok(reply.answer)
            } else {
                Err(status(reply.status))
            }
        })
        .await
    }

    /// Runs `call` with a client of its own on a thread that may block, as the client does.
    async fn ask<T: Send + 'static>(
        &self,
        token: &str,
        call: impl FnOnce(&HttpClient) -> Result<T, Refusal> + Send + 'static,
    ) -> Result<T, Refusal> {
        let (origin, token) = (self.origin.clone(), token.to_owned());
        tokio::task::spawn_blocking(move || {
            let client =
                HttpClient::hub(&origin, "--hub", Some(&token)).map_err(|_| status(401))?;
            call(&client)
        })
        .await
        .unwrap_or_else(|_| Err(unreadable()))
    }
}

fn unreadable() -> Refusal {
    Refusal::new("COMMAND_FAILED", "The hub's answer could not be read.")
}

fn refused(problem: &Problem) -> Refusal {
    match problem.status {
        Some(code) => status(code),
        None => Refusal::new("COMMAND_FAILED", problem.message()),
    }
}

/// What a refusal of the hub means to the person at the tool.
fn status(status: u16) -> Refusal {
    match status {
        401 | 403 => Refusal::new("UNAUTHORIZED", "The hub does not accept this token.")
            .hint("Use a token with device control from the hub's Settings, under Tokens."),
        404 => Refusal::new("DEVICE_NOT_FOUND", "The fleet no longer has this device."),
        409 => Refusal::new(
            "DEVICE_IN_USE",
            "The device is in use or not started, or its Mac is too busy.",
        )
        .hint("Run `devices` to see which devices are started, and try again shortly."),
        503 => Refusal::new("COMMAND_FAILED", "The hub is busy.").hint("Try again shortly."),
        _ => Refusal::new(
            "COMMAND_FAILED",
            format!("The hub could not read the device (HTTP {status})."),
        ),
    }
}
