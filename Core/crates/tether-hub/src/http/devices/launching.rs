//! A `launch_app` on a held device, with what the hub's `launch-defaults.json` adds to it.

use std::io;
use std::time::Duration;

use tether_hub_link::agent::{self, MAX_REPLY, MAX_REQUEST, Reply, receive, restart, send};
use tether_hub_link::launch_defaults::NOTE;
use tether_hub_link::refusal::Code;
use tokio::io::{AsyncRead, AsyncWrite};

use super::outbound;
use crate::launch_defaults::{Added, Defaults};

/// Stands for the Mac's reason when the hub does not know it.
const FAILED: &str =
    "The app could not be launched. Check that it is installed and that the device responds.";
const DENIED: &str = "The Mac denied this launch, or the hold ended first. A launch with variables needs a person's approval on the Mac, or a Mac that allows it.";
const REFUSED: &str =
    "The Mac did not take the arguments or variables of this launch. No app was launched.";
const CANCELLED: &str = "This launch was cancelled. The app may have started.";

/// Adds the app's defaults to a restart with a build, which carries the app's ID by now and
/// always starts the app anew. `Err` is a refusal; nothing is sent to the Mac then.
pub(super) fn add_to_restart(
    defaults: &Defaults,
    variables: bool,
    request: &mut agent::Request,
) -> Result<Option<Added>, String> {
    let added = defaults.add(&mut request.arguments, variables)?;
    request.arguments.remove("terminate_running");
    if serde_json::to_vec(request).map_or(true, |bytes| bytes.len() > MAX_REQUEST) {
        return Err(format!(
            "This restart is too large to send with the hub's launch defaults ({} KiB at most). \
             Nothing was restarted.",
            MAX_REQUEST / 1024
        ));
    }
    Ok(added)
}

/// What the caller reads about a restart whose app has defaults. Of a Mac that was sent any, its
/// own text is not passed on, only a sentence this hub knows.
pub(super) fn restart_answer(reply: Reply, added: &Added) -> Reply {
    match reply {
        Reply::Done { mut text } => {
            if added.changed() {
                text = restart::DONE.to_owned();
            }
            text.push('\n');
            text.push_str(&added.note());
            Reply::Done { text }
        }
        reply if !added.changed() => reply,
        Reply::Failed { message } if restart::known(&message) => Reply::Failed { message },
        _ => {
            let mut message = restart::FAILED.to_owned();
            if let Some(note) = added.refused_note() {
                message.push('\n');
                message.push_str(&note);
            }
            Reply::Failed { message }
        }
    }
}

/// The answer of a restart with a build on a Mac that takes no settings for it, to which the hub
/// adds that its defaults for the app were not applied.
pub(super) async fn not_applied<S: AsyncRead + Unpin>(
    limit: Duration,
    host: &mut S,
) -> io::Result<Reply> {
    let mut reply = agent::with_deadline(limit, receive(host, MAX_REPLY)).await??;
    if let Reply::Done { text } = &mut reply {
        text.push_str(&format!(
            "\n{NOTE} were not applied: this Mac is too old to take them with a restart. Use \
             launch_app to start it with them."
        ));
    }
    Ok(reply)
}

/// What the caller reads about a launch that failed on a Mac that was sent defaults. The Mac's
/// text could hold one of their values, whole or in part, so it is never passed on. It is only
/// compared with the sentences this hub knows.
fn refused(message: &str, note: Option<String>) -> Reply {
    // A sentence with a code ends or changes what a client does, and clients compare it as a
    // whole, so nothing is added to it. After none of these does the app run with the defaults,
    // but it may after a launch that the Mac stopped at its time limit.
    let known = message != agent::COMMAND_STOPPED
        && (Code::of_sentence(message).is_some()
            || matches!(message, agent::LAUNCH_NOT_INSTALLED | agent::UNSUPPORTED));
    let mut message = match message {
        known_sentence if known => known_sentence,
        agent::OPERATION_DENIED => DENIED,
        agent::ARGUMENTS_REFUSED => REFUSED,
        agent::OPERATION_CANCELLED => CANCELLED,
        agent::COMMAND_STOPPED => agent::COMMAND_STOPPED,
        _ => FAILED,
    }
    .to_owned();
    if let Some(note) = note.filter(|_| !known) {
        message.push('\n');
        message.push_str(&note);
    }
    Reply::Failed { message }
}

/// Sends a launch with the app's defaults and returns the answer with a line that names them.
/// `None` when the defaults have nothing to do with this launch: the caller sends it as it is.
/// Values are in the request to the Mac and in no answer: of a Mac that was sent any, only
/// whether the app was launched is passed on, in sentences of the hub.
pub(super) async fn with_defaults<S: AsyncRead + AsyncWrite + Unpin>(
    defaults: &Defaults,
    variables: bool,
    request: &mut agent::Request,
    limit: Duration,
    host: &mut S,
    permitted: impl Fn() -> bool + Unpin,
) -> io::Result<Option<Reply>> {
    let own = request.arguments.clone();
    let added = match defaults.add(&mut request.arguments, variables) {
        Ok(Some(added)) => added,
        Ok(None) => return Ok(None),
        Err(message) => return Ok(Some(Reply::Failed { message })),
    };
    if serde_json::to_vec(request).map_or(true, |bytes| bytes.len() > MAX_REQUEST) {
        return Ok(Some(Reply::Failed {
            message: format!(
                "This launch is too large to send with the hub's launch defaults ({} KiB at \
                 most). No app was launched.",
                MAX_REQUEST / 1024
            ),
        }));
    }
    let mut reply = ask(request, limit, host, &permitted).await?;
    if !added.changed() {
        if let Reply::Done { text } = &mut reply {
            text.push('\n');
            text.push_str(&added.note());
        }
        return Ok(Some(reply));
    }
    let too_old = matches!(&reply, Reply::Failed { message } if message == agent::UNSUPPORTED);
    let (launched, failed) = if too_old {
        // Without the defaults, the launch is the caller's own, and a value the caller gave
        // that this Mac does not take is still refused.
        request.arguments = own;
        reply = ask(request, limit, host, &permitted).await?;
        let note = format!("{NOTE} were left out: this Mac is too old to take them.");
        (note, None)
    } else {
        (added.note(), added.refused_note())
    };
    Ok(Some(match reply {
        Reply::Done { .. } => Reply::Done {
            text: format!("{}\n{launched}", added.launched()),
        },
        Reply::Failed { message } => refused(&message, failed),
        // No other answer belongs to a launch.
        _ => refused("", failed),
    }))
}

/// One request to the Mac and its answer.
async fn ask<S: AsyncRead + AsyncWrite + Unpin>(
    request: &agent::Request,
    limit: Duration,
    host: &mut S,
    permitted: &(impl Fn() -> bool + Unpin),
) -> io::Result<Reply> {
    let mut writer = outbound::Writer::new(host, permitted);
    agent::with_deadline(
        Duration::from_secs(5),
        send(&mut writer, request, MAX_REQUEST),
    )
    .await??;
    agent::with_deadline(limit, receive(host, MAX_REPLY)).await?
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use serde_json::{Value, json};

    use super::*;

    const SECRET: &str = "made-up-secret-value";
    /// As short as a flag, and still a value nobody may read in an answer.
    const MODE: &str = "kiosk";

    fn defaults() -> Defaults {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(crate::launch_defaults::FILE);
        std::fs::write(
            &path,
            format!(
                r#"{{"com.example.notes": {{"arguments": {{"mode": "{MODE}"}},
                    "environment": {{"APP_TOKEN": "{SECRET}"}}}}}}"#
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        crate::launch_defaults::read(folder.path(), |_| None).unwrap()
    }

    /// Runs one launch against a Mac that answers each request with the next of `answers`,
    /// and returns the answer and what the Mac was sent.
    async fn launch(
        arguments: Value,
        variables: bool,
        answers: Vec<Reply>,
    ) -> (Option<Reply>, Vec<Value>) {
        let (mut mac, mut host) = tokio::io::duplex(MAX_REQUEST * 2);
        let served = tokio::spawn(async move {
            let mut seen = Vec::new();
            for answer in answers {
                let request: agent::Request = receive(&mut mac, MAX_REQUEST).await.unwrap();
                seen.push(Value::Object(request.arguments));
                send(&mut mac, &answer, MAX_REPLY).await.unwrap();
            }
            seen
        });
        let mut request: agent::Request =
            serde_json::from_value(json!({"tool": "launch_app", "arguments": arguments})).unwrap();
        let reply = with_defaults(
            &defaults(),
            variables,
            &mut request,
            Duration::from_secs(30),
            &mut host,
            || true,
        )
        .await
        .unwrap();
        (reply, served.await.unwrap())
    }

    fn done() -> Reply {
        Reply::Done {
            text: "Launched com.example.notes.".into(),
        }
    }

    fn text(reply: Option<Reply>) -> String {
        match reply {
            Some(Reply::Done { text } | Reply::Failed { message: text }) => text,
            _ => panic!("no text"),
        }
    }

    #[test]
    fn a_restart_takes_the_defaults_and_shows_no_text_of_the_mac() {
        let mut request: agent::Request = serde_json::from_value(json!({
            "tool": "restart_with_build",
            "arguments": {"buildId": 1, "bundle_id": "com.example.notes"}
        }))
        .unwrap();
        let added = add_to_restart(&defaults(), true, &mut request)
            .unwrap()
            .unwrap();
        assert_eq!(
            Value::Object(request.arguments.clone()),
            json!({"buildId": 1, "bundle_id": "com.example.notes",
                "arguments": {"mode": MODE}, "environment": {"APP_TOKEN": SECRET}})
        );
        // The Mac takes what the hub made.
        assert!(request.operation().is_some());

        let note = "Launch defaults from the hub: arguments mode; variables APP_TOKEN.";
        let done = Reply::Done {
            text: format!("Restarted with {SECRET}."),
        };
        assert_eq!(
            text(Some(restart_answer(done, &added))),
            format!("{}\n{note}", restart::DONE)
        );
        let known = failure(restart::INSTALL_STEP_FAILED);
        assert_eq!(
            text(Some(restart_answer(known, &added))),
            restart::INSTALL_STEP_FAILED
        );
        for answer in [
            failure(format!("Cannot start with -mode {MODE}.")),
            failure(format!("{} {SECRET}", restart::FAILED)),
            Reply::VideoChunk { data: MODE.into() },
        ] {
            let said = text(Some(restart_answer(answer, &added)));
            assert!(said.starts_with(restart::FAILED), "{said}");
            assert!(!said.contains(SECRET) && !said.contains(MODE), "{said}");
        }
    }

    #[tokio::test]
    async fn the_mac_gets_the_values_and_the_answer_names_them_only() {
        let (reply, seen) = launch(
            json!({"bundle_id": "com.example.notes"}),
            true,
            vec![done()],
        )
        .await;
        assert_eq!(
            seen,
            [
                json!({"bundle_id": "com.example.notes", "arguments": {"mode": MODE},
                "environment": {"APP_TOKEN": SECRET}, "terminate_running": true})
            ]
        );
        assert_eq!(
            text(reply),
            "Launched com.example.notes.\nLaunch defaults from the hub: arguments mode; \
             variables APP_TOKEN."
        );
        let (reply, seen) =
            launch(json!({"bundle_id": "com.example.other"}), true, Vec::new()).await;
        assert!(reply.is_none() && seen.is_empty());
    }

    #[tokio::test]
    async fn an_older_mac_launches_without_them_and_says_so() {
        let refusal = || Reply::Failed {
            message: agent::UNSUPPORTED.into(),
        };
        let (reply, seen) = launch(
            json!({"bundle_id": "com.example.notes"}),
            true,
            vec![refusal(), done()],
        )
        .await;
        assert_eq!(seen[1], json!({"bundle_id": "com.example.notes"}));
        assert!(text(reply).ends_with("this Mac is too old to take them."));
        // The caller's own values are still refused.
        let (reply, seen) = launch(
            json!({"bundle_id": "com.example.notes", "arguments": {"mine": true}}),
            true,
            vec![refusal(), refusal()],
        )
        .await;
        assert_eq!(seen[1]["arguments"], json!({"mine": true}));
        assert_eq!(text(reply), agent::UNSUPPORTED);
    }

    /// A Mac's answer to a launch with defaults, as the caller reads it.
    async fn answered(answer: Reply) -> String {
        let asked = json!({"bundle_id": "com.example.notes"});
        let (reply, _) = launch(asked, true, vec![answer]).await;
        let failed = matches!(reply, Some(Reply::Failed { .. }));
        let text = text(reply);
        assert_eq!(failed, !text.starts_with("Launched"), "{text}");
        assert!(!text.contains(SECRET) && !text.contains(MODE), "{text}");
        text
    }

    fn failure(message: impl Into<String>) -> Reply {
        Reply::Failed {
            message: message.into(),
        }
    }

    #[tokio::test]
    async fn no_text_of_the_mac_reaches_the_caller_of_a_launch_with_defaults() {
        let success = answered(Reply::Done {
            text: format!("Launched with APP_TOKEN={SECRET}."),
        })
        .await;
        assert_eq!(
            success,
            "Launched com.example.notes.\nLaunch defaults from the hub: arguments mode; \
             variables APP_TOKEN."
        );
        let note = "\nLaunch defaults from the hub were part of this launch: arguments mode; \
                    variables APP_TOKEN.";
        for (answer, sentence) in [
            (failure(format!("Cannot start with -mode {MODE}.")), FAILED),
            (failure(agent::OPERATION_DENIED), DENIED),
            (failure(agent::ARGUMENTS_REFUSED), REFUSED),
            (failure(agent::OPERATION_CANCELLED), CANCELLED),
            (Reply::VideoChunk { data: MODE.into() }, FAILED),
            // Part of a known sentence is not that sentence.
            (failure(format!("{} {MODE}", agent::DEVICE_STOPPED)), FAILED),
        ] {
            assert_eq!(answered(answer).await, format!("{sentence}{note}"));
        }
    }

    #[tokio::test]
    async fn a_sentence_that_clients_act_on_stays_as_it_is() {
        for sentence in [agent::DEVICE_STOPPED, agent::LAUNCH_NOT_INSTALLED] {
            assert_eq!(answered(failure(sentence)).await, sentence);
        }
        assert_eq!(
            Code::of_sentence(&answered(failure(agent::DEVICE_STOPPED)).await),
            Some(Code::DeviceStopped)
        );
        // The app may run with the defaults after this one, so the caller hears of them too.
        let stopped = answered(failure(agent::COMMAND_STOPPED)).await;
        assert_eq!(Code::of_sentence(&stopped), Some(Code::OutcomeUnknown));
        assert!(stopped.ends_with("variables APP_TOKEN."), "{stopped}");
    }

    #[tokio::test]
    async fn an_older_mac_has_seen_the_values_so_its_second_answer_is_not_passed_on_either() {
        for answer in [
            failure(format!("Cannot start with {MODE}.")),
            Reply::Done {
                text: format!("Launched with {SECRET}."),
            },
        ] {
            let (reply, _) = launch(
                json!({"bundle_id": "com.example.notes"}),
                true,
                vec![failure(agent::UNSUPPORTED), answer],
            )
            .await;
            let text = text(reply);
            assert!(!text.contains(SECRET) && !text.contains(MODE), "{text}");
        }
    }

    #[tokio::test]
    async fn a_launch_that_got_nothing_keeps_the_words_of_the_mac() {
        let asked = json!({"bundle_id": "com.example.notes", "arguments": {"mode": "mine"}});
        let (reply, _) = launch(asked, false, vec![done()]).await;
        let text = text(reply);
        assert!(text.starts_with("Launched com.example.notes.\n"), "{text}");
        assert!(text.contains("started without APP_TOKEN"), "{text}");
    }
}
