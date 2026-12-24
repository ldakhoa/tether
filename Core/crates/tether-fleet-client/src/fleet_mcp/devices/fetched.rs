//! A build named by a web address: `connect_device` with `installUrl`.
//!
//! This computer downloads it before it claims anything, so a download that fails holds no
//! device. Once the emulator is held, the package goes to the hold's lease files, as a local file
//! does, and is installed from there with the Mac's approval.

use std::time::Duration;

use rmcp::ErrorData as McpError;
use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};
use tether_hub_link::dial::Dialer;
use tether_hub_link::lease::Code as LeaseCode;
use tether_hub_link::refusal::Code;
use tokio_util::sync::CancellationToken;

use super::{Connection, Devices, coded};
use crate::download::{self, Rules};
use crate::lease_channel::{ChannelError, LeaseChannel, OPEN_LIMIT, request_grant};

/// The `installUrl` and `installSha256` fields of `connect_device`.
pub(super) fn schema(fields: &mut Value) {
    fields["installUrl"] = json!({
        "type":"string","minLength":1,"maxLength":download::MAX_ADDRESS,
        "description":"Only with explicit install permission, for an Android emulator that runs. Not with device or os. An https address of an .apk, which this computer downloads before it claims the device, then installs once, subject to Mac approval. The Mac must allow files of held devices. Never retry an uncertain install."
    });
    fields["installSha256"] = json!({
        "type":"string","pattern":"^[0-9a-fA-F]{64}$",
        "description":"Only with installUrl: the SHA-256 the downloaded file must have."
    });
}

/// A downloaded package, kept until it was installed.
pub(crate) struct Install(tempfile::NamedTempFile);

/// What a call that goes no further answers.
pub(crate) type Answer = Result<CallToolResult, McpError>;

impl Devices {
    /// Takes `installUrl` and `installSha256` out of a `connect_device` request and downloads
    /// the package they name. Nothing is claimed here, and nothing is downloaded for a request
    /// that could not install it. An `Err` is the answer of the whole call.
    pub(crate) async fn fetch_install(
        &self,
        arguments: &mut Map<String, Value>,
        cancel: &CancellationToken,
    ) -> Result<Option<Install>, Box<Answer>> {
        let refused = |message: &str| -> Box<Answer> {
            Box::new(Err(McpError::invalid_params(message.to_owned(), None)))
        };
        let (address, sha256) = (
            arguments.remove("installUrl"),
            arguments.remove("installSha256"),
        );
        let Some(address) = address else {
            return match sha256 {
                None => Ok(None),
                Some(_) => Err(refused("installSha256 goes with installUrl.")),
            };
        };
        // Offered to a server that may install on virtual devices, and to no other.
        let offered = self.tools.iter().any(|tool| {
            tool.name == "connect_device"
                && tool.input_schema["properties"]["installUrl"].is_object()
        });
        if !offered
            || ["preloadBuildId", "reset"]
                .iter()
                .any(|key| arguments.contains_key(*key))
        {
            return Err(refused("Check the sessionId, enabled tools and arguments."));
        }
        let text = |value: Value| value.as_str().map(str::to_owned);
        let (Some(address), sha256) = (
            text(address),
            sha256
                .map(|digest| text(digest).ok_or_else(|| refused("installSha256 takes text.")))
                .transpose()?,
        ) else {
            return Err(refused("installUrl takes text."));
        };
        if let Some(occupied) = self.occupied() {
            return Err(Box::new(Ok(occupied)));
        }
        let rules = self.download_rules(Rules::apk);
        match download::fetch(&address, sha256.as_deref(), &rules, cancel).await {
            Ok(file) => Ok(Some(Install(file))),
            Err(problem) => Err(Box::new(Ok(coded(
                &format!("{problem} No device was claimed."),
                &problem.code().into(),
            )))),
        }
    }

    pub(super) fn download_rules(&self, rules: fn(bool) -> Rules) -> Rules {
        Rules {
            tls: self.download_tls.clone(),
            ..rules(self.private_downloads)
        }
    }

    /// The longest a download may take for a hold that already runs: the Mac ends one that is
    /// idle, and a download says nothing to it.
    pub(super) fn download_time(&self, id: &str) -> Duration {
        let idle = self.idle_limit(id);
        download::TIME_LIMIT.min(Duration::from_secs(idle.saturating_sub(60).max(30)))
    }
}

/// Install the package on a hold nothing else was done with. A failure ends the hold, which the
/// caller does by dropping `connection` when it gets one.
pub(super) async fn install(
    connection: &mut Connection,
    dialer: &Dialer,
    token: &str,
    install: Install,
) -> Result<(), CallToolResult> {
    let before = |error: ChannelError| not_installed(&error, false);
    let grant = request_grant(&mut connection.stream)
        .await
        .map_err(before)?;
    // Dropping this future ends the channel and the hold, so nothing here has to be cancelled.
    let channel =
        LeaseChannel::open_within(dialer, token, &grant, &CancellationToken::new(), OPEN_LIMIT)
            .await
            .map_err(before)?
            .ok_or_else(|| before(ChannelError::ConnectionLost))?;
    // A name of its own among the hold's files, which ends in what tells the Mac what it is.
    let name = format!(
        "install-{}.apk",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    );
    channel
        .put(install.0.path(), &name, false)
        .await
        .map_err(before)?;
    channel
        .install(&name)
        .await
        .map_err(|error| not_installed(&error, true))?;
    // The room is wanted back now. The hold's files go with it anyway.
    let _ = channel.delete(&name).await;
    Ok(())
}

/// What a connect hears whose package could not be installed, `installing` once the Mac was
/// asked to install it.
fn not_installed(error: &ChannelError, installing: bool) -> CallToolResult {
    let nothing = !installing
        || matches!(
            error,
            ChannelError::Answered {
                code: LeaseCode::NotAllowed
                    | LeaseCode::Unsupported
                    | LeaseCode::NeedsApproval
                    | LeaseCode::Declined
                    | LeaseCode::NotFound
                    | LeaseCode::NotAFile
                    | LeaseCode::DeviceLimit
                    | LeaseCode::Busy
                    | LeaseCode::InvalidName
                    | LeaseCode::InvalidRequest,
                ..
            }
        );
    let (code, said) = match error {
        _ if nothing => (
            Code::PreloadRefused,
            "The build was not installed, and the hold has ended.",
        ),
        ChannelError::Answered { .. } => (
            Code::PreloadFailed,
            "Installing the build did not succeed, and the hold has ended.",
        ),
        _ => (
            Code::OutcomeUnknown,
            "The build may or may not be installed, and the hold has ended.",
        ),
    };
    let mut result = coded(&format!("{said} {error}"), &code.into());
    if let Some(content) = &mut result.structured_content {
        content["installed"] = match nothing {
            true => json!(false),
            false => json!("unknown"),
        };
    }
    result
}

#[cfg(test)]
pub(super) mod tests;
