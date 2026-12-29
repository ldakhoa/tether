//! `device_files`: the held device's lease files, through the hub's lease channel.
//!
//! The tool is listed only with `--allow-files <folder>`, and every local path stays inside
//! that folder.

use std::path::Path;

use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};
use tether_hub_link::refusal::Code;
use tokio_util::sync::CancellationToken;

use super::channel::{self, refused, text};
use super::{State, coded, failure};
use crate::download::{self, Rules};
use crate::lease_channel::inside;

pub(super) fn schema() -> Value {
    json!({
        "action":{"type":"string","enum":["list","put","get","delete","push_app","pull_app","add_media","install"]},
        "name":{"type":"string","minLength":1,"maxLength":128,"description":"Entry name: letters, digits, . _ + @ - and spaces; no folders."},
        "path":{"type":"string","minLength":1,"maxLength":1024,"description":"put/get: a path in the --allow-files folder. push_app/pull_app: a path in the app's data folder."},
        "app":{"type":"string","minLength":1,"maxLength":512,"description":"Bundle ID or package name, for push_app and pull_app."},
        "url":{"type":"string","minLength":1,"maxLength":crate::download::MAX_ADDRESS,"description":"put, instead of path: an https address this computer downloads and then sends. The hub and the Mac fetch nothing."},
        "sha256":{"type":"string","pattern":"^[0-9a-fA-F]{64}$","description":"put with url: the SHA-256 the downloaded file must have."},
        "replace":{"type":"boolean","description":"Replace an existing entry or local file."},
        "offset":{"type":"integer","minimum":0,"description":"get: first byte of a file entry."},
        "length":{"type":"integer","minimum":1,"description":"get: bytes of a file entry to read."}
    })
}

pub(super) const DESCRIPTION: &str = "Files kept on the Mac for this hold only, deleted when it ends. list, put/get (local paths inside the --allow-files folder; put also takes an https url), delete, push_app/pull_app (app data), add_media, install (.app folder or .apk; needs Mac approval). Never retried: after an unknown outcome, list before trying again.";

/// Where local files and downloads may come from.
pub(super) struct Sources<'a> {
    pub folder: &'a Path,
    pub rules: Rules,
}

/// Run one `device_files` action for connection `id`.
pub(super) async fn call(
    state: &mut State,
    sources: Sources<'_>,
    dialer: &tether_hub_link::dial::Dialer,
    token: &str,
    id: &str,
    mut arguments: Map<String, Value>,
    cancel: &CancellationToken,
) -> Result<CallToolResult, ()> {
    let mut take = |key: &str| arguments.remove(key);
    let action = take("action").and_then(|value| value.as_str().map(str::to_owned));
    let name = take("name").and_then(|value| value.as_str().map(str::to_owned));
    let path = take("path").and_then(|value| value.as_str().map(str::to_owned));
    let app = take("app").and_then(|value| value.as_str().map(str::to_owned));
    let mut text_of = |key: &str| {
        take(key)
            .map(|value| value.as_str().map(str::to_owned).ok_or(()))
            .transpose()
    };
    let url = text_of("url")?;
    let sha256 = text_of("sha256")?;
    let replace = take("replace").map_or(Ok(false), |value| value.as_bool().ok_or(()))?;
    let offset = take("offset").map_or(Ok(0), |value| value.as_u64().ok_or(()))?;
    let length = take("length")
        .map(|value| value.as_u64().filter(|length| *length > 0).ok_or(()))
        .transpose()?;
    if !arguments.is_empty() {
        return Err(());
    }
    let need = |value: Option<String>| value.ok_or(());
    let local = |path: &str| inside(sources.folder, path);
    let action = action.ok_or(())?;
    // The arguments are checked before anything is sent, so a cancel below always stops a
    // request that was sent.
    let checked = match action.as_str() {
        _ if sha256.is_some() && url.is_none() => false,
        "put" if url.is_some() => name.is_some() && path.is_none(),
        _ if url.is_some() => false,
        "list" => true,
        "put" | "get" => name.is_some() && path.is_some(),
        "delete" | "add_media" | "install" => name.is_some(),
        "push_app" | "pull_app" => name.is_some() && app.is_some() && path.is_some(),
        _ => false,
    };
    if !checked {
        return Err(());
    }
    // Only the holder may use or replace its channel. Replacing it also ends adb and port rules.
    if state.current.as_ref().is_none_or(|held| held.id != id) {
        return Ok(failure(super::CONNECT_FIRST));
    }
    // A clean capture is never changed from the side.
    if state.attached() && matches!(action.as_str(), "install" | "push_app" | "add_media") {
        return Ok(failure(
            "End capture before changing the device through its files. Nothing was sent.",
        ));
    }
    // Downloaded before the channel is asked for: a download that fails changes nothing.
    let fetched = match &url {
        None => None,
        Some(address) => {
            match download::fetch(address, sha256.as_deref(), &sources.rules, cancel).await {
                Ok(file) => Some(file),
                Err(problem) => {
                    return Ok(coded(&problem.to_string(), &problem.code().into()));
                }
            }
        }
    };
    let channel = match channel::open(state, dialer, token, id, cancel).await {
        Ok(channel) => channel,
        Err(result) => return Ok(result),
    };
    let operation = async {
        Ok(match action.as_str() {
            "list" => channel
                .list()
                .await
                .map(|(entries, used)| text(json!({"entries":entries,"usedBytes":used}))),
            "put" => {
                let name = need(name)?;
                let source = match &fetched {
                    Some(file) => Ok(file.path().to_owned()),
                    None => local(&need(path)?),
                };
                match source {
                    Ok(source) => channel
                        .put(&source, &name, replace)
                        .await
                        .map(|entry| text(json!({"entry":entry}))),
                    Err(error) => Err(error),
                }
            }
            "get" => {
                let name = need(name)?;
                match local(&need(path)?) {
                    Ok(destination) => channel
                        .get(&name, &destination, offset, length, replace)
                        .await
                        .map(|entry| text(json!({"entry":entry}))),
                    Err(error) => Err(error),
                }
            }
            "delete" => channel
                .delete(&need(name)?)
                .await
                .map(|()| text(json!({"deleted":true}))),
            "push_app" => channel
                .push_app(&need(name)?, &need(app)?, &need(path)?)
                .await
                .map(|()| text(json!({"copied":true}))),
            "pull_app" => channel
                .pull_app(&need(app)?, &need(path)?, &need(name)?, replace)
                .await
                .map(|size| text(json!({"size":size}))),
            "add_media" => channel
                .add_media(&need(name)?)
                .await
                .map(|()| text(json!({"added":true}))),
            "install" => channel
                .install(&need(name)?)
                .await
                .map(|()| text(json!({"installed":true}))),
            _ => return Err(()),
        })
    };
    let result = tokio::select! {
        biased;
        // The stream ends with the call; the hold and its channel stay.
        () = cancel.cancelled() => return Ok(cancelled(&action)),
        result = operation => result?,
    };
    Ok(result.unwrap_or_else(refused))
}

/// What a cancelled call of `action` hears. A `list` changes nothing, and a `get` puts its copy in
/// place only as its last step; anything else may have been done, or part of it.
fn cancelled(action: &str) -> CallToolResult {
    match action {
        "list" | "get" => coded(
            "Cancelled. Nothing was changed; ask again.",
            &Code::Cancelled.into(),
        ),
        _ => coded(
            "Cancelled. The outcome is unknown: list the files and check the device before trying again.",
            &Code::OutcomeUnknown.into(),
        ),
    }
}

#[cfg(test)]
mod transfers;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_cancelled_change_has_an_unknown_outcome() {
        let schema = schema();
        let actions = schema["action"]["enum"].as_array().unwrap();
        assert_eq!(actions.len(), 8);
        for action in actions {
            let action = action.as_str().unwrap();
            let reads = matches!(action, "list" | "get");
            let result = cancelled(action);
            let answer = result.structured_content.unwrap();
            let sentence = answer["error"].as_str().unwrap();
            let code = if reads {
                "cancelled"
            } else {
                "outcome_unknown"
            };
            assert_eq!(answer["code"], code, "{action}");
            assert_eq!(sentence.contains("Nothing was changed"), reads, "{action}");
            assert_eq!(sentence.contains("outcome is unknown"), !reads, "{action}");
        }
    }
}
