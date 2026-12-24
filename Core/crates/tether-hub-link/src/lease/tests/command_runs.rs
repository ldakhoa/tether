//! Commands on the channel, against a shell made for the test.

use super::super::commands::{Command, CommandDevice, Ending, Frame, MAX_INPUT_BYTES, Output};
use super::*;

/// What the test's shell does with every command.
#[derive(Clone)]
enum Does {
    Refuse(Code),
    /// Prints and ends with this status.
    Print(Vec<Output>, u8),
    /// Runs until it is cancelled.
    Wait,
    /// Is lost once it runs.
    Lose,
}

struct Shell {
    does: Does,
    seen: Mutex<Vec<Command>>,
    ended: Arc<tokio::sync::Notify>,
}

/// A device with a shell, or without one, as a simulator.
struct Emulator(Option<Arc<Shell>>);

#[async_trait::async_trait]
impl LeaseDevice for Emulator {
    async fn run(&self, _: DeviceOperation, _: CancellationToken) -> Outcome {
        Code::Unsupported.into()
    }

    fn commands(&self) -> Option<Arc<dyn CommandDevice>> {
        Some(self.0.clone()?)
    }
}

#[async_trait::async_trait]
impl CommandDevice for Shell {
    async fn run(
        &self,
        command: Command,
        output: tokio::sync::mpsc::Sender<Output>,
        cancel: CancellationToken,
    ) -> Result<u8, Code> {
        self.seen.lock().unwrap().push(command);
        if let Does::Refuse(code) = self.does {
            return Err(code);
        }
        let _ = output.send(Output::Started).await;
        match &self.does {
            Does::Print(printed, status) => {
                for piece in printed {
                    let _ = output.send(piece.clone()).await;
                }
                Ok(*status)
            }
            Does::Wait => {
                cancel.cancelled().await;
                self.ended.notify_one();
                Err(Code::Ended)
            }
            _ => Err(Code::CommandLost),
        }
    }
}

async fn emulator(does: Does) -> (Fixture, Arc<Shell>) {
    let shell = Arc::new(Shell {
        does,
        seen: Mutex::default(),
        ended: Default::default(),
    });
    let device = Arc::new(Emulator(Some(shell.clone())));
    let fixture = fixture(Some(device), vec![Feature::Commands], STALL).await;
    (fixture, shell)
}

fn run(words: &[&str], input: u64) -> Head {
    Head::Run {
        words: words.iter().map(|word| (*word).into()).collect(),
        input,
        seconds: 60,
    }
}

/// The stream with the answer that says whether the command runs, or that its input may come.
async fn ask(opener: &mux::Opener, head: Head) -> (mux::Stream, Answer) {
    let (mut stream, mut answer) = super::ask(opener, head).await;
    while answer.code == Code::Working {
        answer = data::receive_head(&mut stream, STALL).await.unwrap();
    }
    (stream, answer)
}

/// Everything up to the end of the command, without the signs of life.
async fn frames(stream: &mut mux::Stream) -> (Vec<Frame>, Ending) {
    let mut frames = Vec::new();
    loop {
        match Frame::read(stream).await.unwrap() {
            Frame::Alive => {}
            Frame::Ended(ending) => return (frames, ending),
            frame => frames.push(frame),
        }
    }
}

#[tokio::test]
async fn a_command_gives_both_outputs_byte_for_byte_and_its_status() {
    let binary: Vec<u8> = (0..200_000u32).map(|at| at as u8).collect();
    let (fixture, shell) = emulator(Does::Print(
        vec![
            Output::Stdout(binary.clone()),
            Output::Stderr(b"\0\xff".to_vec()),
        ],
        3,
    ))
    .await;
    let (mut stream, answer) = ask(&fixture.opener, run(&["ls", "a b", "$HOME"], 0)).await;
    assert_eq!(answer.code, Code::Ok);
    let (frames, ending) = frames(&mut stream).await;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    for frame in frames {
        match frame {
            Frame::Stdout(bytes) => stdout.extend(bytes),
            Frame::Stderr(bytes) => stderr.extend(bytes),
            other => panic!("{other:?}"),
        }
    }
    assert!(stdout == binary);
    assert_eq!(stderr, b"\0\xff");
    assert_eq!((ending.code, ending.status), (Code::Ok, Some(3)));
    assert_eq!(shell.seen.lock().unwrap()[0].words, ["ls", "a b", "$HOME"]);
}

#[tokio::test]
async fn a_command_reads_its_whole_input_or_does_not_run() {
    let (fixture, shell) = emulator(Does::Print(Vec::new(), 0)).await;
    let input = vec![7u8; 100_000];
    let (mut stream, answer) = ask(&fixture.opener, run(&["cat"], input.len() as u64)).await;
    assert_eq!(answer.code, Code::Ready);
    let mut writer = DataWriter::new(&mut stream);
    writer.write(&input).await.unwrap();
    writer.finish().await.unwrap();
    let mut answer: Answer = data::receive_head(&mut stream, STALL).await.unwrap();
    while answer.code == Code::Working {
        answer = data::receive_head(&mut stream, STALL).await.unwrap();
    }
    assert_eq!(answer.code, Code::Ok);
    assert_eq!(frames(&mut stream).await.1.status, Some(0));
    assert!(shell.seen.lock().unwrap()[0].input == input);
    // Less than it declared.
    let (mut stream, _) = ask(&fixture.opener, run(&["cat"], 10)).await;
    let mut writer = DataWriter::new(&mut stream);
    writer.write(b"short").await.unwrap();
    writer.finish().await.unwrap();
    let answer: Answer = data::receive_head(&mut stream, STALL).await.unwrap();
    assert_eq!(answer.code, Code::InvalidRequest);
    let (_, answer) = ask(&fixture.opener, run(&["cat"], MAX_INPUT_BYTES + 1)).await;
    assert_eq!(answer.code, Code::InputTooLarge);
    assert_eq!(shell.seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn what_is_no_command_is_refused_before_it_reaches_the_device() {
    let (fixture, shell) = emulator(Does::Print(Vec::new(), 0)).await;
    let (_, answer) = ask(&fixture.opener, run(&[], 0)).await;
    assert_eq!(answer.code, Code::NoTerminal);
    assert!(answer.message.contains("Interactive terminals"));
    let long = "x".repeat(commands::MAX_COMMAND_BYTES + 1);
    let many = vec!["x"; commands::MAX_WORDS + 1];
    let refused: [&[&str]; 4] = [&[""], &["a\0b"], &[&long], &many];
    for words in refused {
        let (_, answer) = ask(&fixture.opener, run(words, 0)).await;
        assert_eq!(answer.code, Code::InvalidRequest);
    }
    for seconds in [0, commands::MAX_SECONDS + 1] {
        let head = Head::Run {
            words: vec!["ls".into()],
            input: 0,
            seconds,
        };
        assert_eq!(
            ask(&fixture.opener, head).await.1.code,
            Code::InvalidRequest
        );
    }
    assert!(shell.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_simulator_and_a_channel_without_commands_say_what_to_use() {
    let device: Arc<dyn LeaseDevice> = Arc::new(Emulator(None));
    let simulator = fixture(Some(device.clone()), vec![Feature::Commands], STALL).await;
    let (_, answer) = ask(&simulator.opener, run(&["ls"], 0)).await;
    assert_eq!(answer.code, Code::Unsupported);
    assert_eq!(answer.message, commands::ONLY_EMULATORS);
    let without = fixture(Some(device), files(), STALL).await;
    let (_, answer) = ask(&without.opener, run(&["ls"], 0)).await;
    assert_eq!(answer.code, Code::NotAllowed);
    assert_eq!(answer.message, commands::NO_COMMANDS);
}

#[tokio::test]
async fn an_emulator_that_stays_and_a_short_disk_say_what_to_do() {
    for (code, message, says) in [
        (
            Code::OnlyDisposable,
            commands::ONLY_DISPOSABLE,
            "tether-fleet device connect NAME --platform android --capabilities single_use --boot --allow-guest-commands",
        ),
        (
            Code::InsufficientDisk,
            crate::agent::INSUFFICIENT_DISK,
            "insufficient_disk: ",
        ),
    ] {
        let (fixture, _) = emulator(Does::Refuse(code)).await;
        let (_, answer) = ask(&fixture.opener, run(&["ls"], 0)).await;
        assert_eq!((answer.code, answer.message.as_str()), (code, message));
        assert!(message.contains(says), "{message}");
    }
    assert!(commands::NO_COMMANDS.contains("--capabilities single_use"));
    let word = |code: Code| serde_json::to_value(code).unwrap();
    assert_eq!(word(Code::OnlyDisposable), "only_disposable");
    assert_eq!(word(Code::InsufficientDisk), "insufficient_disk");
}

#[tokio::test]
async fn a_refusal_and_a_lost_command_are_told_apart() {
    let (fixture, _) = emulator(Does::Refuse(Code::NeedsApproval)).await;
    let (_, answer) = ask(&fixture.opener, run(&["ls"], 0)).await;
    assert_eq!(answer.code, Code::NeedsApproval);
    let (fixture, _) = emulator(Does::Lose).await;
    let (mut stream, answer) = ask(&fixture.opener, run(&["reboot"], 0)).await;
    assert_eq!(answer.code, Code::Ok);
    let (_, ending) = frames(&mut stream).await;
    assert_eq!((ending.code, ending.status), (Code::CommandLost, None));
}

#[tokio::test]
async fn a_client_that_leaves_ends_its_command_and_frees_the_device() {
    let (fixture, shell) = emulator(Does::Wait).await;
    let (mut stream, answer) = ask(&fixture.opener, run(&["sleep", "600"], 0)).await;
    assert_eq!(answer.code, Code::Ok);
    // It says that it still runs.
    assert_eq!(Frame::read(&mut stream).await.unwrap(), Frame::Alive);
    let (_, answer) = ask(&fixture.opener, run(&["ls"], 0)).await;
    assert_eq!(answer.code, Code::Busy);
    drop(stream);
    tokio::time::timeout(Duration::from_secs(60), shell.ended.notified())
        .await
        .expect("the command ends");
    tokio::time::timeout(Duration::from_secs(60), async {
        while ask(&fixture.opener, run(&["ls"], 0)).await.1.code == Code::Busy {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the next command runs");
}

#[tokio::test]
async fn the_end_of_the_hold_ends_a_command() {
    let (fixture, shell) = emulator(Does::Wait).await;
    let (_stream, answer) = ask(&fixture.opener, run(&["sleep", "600"], 0)).await;
    assert_eq!(answer.code, Code::Ok);
    fixture.cancel.cancel();
    tokio::time::timeout(Duration::from_secs(60), shell.ended.notified())
        .await
        .expect("the command ends");
}
