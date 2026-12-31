//! A container engine, asked through its own `docker` program: separate arguments, never a shell,
//! nothing from this process's environment that could name another engine, a time limit on every
//! call and a limit on what is read of its answer.
//!
//! The engine has to be this machine's: the room a worker counts and the kernel it looks at are
//! this machine's too, and an engine somewhere else gives whoever can reach it root there.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::time::timeout;

use crate::HostError;

/// The most that is read of an answer; the list of a thousand containers is smaller.
const LARGEST_ANSWER: usize = 512 * 1024;
/// The most that is read of what went wrong.
const LARGEST_COMPLAINT: usize = 16 * 1024;
/// A question to an engine that works is answered in well under a second.
pub const ASK: Duration = Duration::from_secs(20);

const NOT_THIS_MACHINE: &str = "The container engine has to run on this machine, behind a socket \
     such as unix:///run/docker.sock. Choose it with docker context use.";

fn is_socket(host: &str) -> bool {
    host.strip_prefix("unix://")
        .is_some_and(|path| path.starts_with('/') && !path.contains(char::is_control))
}

/// What an engine says about itself.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct About {
    /// `linux`.
    #[serde(rename = "OSType")]
    pub os: String,
    pub kernel_version: String,
    /// Where the local engine keeps its volumes.
    #[serde(rename = "DockerRootDir")]
    pub root: PathBuf,
    /// `name=apparmor`, `name=rootless`, …
    pub security_options: Vec<String>,
}

impl About {
    /// An engine without root cannot give a container the devices Android needs.
    pub fn is_rootless(&self) -> bool {
        self.security_options
            .iter()
            .any(|option| option.split(',').any(|part| part == "name=rootless"))
    }
}

/// Why the engine did not do something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// There is no such container, network, volume or image.
    Missing,
    /// It says so in its own words, shortened and without paths.
    Said(String),
}

/// The engine of one machine.
#[derive(Debug, Clone)]
pub struct Engine {
    program: PathBuf,
    #[cfg(test)]
    fixture: Option<PathBuf>,
    /// Where `docker` finds its contexts.
    home: Option<PathBuf>,
    /// Once verified, stay on this socket even if the user switches Docker contexts.
    socket: Option<String>,
}

impl Engine {
    pub fn new(program: PathBuf, home: Option<PathBuf>) -> Self {
        Self {
            program,
            #[cfg(test)]
            fixture: None,
            home,
            socket: None,
        }
    }

    /// Read the fixture as input to an installed interpreter. On Linux, a
    /// concurrent fork can briefly keep the writer open and prevent exec.
    #[cfg(test)]
    pub(crate) fn fixture(folder: &std::path::Path, script: &str) -> Self {
        let path = folder.join("docker");
        write_program(&path, script);
        Self {
            fixture: Some(path),
            ..Self::new("/bin/sh".into(), Some(folder.to_owned()))
        }
    }

    /// The `docker` of this machine: from `PATH`, else where its packages put it.
    pub fn find() -> Result<Self, HostError> {
        let folders = std::env::var_os("PATH").unwrap_or_default();
        let program = std::env::split_paths(&folders)
            .filter(|folder| folder.is_absolute())
            .chain(["/usr/bin", "/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from))
            .map(|folder| folder.join("docker"))
            .find(|program| program.is_file())
            .ok_or_else(|| {
                HostError::Setup(
                    "There is no docker program on this machine. Install Docker Engine.".into(),
                )
            })?;
        let home = std::env::var_os("HOME").map(PathBuf::from);
        Ok(Self::new(program, home))
    }

    pub(crate) fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(&self.program);
        #[cfg(test)]
        if let Some(path) = &self.fixture {
            command.arg(path);
        }
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("LANG", "C");
        if let Some(home) = &self.home {
            command.env("HOME", home);
        }
        if let Some(socket) = &self.socket {
            command.env("DOCKER_HOST", socket);
        }
        command
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // A Ctrl-C meant for the worker does not end a call halfway.
            .process_group(0)
            .kill_on_drop(true);
        command
    }

    /// Runs one command and gives what it printed. The outer error is a machine without a working
    /// engine, the inner one what the engine refused.
    pub async fn call(
        &self,
        arguments: &[&str],
        limit: Duration,
    ) -> Result<Result<String, Refused>, HostError> {
        let mut child = self.command(arguments).spawn().map_err(|error| {
            HostError::Setup(format!("Could not start docker: {}.", error.kind()))
        })?;
        let (out, complaint) = (child.stdout.take(), child.stderr.take());
        let work = async {
            let (out, complaint) = tokio::join!(
                read(out, LARGEST_ANSWER),
                read(complaint, LARGEST_COMPLAINT)
            );
            Ok::<_, std::io::Error>((out?, complaint?, child.wait().await?))
        };
        let what = arguments.first().copied().unwrap_or("docker");
        let (out, complaint, status) = timeout(limit, work)
            .await
            .map_err(|_| HostError::TimedOut(format!("the container engine ({what})")))??;
        if out.len() > LARGEST_ANSWER {
            return Err(HostError::OutputTooLarge(LARGEST_ANSWER));
        }
        if status.success() {
            return Ok(Ok(String::from_utf8_lossy(&out).trim().to_owned()));
        }
        let complaint = String::from_utf8_lossy(&complaint);
        match unreachable(&complaint) {
            Some(why) => Err(HostError::Setup(why.into())),
            None => Ok(Err(refusal(&complaint))),
        }
    }

    /// The same for something that has to work.
    pub async fn run(&self, arguments: &[&str], limit: Duration) -> Result<String, HostError> {
        self.call(arguments, limit).await?.map_err(|refused| {
            let what = arguments.iter().take(2).copied().collect::<Vec<_>>();
            HostError::Setup(match refused {
                Refused::Missing => format!(
                    "The container engine has nothing by that name ({}).",
                    what.join(" ")
                ),
                Refused::Said(words) => format!("The container engine refused: {words}"),
            })
        })
    }

    /// New work and recovery both resolve the context before touching a device.
    pub(crate) async fn local(&self) -> Result<Self, HostError> {
        if self.socket.is_some() {
            return Ok(self.clone());
        }
        let socket = self.host().await?;
        if !is_socket(&socket) {
            return Err(HostError::Setup(NOT_THIS_MACHINE.into()));
        }
        Ok(Self {
            socket: Some(socket),
            ..self.clone()
        })
    }

    /// Asks the engine about itself, and refuses one that cannot run Android or is not this
    /// machine's.
    pub async fn about(&self) -> Result<About, HostError> {
        let local = self.local().await?;
        let text = local.run(&["info", "--format", "{{json .}}"], ASK).await?;
        let about: About = serde_json::from_str(&text).map_err(|_| {
            HostError::Setup("The container engine's answer about itself is not readable.".into())
        })?;
        if about.os != "linux" {
            return Err(HostError::Setup(format!(
                "The container engine runs {} containers. Android needs one that runs Linux \
                 containers.",
                if about.os.is_empty() {
                    "other"
                } else {
                    &about.os
                }
            )));
        }
        if about.is_rootless() {
            return Err(HostError::Setup(
                "The container engine runs without root, which cannot start Android.".into(),
            ));
        }
        Ok(about)
    }

    /// The address behind the context this account uses.
    async fn host(&self) -> Result<String, HostError> {
        let format = "{{.Endpoints.docker.Host}}";
        self.run(&["context", "inspect", "--format", format], ASK)
            .await
    }
}

/// Reads up to one byte more than `most`, so that the caller sees that there was more.
async fn read(from: Option<impl AsyncRead + Unpin>, most: usize) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if let Some(from) = from {
        from.take(most as u64 + 1).read_to_end(&mut bytes).await?;
    }
    Ok(bytes)
}

/// The words for an engine that is not there or does not let this account in.
fn unreachable(complaint: &str) -> Option<&'static str> {
    let text = complaint.to_ascii_lowercase();
    if text.contains("permission denied") && text.contains("connect") {
        Some(
            "This account may not use the container engine. Whoever may use it is root on its \
             machine, so give the worker's account that right only on purpose.",
        )
    } else if [
        "cannot connect to the docker daemon",
        "failed to connect to the docker",
        "error during connect",
    ]
    .iter()
    .any(|words| text.contains(words))
    {
        Some("The container engine does not answer. Start it and try again.")
    } else {
        None
    }
}

fn refusal(complaint: &str) -> Refused {
    let line = complaint
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("it gave no reason");
    let line = line
        .strip_prefix("Error response from daemon: ")
        .or_else(|| line.strip_prefix("Error: "))
        .unwrap_or(line);
    let lower = line.to_ascii_lowercase();
    if lower.starts_with("no such ")
        || lower.starts_with("could not find the file ")
        || (lower.starts_with("network ") && lower.ends_with(" not found"))
        || (lower.starts_with("get ") && lower.contains("no such volume"))
    {
        return Refused::Missing;
    }
    if lower.contains("no space left on device") {
        return Refused::Said("its disk is full.".into());
    }
    let words = line
        .split_whitespace()
        .map(|word| if word.contains('/') { "…" } else { word })
        .collect::<Vec<_>>()
        .join(" ");
    let mut short = words
        .chars()
        .filter(|letter| !letter.is_control())
        .take(200)
        .collect::<String>();
    if !short.ends_with('.') {
        short.push('.');
    }
    Refused::Said(short)
}

/// Whether the kernel of this machine has the driver Android's processes talk through, from the
/// text of `/proc/filesystems`.
pub fn has_binder(filesystems: &str) -> bool {
    filesystems
        .lines()
        .any(|line| line.split_whitespace().next_back() == Some("binder"))
}

/// The same for the engine's machine, when that has this one's kernel. `None` for an engine in a
/// virtual machine: only a container could tell.
pub fn engine_binder(about: &About) -> Option<bool> {
    let read = |path: &str| std::fs::read_to_string(path).ok();
    let kernel = read("/proc/sys/kernel/osrelease")?;
    let filesystems = read("/proc/filesystems")?;
    (kernel.trim() == about.kernel_version).then(|| has_binder(&filesystems))
}

/// Writes a program that a test starts right away. A child process writes it: were the file open
/// for writing in the test process, a program that another test starts at that moment could
/// inherit the descriptor, and Linux refuses to run a file that is still open for writing.
#[cfg(test)]
pub(crate) fn write_program(path: &std::path::Path, text: &str) {
    let written = std::process::Command::new("/bin/sh")
        .args(["-c", r#"printf %s "$2" > "$1" && chmod 700 "$1""#, "sh"])
        .arg(path)
        .arg(text)
        .status()
        .unwrap();
    assert!(written.success(), "{written}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_fork_can_still_have_the_fixture_open_for_writing() {
        let folder = tempfile::tempdir().unwrap();
        let asked = Engine::fixture(folder.path(), "echo \"$1\"");
        // Another test can fork during the write. Hold the same kind of
        // descriptor until the command exits to make the overlap deterministic.
        let _writer = std::fs::OpenOptions::new()
            .write(true)
            .open(folder.path().join("docker"))
            .unwrap();
        assert_eq!(asked.run(&["version"], ASK).await.unwrap(), "version");
    }

    #[tokio::test]
    async fn arguments_stay_apart_and_the_environment_names_no_other_engine() {
        let folder = tempfile::tempdir().unwrap();
        let asked = Engine::fixture(
            folder.path(),
            "for each in \"$@\"; do echo \"[$each]\"; done",
        );
        assert_eq!(
            asked
                .run(&["ps", "--filter", "label=a b;id"], ASK)
                .await
                .unwrap(),
            "[ps]\n[--filter]\n[label=a b;id]"
        );
        // Cargo gives this test variables of its own; the program sees none of them.
        assert!(std::env::vars_os().any(|(name, _)| name == "CARGO_MANIFEST_DIR"));
        let folder = tempfile::tempdir().unwrap();
        let seen = Engine::fixture(folder.path(), "env | cut -d= -f1");
        for name in seen.run(&["info"], ASK).await.unwrap().lines() {
            assert!(
                ["HOME", "LANG", "PATH", "PWD", "SHLVL", "_"].contains(&name),
                "{name}"
            );
        }
    }

    #[tokio::test]
    async fn a_worker_keeps_the_socket_it_checked() {
        let folder = tempfile::tempdir().unwrap();
        let program = Engine::fixture(
            folder.path(),
            r#"case $1 in
            context) cat "$HOME/context";;
            *) echo "$DOCKER_HOST";;
        esac"#,
        );
        let context = folder.path().join("context");
        std::fs::write(&context, "unix:///run/docker.sock").unwrap();
        let checked = program.local().await.unwrap();
        std::fs::write(&context, "ssh://somewhere.invalid").unwrap();
        assert!(program.local().await.is_err());
        assert_eq!(
            checked.run(&["info"], ASK).await.unwrap(),
            "unix:///run/docker.sock"
        );
    }

    #[tokio::test]
    async fn an_engine_that_hangs_or_talks_without_end_holds_nobody_up() {
        let folder = tempfile::tempdir().unwrap();
        let silent = Engine::fixture(folder.path(), "exec sleep 60");
        let error = silent.run(&["info"], Duration::from_millis(300)).await;
        assert!(matches!(error, Err(HostError::TimedOut(_))), "{error:?}");
        let folder = tempfile::tempdir().unwrap();
        let endless = Engine::fixture(folder.path(), "exec yes");
        let error = endless.run(&["info"], ASK).await;
        assert!(
            matches!(error, Err(HostError::OutputTooLarge(_))),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn an_engine_that_cannot_run_android_says_why() {
        let info = |answer: &str| {
            format!(
                "case $1 in context) echo unix:///run/docker.sock;; info) echo '{answer}';; esac"
            )
        };
        let good = r#"{"OSType":"linux","KernelVersion":"6.8.0","SecurityOptions":["name=apparmor"],"Extra":1}"#;
        for (script, said) in [
            (info(good), None),
            (info(r#"{"OSType":"windows"}"#), Some("runs windows containers")),
            (
                info(r#"{"OSType":"linux","SecurityOptions":["name=seccomp,profile=builtin","name=rootless"]}"#),
                Some("without root"),
            ),
            (info("nonsense"), Some("not readable")),
            ("echo ssh://ci@example.com".into(), Some("has to run on this machine")),
            (
                "echo 'Cannot connect to the Docker daemon at unix:///x. Is the docker daemon running?' >&2; exit 1".into(),
                Some("does not answer"),
            ),
            (
                "echo 'permission denied while trying to connect to the docker API' >&2; exit 1".into(),
                Some("may not use the container engine"),
            ),
        ] {
            let folder = tempfile::tempdir().unwrap();
            let answer = Engine::fixture(folder.path(), &script).about().await;
            match said {
                None => assert_eq!(answer.unwrap().kernel_version, "6.8.0"),
                Some(said) => {
                    let error = answer.unwrap_err().to_string();
                    assert!(error.contains(said), "{error}");
                }
            }
        }
    }

    #[test]
    fn a_refusal_is_short_and_names_no_path() {
        for gone in [
            "Error response from daemon: No such container: tether",
            "Error: No such volume: tether",
            "Error response from daemon: get tether: no such volume",
            "Error response from daemon: network tether not found",
        ] {
            assert_eq!(refusal(gone), Refused::Missing, "{gone}");
        }
        assert_eq!(
            refusal("\nError response from daemon: mount /srv/secret/place: denied\nmore"),
            Refused::Said("mount … denied.".into())
        );
        assert_eq!(
            refusal("Error response from daemon: write /var/lib/x: no space left on device"),
            Refused::Said("its disk is full.".into())
        );
    }

    #[test]
    fn binder_is_found_by_its_whole_name() {
        assert!(has_binder("nodev\tsysfs\nnodev\tbinder\n\text4\n"));
        assert!(!has_binder("nodev\tsysfs\nnodev\tbinderlike\n"));
        assert!(!has_binder(""));
    }
}
