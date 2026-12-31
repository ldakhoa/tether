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
        "description":"HTTPS URL of an .apk explicitly approved for a running Android emulator. A match is limited to Android emulators. A booking must confirm one before attachment. Omit device and os. This computer downloads it before claiming the device and installs it once with Mac approval, before Watch starts. The Mac must allow files of held devices. Never substitute a URL for an approved library buildId. Never retry an uncertain install."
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
    fn offers_apk(&self) -> bool {
        self.tools.iter().any(|tool| {
            tool.name == "connect_device"
                && tool.input_schema["properties"]["installUrl"].is_object()
        })
    }

    /// Check what the caller already knows before changing a place in line or downloading.
    pub(super) fn check_apk<'a>(
        &self,
        arguments: &'a Map<String, Value>,
    ) -> Result<Option<(&'a str, Option<&'a str>)>, McpError> {
        let Some(address) = arguments.get("installUrl") else {
            if arguments.contains_key("installSha256") {
                return Err(McpError::invalid_params(
                    "installSha256 goes with installUrl.",
                    None,
                ));
            }
            return Ok(None);
        };
        if !self.offers_apk() {
            return Err(McpError::invalid_params(
                "installUrl needs --allow-installs on a server for virtual devices.",
                None,
            ));
        }
        if ["device", "os", "reset", "buildId", "preloadBuildId"]
            .iter()
            .any(|key| arguments.contains_key(*key))
        {
            return Err(McpError::invalid_params(
                "Omit device, os, reset and buildId with installUrl. Nothing was downloaded.",
                None,
            ));
        }
        if let Some(wanted) = arguments.get("match")
            && (wanted.get("kind").is_some_and(|kind| kind != "emulator")
                || wanted
                    .get("platform")
                    .is_some_and(|platform| platform != "android"))
        {
            return Err(McpError::invalid_params(
                "installUrl needs a running Android emulator. Check match.kind and match.platform. Nothing was downloaded.",
                None,
            ));
        }
        let address = address
            .as_str()
            .ok_or_else(|| McpError::invalid_params("installUrl takes text.", None))?;
        let digest = arguments
            .get("installSha256")
            .map(|value| {
                value
                    .as_str()
                    .ok_or_else(|| McpError::invalid_params("installSha256 takes text.", None))
            })
            .transpose()?;
        download::check(address, digest)
            .map_err(|problem| McpError::invalid_params(problem.to_string(), None))?;
        Ok(Some((address, digest)))
    }

    /// Takes `installUrl` and `installSha256` out of a `connect_device` request and downloads
    /// the package they name. Nothing is claimed here, and nothing is downloaded for a request
    /// that could not install it. An `Err` is the answer of the whole call.
    pub(crate) async fn fetch_install(
        &self,
        arguments: &mut Map<String, Value>,
        cancel: &CancellationToken,
    ) -> Result<Option<Install>, Box<Answer>> {
        let Some((address, sha256)) = self
            .check_apk(arguments)
            .map_err(|error| Box::new(Err(error)))?
        else {
            return Ok(None);
        };
        if let Some(occupied) = self.occupied() {
            return Err(Box::new(Ok(occupied)));
        }
        let rules = self.download_rules(Rules::apk);
        match download::fetch(address, sha256, &rules, cancel).await {
            Ok(file) => {
                arguments.remove("installUrl");
                arguments.remove("installSha256");
                Ok(Some(Install(file)))
            }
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
    installed: &mut bool,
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
    *installed = true;
    // The room is wanted back now. The hold's files go with it anyway.
    let _ = channel.delete(&name).await;
    Ok(())
}

/// The Mac acknowledged the APK. Losing the hold afterwards must not suggest another install.
pub(super) fn installed_then_disconnected(message: &str) -> CallToolResult {
    let mut result = coded(
        &format!(
            "The APK was installed, then the hold ended. Do not repeat the install. {message}"
        ),
        &super::sentence_code(message).into(),
    );
    if let Some(content) = &mut result.structured_content {
        content["installed"] = json!(true);
        content["installedFromUrl"] = json!(true);
    }
    result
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
