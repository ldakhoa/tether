//! The MCP server agents connect to: a Unix socket where each connection is its own MCP
//! session (newline-delimited JSON-RPC 2.0), so several agents can work at once.

pub mod connection;
pub mod socket;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::host::ServerStatus;
use crate::statefile::{ServerState, ServerSwitch, read_state, write_state};
use crate::tools::ToolHost;

pub use connection::{
    CAPACITY_METHOD, LOCAL_METHODS, RECEIPT_METHOD, REGISTRATIONS_METHOD, RUNNING_METHOD,
    SERVER_NAME, STOP_METHOD, StopRequest, mcp_tool,
};
pub use socket::{MAX_SOCKET_PATH, SocketError};

/// How long `stop` waits for connections to wind down before dropping them.
const STOP_GRACE: Duration = Duration::from_secs(2);

struct Running {
    ownership: socket::SocketLock,
    shutdown: CancellationToken,
    /// The token the connections accepted now are children of. Cancelling it closes them all and
    /// leaves the listener alone; the next connections get a fresh one.
    connections: Arc<Mutex<CancellationToken>>,
    accept: tokio::task::JoinHandle<()>,
}

pub struct AgentServer {
    host: Arc<ToolHost>,
    socket_path: PathBuf,
    version: String,
    status: Arc<Mutex<ServerStatus>>,
    /// Serialises start and stop.
    running: tokio::sync::Mutex<Option<Running>>,
}

fn set_status(host: &ToolHost, slot: &Mutex<ServerStatus>, status: ServerStatus) {
    *slot.lock().unwrap_or_else(|p| p.into_inner()) = status.clone();
    host.observer.status_changed(status);
}

/// Whether the state file is a running host's that this process must not replace: one that
/// listens (a listener from an older build does not take the lock), or another process that is
/// about to.
fn spoken_for(socket_path: &Path) -> bool {
    read_state(socket_path).is_some_and(|state| {
        state.server == ServerSwitch::On
            && state.process_is_alive()
            && if state.starting {
                state.pid != std::process::id() as i32
            } else {
                socket_path.exists()
            }
    })
}

impl AgentServer {
    /// Records "off" in the state file so the helper knows the app is up with its server off.
    pub fn new(host: ToolHost, socket_path: PathBuf, server_version: impl Into<String>) -> Self {
        let state = ServerState::current(ServerSwitch::Off);
        Self::recording(state, host, socket_path, server_version.into())
    }

    /// For a host that calls [`Self::start`] as soon as it is ready. The state file says so from
    /// now on, so that an agent waits for the socket instead of hearing that the server is off.
    /// A failed start, or [`Self::stop`] before one, records "off".
    pub fn starting(
        host: ToolHost,
        socket_path: PathBuf,
        server_version: impl Into<String>,
    ) -> Self {
        let state = ServerState::starting();
        Self::recording(state, host, socket_path, server_version.into())
    }

    fn recording(
        state: ServerState,
        host: ToolHost,
        socket_path: PathBuf,
        version: String,
    ) -> Self {
        if let Ok(_ownership) = socket::claim(&socket_path)
            && !spoken_for(&socket_path)
        {
            let _ = write_state(&socket_path, &state);
        }
        Self {
            host: Arc::new(host),
            socket_path,
            version,
            status: Arc::new(Mutex::new(ServerStatus::Stopped)),
            running: tokio::sync::Mutex::new(None),
        }
    }

    pub fn host(&self) -> &Arc<ToolHost> {
        &self.host
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn status(&self) -> ServerStatus {
        self.status
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Starts listening. Does nothing when already running. On failure the status becomes
    /// `Failed` and the state file is left as it was, unless it says that this host is starting.
    pub async fn start(&self) -> Result<(), SocketError> {
        let mut running = self.running.lock().await;
        if running.is_some() {
            return Ok(());
        }
        let (ownership, listener) = match socket::claim_and_listen(&self.socket_path) {
            Ok(pair) => pair,
            Err(error) => {
                self.withdraw_starting();
                set_status(
                    &self.host,
                    &self.status,
                    ServerStatus::Failed(error.to_string()),
                );
                return Err(error);
            }
        };
        let _ = write_state(&self.socket_path, &ServerState::current(ServerSwitch::On));
        set_status(
            &self.host,
            &self.status,
            ServerStatus::Running { client_count: 0 },
        );

        let shutdown = CancellationToken::new();
        let connections = Arc::new(Mutex::new(shutdown.child_token()));
        let accept = tokio::spawn(accept_loop(
            listener,
            self.host.clone(),
            self.version.clone(),
            self.status.clone(),
            shutdown.clone(),
            connections.clone(),
        ));
        *running = Some(Running {
            ownership,
            shutdown,
            connections,
            accept,
        });
        Ok(())
    }

    /// Closes every agent connection now and keeps listening, so the agents can connect again.
    /// Calls in flight end, and so do the questions they put to the person (approvals and
    /// requests for the person's turn). Does nothing when the server is not running.
    pub async fn disconnect_all(&self) {
        let running = self.running.lock().await;
        let Some(running) = running.as_ref() else {
            return;
        };
        let mut token = running
            .connections
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        // Under the lock, so the accept loop hands a connection either the old token (closed
        // now) or the new one, never one that is already cancelled.
        token.cancel();
        *token = running.shutdown.child_token();
    }

    /// Records "off" if the state file still says that this process is about to listen.
    fn withdraw_starting(&self) {
        let ours = || {
            read_state(&self.socket_path)
                .is_some_and(|s| s.starting && s.pid == std::process::id() as i32)
        };
        // Looked at first without the lock, which makes the folder. A host that holds the lock
        // records its own state.
        if ours()
            && let Ok(_ownership) = socket::claim(&self.socket_path)
            && ours()
        {
            let _ = write_state(&self.socket_path, &ServerState::current(ServerSwitch::Off));
        }
    }

    /// Closes every connection (cancelling their calls) and removes the socket file.
    pub async fn stop(&self) {
        let mut running = self.running.lock().await;
        let Some(Running {
            ownership,
            shutdown,
            accept,
            ..
        }) = running.take()
        else {
            // Turning off after a failed start clears this host's error. The socket
            // and state may still belong to another process.
            self.withdraw_starting();
            if matches!(self.status(), ServerStatus::Failed(_)) {
                set_status(&self.host, &self.status, ServerStatus::Stopped);
            }
            return;
        };
        shutdown.cancel();
        let _ = accept.await;
        socket::remove(&self.socket_path);
        // Say "off", unless someone removed the whole folder meanwhile: don't bring it back.
        if self
            .socket_path
            .parent()
            .is_some_and(|folder| folder.is_dir())
        {
            let _ = write_state(&self.socket_path, &ServerState::current(ServerSwitch::Off));
        }
        drop(ownership);
        set_status(&self.host, &self.status, ServerStatus::Stopped);
    }
}

async fn accept_loop(
    listener: tokio::net::UnixListener,
    host: Arc<ToolHost>,
    version: String,
    status: Arc<Mutex<ServerStatus>>,
    shutdown: CancellationToken,
    parent: Arc<Mutex<CancellationToken>>,
) {
    let mut connections = JoinSet::new();
    let publish = |count: usize| {
        set_status(
            &host,
            &status,
            ServerStatus::Running {
                client_count: count as u32,
            },
        );
    };
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    #[cfg(target_vendor = "apple")]
                    socket::disable_sigpipe(&stream);
                    let token = parent.lock().unwrap_or_else(|p| p.into_inner()).clone();
                    connections.spawn(connection::serve(host.clone(), stream, version.clone(), token));
                    publish(connections.len());
                }
                // Out of file descriptors and the like: back off rather than spin.
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            },
            Some(_) = connections.join_next(), if !connections.is_empty() => publish(connections.len()),
        }
    }
    drop(listener);
    let drained = tokio::time::timeout(STOP_GRACE, async {
        while connections.join_next().await.is_some() {}
    })
    .await;
    if drained.is_err() {
        connections.shutdown().await;
    }
}
