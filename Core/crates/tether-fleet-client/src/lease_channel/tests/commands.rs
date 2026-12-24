//! Commands from the client's side, against the Mac's own server and a shell made for the test.

use tether_hub_link::lease::commands::{
    Command, CommandDevice, MAX_INPUT_BYTES, NO_COMMANDS, NO_TERMINAL, Output,
};
use tokio::sync::mpsc;

use super::super::commands::{Event, Kept, Running};
use super::*;

/// A shell that knows a few words.
#[derive(Default)]
struct Shell {
    ended: Arc<AtomicBool>,
    asked: AtomicBool,
}

#[async_trait::async_trait]
impl CommandDevice for Shell {
    async fn run(
        &self,
        command: Command,
        output: mpsc::Sender<Output>,
        cancel: CancellationToken,
    ) -> Result<u8, Code> {
        self.asked.store(true, Ordering::SeqCst);
        if command.words[0] == "refuse" {
            return Err(Code::Declined);
        }
        let _ = output.send(Output::Started).await;
        match command.words[0].as_str() {
            "both" => {
                let _ = output.send(Output::Stdout(vec![0, 159, 146, 150])).await;
                let _ = output.send(Output::Stderr(b"why\n".to_vec())).await;
                Ok(7)
            }
            "cat" => {
                for chunk in command.input.chunks(16 * 1024) {
                    let _ = output.send(Output::Stdout(chunk.to_vec())).await;
                }
                Ok(0)
            }
            "slow" => Err(Code::CommandTimedOut),
            _ => {
                cancel.cancelled().await;
                self.ended.store(true, Ordering::SeqCst);
                Err(Code::Ended)
            }
        }
    }
}

struct Emulator(Arc<Shell>);

#[async_trait::async_trait]
impl LeaseDevice for Emulator {
    async fn run(&self, _operation: DeviceOperation, _cancel: CancellationToken) -> Outcome {
        Code::Unsupported.into()
    }

    fn commands(&self) -> Option<Arc<dyn CommandDevice>> {
        Some(self.0.clone())
    }
}

fn emulator(folder: &Path, allow: Vec<Feature>) -> (LeaseChannel, Arc<Shell>, CancellationToken) {
    let shell = Arc::new(Shell::default());
    let hold = CancellationToken::new();
    let channel = Arc::new(Channel {
        store: Store::new(folder.join("lease"), Arc::new(|_: &Path| Ok(u64::MAX / 4))),
        device: Some(Arc::new(Emulator(shell.clone()))),
        allow: vec![Feature::Commands],
        pool_ports: None,
        cancel: hold.clone(),
        stall: Duration::from_secs(5),
        operations: Default::default(),
        working: Duration::from_millis(50),
        installs: Default::default(),
        on_device: Default::default(),
        markers: HoldMarkers::begin(&folder.join("lease"), "device").unwrap(),
        ports: None,
        adb: None,
        activity: Default::default(),
        transfers: Arc::new(tokio::sync::Semaphore::new(MAX_STREAMS)),
    });
    let (mac, client) = tokio::io::duplex(1 << 20);
    tokio::spawn(async move {
        let mut tasks = tokio::task::JoinSet::new();
        server::serve(mac, channel, &mut tasks).await;
        while tasks.join_next().await.is_some() {}
    });
    (LeaseChannel::on(client, allow), shell, hold)
}

fn words(line: &str) -> Vec<String> {
    line.split(' ').map(str::to_owned).collect()
}

/// Everything until the end: standard output, standard error and how it ended.
async fn all(running: &mut Running) -> (Vec<u8>, Vec<u8>, Result<u8, ChannelError>) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    loop {
        match running.next().await {
            Ok(Event::Stdout(bytes)) => out.extend(bytes),
            Ok(Event::Stderr(bytes)) => err.extend(bytes),
            Ok(Event::Exited(status)) => return (out, err, Ok(status)),
            Err(error) => return (out, err, Err(error)),
        }
    }
}

#[tokio::test]
async fn both_streams_arrive_byte_for_byte_with_the_exit_status() {
    let folder = tempfile::tempdir().unwrap();
    let (channel, _, _) = emulator(folder.path(), vec![Feature::Commands]);
    let mut running = channel.command(words("both"), b"", 60).await.unwrap();
    let (out, err, status) = all(&mut running).await;
    assert_eq!(out, [0, 159, 146, 150]);
    assert_eq!(err, b"why\n");
    assert_eq!(status.unwrap(), 7);
}

#[tokio::test]
async fn a_command_reads_its_input_whole() {
    let folder = tempfile::tempdir().unwrap();
    let (channel, _, _) = emulator(folder.path(), vec![Feature::Commands]);
    let input: Vec<u8> = (0..300_000_u32).map(|n| (n % 251) as u8).collect();
    let mut running = channel.command(words("cat"), &input, 60).await.unwrap();
    let (out, _, status) = all(&mut running).await;
    assert_eq!(status.unwrap(), 0);
    assert!(out == input, "the input came back changed");
}

#[tokio::test]
async fn what_cannot_run_is_refused_before_anything_is_sent() {
    let folder = tempfile::tempdir().unwrap();
    let (channel, shell, _) = emulator(folder.path(), vec![Feature::Commands]);
    let refused = async |words: Vec<String>, input: &[u8], seconds| match channel
        .command(words, input, seconds)
        .await
    {
        Err(ChannelError::Answered { code, message }) => (code, message),
        _ => panic!("expected a refusal"),
    };
    let none = refused(Vec::new(), b"", 60).await;
    assert_eq!(none, (Code::NoTerminal, NO_TERMINAL.to_owned()));
    assert_eq!(refused(words("ls"), b"", 601).await.0, Code::InvalidRequest);
    let large = vec![0; MAX_INPUT_BYTES as usize + 1];
    assert_eq!(
        refused(words("cat"), &large, 60).await.0,
        Code::InputTooLarge
    );
    // Allowed by its length, but six times as long as JSON.
    let escaped = vec!["ls".to_owned(), "\u{1}".repeat(20 * 1024)];
    assert_eq!(refused(escaped, b"", 60).await.0, Code::InvalidRequest);
    assert!(!shell.asked.load(Ordering::SeqCst));

    // A hub or a Mac from before commands does not list them.
    let (older, shell, _) = emulator(folder.path(), vec![Feature::Files]);
    match older.command(words("ls"), b"", 60).await {
        Err(ChannelError::Answered { code, message }) => {
            assert_eq!((code, message.as_str()), (Code::NotAllowed, NO_COMMANDS));
        }
        _ => panic!("expected a refusal"),
    }
    assert!(!shell.asked.load(Ordering::SeqCst));
}

#[tokio::test]
async fn a_denied_approval_and_a_reached_limit_say_so() {
    let folder = tempfile::tempdir().unwrap();
    let (channel, _, _) = emulator(folder.path(), vec![Feature::Commands]);
    assert!(matches!(
        channel.command(words("refuse"), b"", 60).await,
        Err(ChannelError::Answered {
            code: Code::Declined,
            ..
        })
    ));
    let mut running = channel.command(words("slow"), b"", 1).await.unwrap();
    let (_, _, ended) = all(&mut running).await;
    assert!(matches!(
        ended,
        Err(ChannelError::Answered {
            code: Code::CommandTimedOut,
            ..
        })
    ));
}

#[tokio::test]
async fn dropping_a_command_ends_it_in_the_emulator() {
    let folder = tempfile::tempdir().unwrap();
    let (channel, shell, _) = emulator(folder.path(), vec![Feature::Commands]);
    let running = channel.command(words("wait"), b"", 60).await.unwrap();
    assert!(!shell.ended.load(Ordering::SeqCst));
    drop(running);
    for _ in 0..600 {
        if shell.ended.load(Ordering::SeqCst) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the command goes on");
}

#[tokio::test]
async fn a_hold_that_ends_in_the_middle_ends_the_command() {
    let folder = tempfile::tempdir().unwrap();
    let (channel, shell, hold) = emulator(folder.path(), vec![Feature::Commands]);
    let mut running = channel.command(words("wait"), b"", 60).await.unwrap();
    hold.cancel();
    // The Mac may still say that it ended, or only close the channel. It is never a success.
    let (_, _, ended) = all(&mut running).await;
    assert!(ended.is_err());
    for _ in 0..600 {
        if shell.ended.load(Ordering::SeqCst) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the command goes on");
}

#[tokio::test]
async fn a_channel_that_ends_without_a_word_leaves_the_outcome_unknown() {
    let (mac, client) = tokio::io::duplex(1 << 20);
    tokio::spawn(async move {
        let _ = tokio::time::timeout(
            Duration::from_millis(100),
            mux::accept(mac.compat(), |_stream| {}),
        )
        .await;
    });
    let channel = LeaseChannel::on(client, vec![Feature::Commands]);
    assert!(matches!(
        channel.command(words("ls"), b"", 60).await,
        Err(ChannelError::CommandUnknown)
    ));
}

#[test]
fn a_long_output_keeps_its_start_and_its_end() {
    let mut short = Kept::default();
    short.add(b"one ");
    short.add(b"two");
    assert!(!short.is_cut());
    assert_eq!(short.ends(), (b"one two".to_vec(), Vec::new()));

    let mut whole = Kept::default();
    let bytes: Vec<u8> = (0..2 * Kept::HALF).map(|n| (n % 251) as u8).collect();
    for chunk in bytes.chunks(1000) {
        whole.add(chunk);
    }
    assert!(!whole.is_cut());
    let (head, tail) = whole.ends();
    assert!([head, tail].concat() == bytes);

    let mut long = Kept::default();
    long.add(&vec![b'a'; Kept::HALF]);
    long.add(&vec![b'b'; 10 * Kept::HALF]);
    long.add(b"end");
    assert!(long.is_cut());
    assert_eq!(long.printed(), 11 * Kept::HALF as u64 + 3);
    let (head, tail) = long.ends();
    assert_eq!((head.len(), tail.len()), (Kept::HALF, Kept::HALF));
    assert!(head.iter().all(|byte| *byte == b'a'));
    assert!(tail.ends_with(b"bend"));
}
