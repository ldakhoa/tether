//! A model's program as a child process that Tether owns: started with a bare environment in an
//! empty folder of its own, talked to in lines over stdin and stdout, and stopped with everything
//! it started when the goal ends.
//!
//! The process gets a process group of its own, and dropping [`ModelProcess`] kills that group.
//! Should the server itself die first, the program's stdin closes, and each of the programs
//! Tether drives exits when its input ends.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::mpsc;

/// The environment variables a program keeps; everything else (an agent's own variables
/// included) is left out, so the program runs as if started fresh by the person.
const KEPT_ENVIRONMENT: [&str; 5] = ["USER", "LOGNAME", "TMPDIR", "LANG", "SHELL"];

/// How much of the program's error output is kept, for the message when it stops.
const STDERR_KEPT: usize = 4_000;

/// The longest line read from the program; a longer one ends the conversation.
const LONGEST_LINE: usize = 8 * 1024 * 1024;

pub struct ModelProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<Result<String, String>>,
    stderr: Arc<Mutex<VecDeque<u8>>>,
    stderr_reader: Option<tokio::task::JoinHandle<()>>,
    group: Option<i32>,
    folder: PathBuf,
}

impl ModelProcess {
    /// Starts `program` with `arguments` in a new empty folder, with `HOME` set to `home`.
    pub fn spawn(program: &Path, arguments: &[String], home: &Path) -> Result<Self, String> {
        let folder =
            std::env::temp_dir().join(format!("tether-goal-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&folder)
            .map_err(|error| format!("could not make an empty folder for it: {error}"))?;
        let mut command = Command::new(program);
        command
            .args(arguments)
            .current_dir(&folder)
            .env_clear()
            .env("HOME", home)
            .env("PATH", search_path(program))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for key in KEPT_ENVIRONMENT {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        #[cfg(unix)]
        command.process_group(0);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                std::fs::remove_dir_all(&folder).ok();
                return Err(format!("could not start {}: {error}", program.display()));
            }
        };
        let group = child.id().and_then(|id| i32::try_from(id).ok());
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr_pipe = child.stderr.take().expect("stderr is piped");
        let (sender, lines) = mpsc::channel(256);
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut line = Vec::new();
            loop {
                line.clear();
                match (&mut reader)
                    .take(LONGEST_LINE as u64 + 1)
                    .read_until(b'\n', &mut line)
                    .await
                {
                    Ok(0) => break,
                    Ok(_) if line.len() > LONGEST_LINE => {
                        let _ = sender
                            .send(Err(format!(
                                "it wrote a line longer than {LONGEST_LINE} bytes"
                            )))
                            .await;
                        break;
                    }
                    Ok(_) => {
                        let text = String::from_utf8_lossy(&line)
                            .trim_end_matches(['\n', '\r'])
                            .to_owned();
                        if sender.send(Ok(text)).await.is_err() {
                            break;
                        }
                    }
                    Err(error) => {
                        let _ = sender
                            .send(Err(format!("reading its output failed: {error}")))
                            .await;
                        break;
                    }
                }
            }
        });
        let stderr = Arc::new(Mutex::new(VecDeque::new()));
        let kept = stderr.clone();
        let stderr_reader = tokio::spawn(async move {
            let mut pipe = stderr_pipe;
            let mut buffer = [0u8; 4096];
            while let Ok(count) = pipe.read(&mut buffer).await {
                if count == 0 {
                    break;
                }
                let mut kept = kept.lock().unwrap_or_else(|p| p.into_inner());
                kept.extend(&buffer[..count]);
                while kept.len() > STDERR_KEPT {
                    kept.pop_front();
                }
            }
        });
        Ok(Self {
            child,
            stdin,
            lines,
            stderr,
            stderr_reader: Some(stderr_reader),
            group,
            folder,
        })
    }

    /// The empty folder it runs in.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub async fn write_line(&mut self, line: &str) -> Result<(), String> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err("its input is closed".into());
        };
        let mut bytes = line.as_bytes().to_vec();
        bytes.push(b'\n');
        stdin
            .write_all(&bytes)
            .await
            .map_err(|error| format!("writing to it failed: {error}"))?;
        stdin
            .flush()
            .await
            .map_err(|error| format!("writing to it failed: {error}"))
    }

    /// The next line it wrote; `Ok(None)` once its output ends.
    pub async fn read_line(&mut self) -> Result<Option<String>, String> {
        match self.lines.recv().await {
            Some(Ok(line)) => Ok(Some(line)),
            Some(Err(error)) => Err(error),
            None => Ok(None),
        }
    }

    /// The end of what it wrote to its error output, on one line.
    pub fn stderr_tail(&self) -> String {
        let kept = self.stderr.lock().unwrap_or_else(|p| p.into_inner());
        let bytes: Vec<u8> = kept.iter().copied().collect();
        String::from_utf8_lossy(&bytes)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Why its output ended: its exit status when it has exited, and its last error output.
    pub async fn ended(&mut self) -> String {
        let status = tokio::time::timeout(std::time::Duration::from_secs(2), self.child.wait())
            .await
            .ok()
            .and_then(Result::ok);
        let mut message = match status {
            Some(status) => format!("it stopped ({status})"),
            None => "it closed its output".to_owned(),
        };
        // The error output ends with the process; read it to the end.
        if let Some(reader) = self.stderr_reader.take() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), reader).await;
        }
        let tail = self.stderr_tail();
        if !tail.is_empty() {
            let skip = tail.chars().count().saturating_sub(600);
            let short: String = tail.chars().skip(skip).collect();
            message.push_str(&format!(": {short}"));
        }
        message
    }
}

impl Drop for ModelProcess {
    fn drop(&mut self) {
        // Closing its input first lets a program that is between turns end on its own.
        self.stdin.take();
        #[cfg(unix)]
        if let Some(group) = self.group
            && group > 0
        {
            // SAFETY: killpg takes no pointers. The group is the one this process made for the
            // child, which has no other members than what the child started.
            unsafe {
                libc::killpg(group, libc::SIGKILL);
            }
        }
        let _ = self.child.start_kill();
        std::fs::remove_dir_all(&self.folder).ok();
    }
}

/// The `PATH` a program gets: its own folder, then the usual system folders, so a program that
/// starts a helper by name finds it.
fn search_path(program: &Path) -> String {
    let mut folders: Vec<String> = Vec::new();
    if let Some(parent) = program.parent() {
        folders.push(parent.display().to_string());
    }
    for folder in [
        "/opt/homebrew/bin",
        "/usr/local/bin",
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/sbin",
    ] {
        if !folders.iter().any(|f| f == folder) {
            folders.push(folder.to_owned());
        }
    }
    folders.join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_s_own_folder_comes_first_on_its_path() {
        assert_eq!(
            search_path(Path::new("/Users/someone/.local/bin/claude")),
            "/Users/someone/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
        );
        assert_eq!(
            search_path(Path::new("/usr/bin/true")),
            "/usr/bin:/opt/homebrew/bin:/usr/local/bin:/bin:/usr/sbin:/sbin"
        );
    }

    #[tokio::test]
    async fn the_program_runs_with_a_bare_environment_in_an_empty_folder_and_dies_with_its_owner() {
        let home = std::env::temp_dir();
        // The child prints its folder, its environment's size and its process group, then starts a
        // grandchild that would outlive it, and waits.
        let script = "pwd; ls -A | wc -l; env | grep -c CLAUDECODE; (sleep 300 & echo $!); cat";
        let mut process = ModelProcess::spawn(
            Path::new("/bin/sh"),
            &["-c".to_owned(), script.to_owned()],
            &home,
        )
        .unwrap();
        let folder = process.read_line().await.unwrap().unwrap();
        assert!(folder.contains("tether-goal-"), "{folder}");
        assert_eq!(process.read_line().await.unwrap().unwrap().trim(), "0");
        assert_eq!(process.read_line().await.unwrap().unwrap().trim(), "0");
        let grandchild: i32 = process
            .read_line()
            .await
            .unwrap()
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        process.write_line("echoed").await.unwrap();
        assert_eq!(
            process.read_line().await.unwrap().as_deref(),
            Some("echoed")
        );
        let kept_folder = process.folder.clone();
        drop(process);
        // The whole group is gone, the grandchild too, and so is the folder.
        let mut gone = false;
        for _ in 0..100 {
            // SAFETY: signal 0 only checks that the process exists.
            if unsafe { libc::kill(grandchild, 0) } != 0 {
                gone = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(gone, "the grandchild outlived the goal");
        assert!(!kept_folder.exists());
    }

    #[tokio::test]
    async fn a_program_that_ends_says_why() {
        let mut process = ModelProcess::spawn(
            Path::new("/bin/sh"),
            &[
                "-c".to_owned(),
                "echo 'not logged in' >&2; exit 3".to_owned(),
            ],
            &std::env::temp_dir(),
        )
        .unwrap();
        assert_eq!(process.read_line().await.unwrap(), None);
        let why = process.ended().await;
        assert!(why.contains("exit status: 3"), "{why}");
        assert!(why.contains("not logged in"), "{why}");
    }
}
