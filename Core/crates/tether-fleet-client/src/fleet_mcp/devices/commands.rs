//! `run_in_guest`: one command in the shell of the held Android emulator, over the lease channel.
//! The tool is listed only with `--allow-guest-commands`.

use base64::{Engine, engine::general_purpose::STANDARD};
use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};
use tether_hub_link::dial::Dialer;
use tether_hub_link::lease::commands::{self, DEFAULT_SECONDS, MAX_SECONDS, MAX_WORDS};
use tether_hub_link::refusal::Code;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::channel::{self, refused, text};
use super::{State, coded, failure};
use crate::lease_channel::ChannelError;
use crate::lease_channel::commands::{Event, Kept};

pub(crate) const RUN_IN_GUEST: &str = "run_in_guest";

pub(super) const DESCRIPTION: &str = "Run one command in the shell of the held Android emulator, never on the Mac and never on a simulator or a phone. Only an emulator that is deleted with its hold takes commands: connect_device with platform android and capabilities single_use, then boot_device if it is shut down. command is the program and its arguments, passed as they are; for a pipe use [\"sh\",\"-c\",\"...\"]. Returns exitStatus, stdout and stderr, at most 64 KiB of each with the middle left out and cut:true; output that is not text comes as base64. A non-zero exitStatus is the command's own answer, not a failed call. No terminal. The command ends with the time limit, a cancel or the hold. The person at the Mac may be asked once per hold. When the outcome is unknown, check the device before running it again.";

pub(super) fn schema() -> Value {
    json!({
        "command":{"type":"array","minItems":1,"maxItems":MAX_WORDS,"items":{"type":"string"},"description":"Such as [\"getprop\",\"ro.build.version.sdk\"]."},
        "stdin":{"type":"string","description":"What the command reads."},
        "seconds":{"type":"integer","minimum":1,"maximum":MAX_SECONDS,"default":DEFAULT_SECONDS,"description":"The time limit."}
    })
}

/// One command as its caller gave it.
pub(crate) struct Command {
    pub(crate) words: Vec<String>,
    pub(crate) input: Vec<u8>,
    pub(crate) seconds: u32,
}

/// Runs `command` for connection `id` and gives its exit status. `printed` hears what it prints
/// as it comes. A command ends when `cancel` is cancelled or nobody listens to `printed` any
/// more, in the emulator too.
pub(super) async fn run(
    state: &mut State,
    dialer: &Dialer,
    token: &str,
    id: &str,
    command: Command,
    printed: mpsc::Sender<Event>,
    cancel: &CancellationToken,
) -> Result<u8, CallToolResult> {
    if state
        .current
        .as_ref()
        .is_none_or(|connection| connection.id != id)
    {
        return Err(failure(super::CONNECT_FIRST));
    }
    if state.attached() {
        return Err(failure(
            "End capture before running a command, which a recording cannot keep. Nothing was run.",
        ));
    }
    let Command {
        words,
        input,
        seconds,
    } = command;
    let channel = channel::open(state, dialer, token, id, cancel).await?;
    let work = async {
        let mut running = channel.command(words, &input, seconds).await?;
        loop {
            match running.next().await? {
                Event::Exited(status) => return Ok::<_, ChannelError>(Some(status)),
                event => {
                    if printed.send(event).await.is_err() {
                        return Ok(None);
                    }
                }
            }
        }
    };
    // Leaving this drops the command's stream, and the Mac ends the command with it.
    let result: Result<Option<u8>, ChannelError> = tokio::select! {
        biased;
        () = cancel.cancelled() => {
            return Err(coded(
                "Cancelled. The Mac ends the command if it had started, so it may have run in part.",
                &Code::Cancelled.into(),
            ));
        }
        () = printed.closed() => Ok(None),
        result = work => result,
    };
    match result {
        Ok(Some(status)) => Ok(status),
        Ok(None) => Err(coded(
            "Nobody reads the command's output any more, so the Mac ends it. It may have run in part.",
            &Code::Cancelled.into(),
        )),
        Err(error) => Err(refused(error)),
    }
}

/// The command of a `run_in_guest` call, or none when the arguments are not its own.
fn command(mut arguments: Map<String, Value>) -> Option<Command> {
    let words = serde_json::from_value(arguments.remove("command")?).ok()?;
    let input = match arguments.remove("stdin") {
        None => Vec::new(),
        Some(Value::String(text)) => text.into_bytes(),
        Some(_) => return None,
    };
    let seconds = match arguments.remove("seconds") {
        None => DEFAULT_SECONDS,
        Some(seconds) => u32::try_from(seconds.as_u64()?).ok()?,
    };
    arguments.is_empty().then_some(Command {
        words,
        input,
        seconds,
    })
}

/// Run one `run_in_guest` call for connection `id`.
pub(super) async fn call(
    state: &mut State,
    dialer: &Dialer,
    token: &str,
    id: &str,
    arguments: Map<String, Value>,
    cancel: &CancellationToken,
) -> Result<CallToolResult, ()> {
    let command = command(arguments).ok_or(())?;
    if let Err(code) = commands::check(&command.words, command.input.len() as u64, command.seconds)
    {
        return Ok(refused(ChannelError::Answered {
            code,
            message: commands::refused(code).message,
        }));
    }
    let (printed, mut output) = mpsc::channel(4);
    let collect = async {
        let (mut stdout, mut stderr) = (Kept::default(), Kept::default());
        while let Some(event) = output.recv().await {
            match event {
                Event::Stdout(bytes) => stdout.add(&bytes),
                Event::Stderr(bytes) => stderr.add(&bytes),
                Event::Exited(_) => {}
            }
        }
        (stdout, stderr)
    };
    let (result, (stdout, stderr)) = tokio::join!(
        run(state, dialer, token, id, command, printed, cancel),
        collect
    );
    let mut answer = Map::new();
    show(&mut answer, "stdout", stdout);
    show(&mut answer, "stderr", stderr);
    Ok(match result {
        Ok(status) => {
            answer.insert("exitStatus".into(), json!(status));
            text(Value::Object(answer))
        }
        Err(mut failed) => {
            // What it said before it was ended often tells why.
            if answer.values().any(|value| *value != "")
                && let Some(Value::Object(content)) = &mut failed.structured_content
            {
                failed.content.push(rmcp::model::ContentBlock::text(
                    json!({"printedBefore":answer}).to_string(),
                ));
                content.insert("printedBefore".into(), Value::Object(answer));
            }
            failed
        }
    })
}

/// Adds what one stream printed: as text where it is text, else as base64 under another name,
/// and in either case the ends of it when it was too much.
fn show(answer: &mut Map<String, Value>, stream: &str, kept: Kept) {
    let cut = kept.is_cut();
    let printed = kept.printed();
    let (head, tail) = kept.ends();
    if cut {
        answer.insert("cut".into(), json!(true));
    }
    let words = if cut {
        whole_end(&head)
            .zip(whole_start(&tail))
            .map(|(head, tail)| {
                let missing = printed - (head.len() + tail.len()) as u64;
                format!("{head}\n[{missing} bytes left out]\n{tail}")
            })
    } else {
        String::from_utf8([head.as_slice(), &tail].concat()).ok()
    };
    match words {
        Some(words) => {
            answer.insert(stream.into(), json!(words));
        }
        None => {
            answer.insert(stream.into(), json!(""));
            // The start of a picture or an archive says what it is. Its end alone does not.
            let bytes = if cut { head } else { [head, tail].concat() };
            answer.insert(format!("{stream}Base64"), json!(STANDARD.encode(bytes)));
            answer.insert(format!("{stream}Bytes"), json!(printed));
        }
    }
}

/// The text of `bytes`, which may stop inside a character.
fn whole_end(bytes: &[u8]) -> Option<&str> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Some(text),
        Err(error) if error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()
        }
        Err(_) => None,
    }
}

/// The text of `bytes`, which may start inside a character.
fn whole_start(bytes: &[u8]) -> Option<&str> {
    let start = bytes
        .iter()
        .take(3)
        .take_while(|byte| **byte & 0xC0 == 0x80)
        .count();
    std::str::from_utf8(&bytes[start..]).ok()
}

#[cfg(test)]
mod tests {
    use super::super::Devices;
    use super::*;
    use crate::spec::FleetDeviceAccess;
    use tether_hub_link::lease::commands::MAX_INPUT_BYTES;

    fn devices(guest_commands: bool) -> Devices {
        let access = FleetDeviceAccess {
            guest_commands,
            ..FleetDeviceAccess::default()
        };
        Devices::new("http://127.0.0.1:1", "token", false, access).unwrap()
    }

    #[tokio::test]
    async fn the_tool_needs_its_switch_and_a_wrong_command_is_refused_before_the_hold() {
        let call = async |devices: &Devices, arguments: Value| {
            let mut arguments = arguments.as_object().unwrap().clone();
            arguments.insert("sessionId".into(), json!("A".repeat(43)));
            let result = devices
                .call(RUN_IN_GUEST, arguments, &CancellationToken::new())
                .await;
            result.map(|result| serde_json::to_string(&result).unwrap())
        };
        assert!(
            call(&devices(false), json!({"command":["id"]}))
                .await
                .is_err()
        );
        let devices = devices(true);
        for wrong in [
            json!({}),
            json!({"command":"id"}),
            json!({"command":["id",1]}),
            json!({"command":["id"],"seconds":"5"}),
            json!({"command":["id"],"stdin":5}),
            json!({"command":["id"],"device":"Test Pixel"}),
        ] {
            assert!(call(&devices, wrong.clone()).await.is_err(), "{wrong}");
        }
        for (wrong, code) in [
            (json!({"command":[]}), "no_terminal"),
            (json!({"command":["id"],"seconds":601}), "invalid_request"),
            (
                json!({"command":["cat"],"stdin":"x".repeat(MAX_INPUT_BYTES as usize + 1)}),
                "input_too_large",
            ),
        ] {
            let answer = call(&devices, wrong).await.unwrap();
            assert!(answer.contains(code), "{answer}");
        }
        let answer = call(&devices, json!({"command":["id"]})).await.unwrap();
        assert!(answer.contains("Connect to this device first."), "{answer}");
    }

    #[test]
    fn output_is_text_or_base64_and_says_when_it_was_cut() {
        let shown = |bytes: &[u8]| {
            let mut kept = Kept::default();
            kept.add(bytes);
            let mut answer = Map::new();
            show(&mut answer, "stdout", kept);
            Value::Object(answer)
        };
        assert_eq!(shown("grün\n".as_bytes()), json!({"stdout":"grün\n"}));
        assert_eq!(
            shown(b"\x89PNG\x00\xff"),
            json!({"stdout":"","stdoutBase64":STANDARD.encode(b"\x89PNG\x00\xff"),"stdoutBytes":6})
        );
        // Characters of two bytes, one off, so that both cuts fall inside one.
        let long = format!("a{}b", "ü".repeat(Kept::HALF * 2));
        let answer = shown(long.as_bytes());
        assert_eq!(answer["cut"], true);
        let text = answer["stdout"].as_str().unwrap();
        assert!(text.starts_with("aü") && text.ends_with("üb"));
        let missing = long.len() - (Kept::HALF - 1) - (Kept::HALF - 1);
        assert!(
            text.contains(&format!("\n[{missing} bytes left out]\n")),
            "{missing}"
        );
        let binary = shown(&vec![0xFF; Kept::HALF * 3]);
        assert_eq!(
            (&binary["cut"], &binary["stdoutBytes"]),
            (&json!(true), &json!(Kept::HALF * 3))
        );
        assert_eq!(
            STANDARD
                .decode(binary["stdoutBase64"].as_str().unwrap())
                .unwrap()
                .len(),
            Kept::HALF
        );
    }
}
