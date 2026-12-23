//! Cookie-only browser endpoints. Never accept draft contents from a client.
use super::{
    Body, Incoming, Request, Response, Shared, StatusCode, error, json_response, not_json,
    not_member, read_json_limit, session_cookie,
};
use crate::fleet::{browser::Capture, qa};
use crate::library;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use tether_hub_link::agent::build::Platform;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    member: String,
    device: String,
    session: String,
}

async fn checked_build(
    shared: &Arc<Shared>,
    owner: &str,
    input: &qa::Request,
    file: super::devices::LibraryFile,
    platform: Platform,
) -> Option<qa::Checked> {
    let digest = if let Some(digest) = file.digest {
        digest
    } else {
        // Older uploads have no pinned digest until the first download.
        // Inspecting one must not mark it downloaded or hold a database lock.
        let permit = shared
            .build_reads
            .take(owner, crate::fleet::BUILD_READ_WAIT)
            .await?;
        let path = library::folder(&shared.history).join(&file.name);
        tokio::task::spawn_blocking(move || {
            let _turn = permit;
            super::library::package_digest(&path)
        })
        .await
        .ok()?
        .ok()?
    };
    let build = qa::Build {
        id: input.build,
        file: file.name,
        digest,
        bundle: file.bundle,
    };
    let worker = shared.clone();
    tokio::task::spawn_blocking(move || {
        let db = worker.history.database();
        let open = library::download(&db, "builds", build.id, crate::fleet::now()).ok()?;
        if open.file != build.file
            || library::archive_digest(&db, build.id)
                .ok()?
                .is_some_and(|d| d != build.digest)
        {
            return None;
        }
        let os = match platform {
            Platform::Ios => "ios",
            Platform::Android => "android",
        };
        let downloaded = library::installed_build(&db, &build.receipt(), os).is_some();
        Some(qa::Checked {
            build,
            downloaded,
            platform,
        })
    })
    .await
    .ok()?
}

pub(super) async fn qa(
    shared: &Arc<Shared>,
    request: Request<Incoming>,
    host: &str,
) -> Response<Body> {
    let Some(cookie) = session_cookie(shared, request.headers()) else {
        return not_member(shared);
    };
    if let Some(refusal) = not_json(shared, &request) {
        return match shared.member(&cookie) {
            Some(_) => refusal,
            None => not_member(shared),
        };
    }
    let Some(input) = read_json_limit(request, 4096)
        .await
        .filter(|v| v.get("session").is_some())
        .and_then(|v| serde_json::from_value::<qa::Request>(v).ok())
        .filter(|input| {
            input.build > 0 && !input.device.is_empty() && input.session.as_deref() != Some("")
        })
    else {
        return error(
            shared,
            StatusCode::BAD_REQUEST,
            "Choose a build and device.",
        );
    };
    let Some(member) = shared.member(&cookie) else {
        return not_member(shared);
    };
    if member.id != input.member {
        return error(
            shared,
            StatusCode::FORBIDDEN,
            "Check the signed-in account.",
        );
    }
    let conflict = || {
        error(
            shared,
            StatusCode::CONFLICT,
            "Check the selected device, session and build before starting again.",
        )
    };
    let Some(platform) = shared.qa_platform(host, &input.device) else {
        return conflict();
    };
    // People share simulators and emulators only, so a build for real devices is refused here.
    let runs = super::devices::Runs::virtual_device(platform, shared.only_abi(host, &input.device));
    let file = match super::devices::library_file(shared, input.build, &runs).await {
        Ok(file) => file,
        Err(reason) if reason == tether_hub_link::agent::BUILD_FOR_DEVICES => {
            return error(shared, StatusCode::CONFLICT, reason);
        }
        Err(_) => return conflict(),
    };
    if let Some(reason) = file.refusal(&runs) {
        return error(shared, StatusCode::CONFLICT, &reason);
    }
    let Some(checked) = checked_build(shared, &member.id, &input, file, platform).await else {
        return conflict();
    };
    if member.cancel.is_cancelled() || shared.member(&cookie).is_none_or(|m| m.id != member.id) {
        return not_member(shared);
    }
    match shared.start_qa(&member, &cookie, host, input, checked) {
        Some(qa::Answer::Ready(value)) => json_response(shared, StatusCode::OK, value),
        Some(qa::Answer::Pending) => error(
            shared,
            StatusCode::TOO_EARLY,
            "Waiting for the Mac to report this session.",
        ),
        None => conflict(),
    }
}

pub(super) async fn capture(
    shared: &Shared,
    request: Request<Incoming>,
    host: &str,
) -> Response<Body> {
    let Some(cookie) = session_cookie(shared, request.headers()) else {
        return not_member(shared);
    };
    if let Some(refusal) = not_json(shared, &request) {
        return match shared.member(&cookie) {
            Some(_) => refusal,
            None => not_member(shared),
        };
    }
    let Some(input) = read_json_limit(request, 4096)
        .await
        .and_then(|v| serde_json::from_value::<Draft>(v).ok())
        .filter(|input| !input.device.is_empty() && !input.session.is_empty())
    else {
        return error(
            shared,
            StatusCode::BAD_REQUEST,
            "Choose an active device session.",
        );
    };
    let Some(member) = shared.member(&cookie) else {
        return not_member(shared);
    };
    if input.member != member.id {
        return error(
            shared,
            StatusCode::FORBIDDEN,
            "Check the signed-in account.",
        );
    }
    match shared.manual_capture(&member, &cookie, host, &input.device, &input.session) {
        Some(Capture::Disabled) => json_response(shared, StatusCode::OK, json!({"enabled":false})),
        Some(Capture::Enabled(context)) => json_response(
            shared,
            StatusCode::OK,
            json!({"enabled":true,"context":context}),
        ),
        None => error(
            shared,
            StatusCode::CONFLICT,
            "This device session is no longer active.",
        ),
    }
}
