//! What agents do through this host, for the page's Agent tab.
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tether_core::host::{ActivityOutcome, AgentActivity, ServerObserver, ServerStatus};
use tether_remote::messages::{
    RemoteActivity, RemoteActivityOutcome, RemoteAgentServer, RemoteAgentServerStatus,
    RemoteAgentSetup, RemoteAgents,
};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::lock;

/// How many calls the list keeps.
const KEPT: usize = 100;
/// A device counts as driven for this long after an agent's last call on it.
const DRIVING: Duration = Duration::from_secs(4);

/// The command that only looks at the screen, which drives nothing.
const WATCHING: &str = "watch_frame";

/// How an agent reaches this host.
pub struct AgentSetup {
    /// The socket, as the page shows it.
    pub address: String,
    /// The helper an agent starts.
    pub helper: String,
    /// What the helper must be told when the host does not listen at Tether's own socket.
    pub environment: Vec<(String, String)>,
}

/// Collects the agent server's status and its calls. It is that server's observer.
pub struct Feed {
    address: String,
    setup: Vec<RemoteAgentSetup>,
    state: Mutex<State>,
    /// Counts the changes, so that a reader knows that there is something new.
    changed: watch::Sender<u64>,
}

struct State {
    status: ServerStatus,
    /// Newest first, each with the number of its last change.
    calls: VecDeque<Call>,
}

struct Call {
    activity: AgentActivity,
    change: u64,
    at: Instant,
}

impl Feed {
    pub fn new(setup: &AgentSetup) -> Self {
        Self {
            address: setup.address.clone(),
            setup: snippets(setup),
            state: Mutex::new(State {
                status: ServerStatus::Stopped,
                calls: VecDeque::new(),
            }),
            changed: watch::Sender::new(0),
        }
    }

    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// What changed since the change numbered `since`; everything for `None`. `reader` is the
    /// browser it is for, and `is_browser` tells any paired browser's calls from an agent's.
    pub(crate) fn read(
        &self,
        since: Option<u64>,
        reader: &str,
        is_browser: impl Fn(&str) -> bool,
    ) -> RemoteAgents {
        let state = lock(&self.state);
        let mut driving: Vec<String> = state
            .calls
            .iter()
            .filter(|call| {
                call.activity.outcome == ActivityOutcome::Running || call.at.elapsed() < DRIVING
            })
            .filter(|call| call.activity.tool != WATCHING && !is_browser(&call.activity.client.id))
            .filter_map(|call| call.activity.device_id.clone())
            .collect();
        driving.sort();
        driving.dedup();
        RemoteAgents {
            server: RemoteAgentServer {
                status: match &state.status {
                    ServerStatus::Stopped => RemoteAgentServerStatus::Stopped,
                    ServerStatus::Running { client_count } => RemoteAgentServerStatus::Running {
                        agents: *client_count,
                    },
                    ServerStatus::Failed(message) => {
                        RemoteAgentServerStatus::Failed(message.clone())
                    }
                },
                address: Some(self.address.clone()),
            },
            driving,
            replaces: since.is_none(),
            activity: state
                .calls
                .iter()
                .filter(|call| since.is_none_or(|since| call.change > since))
                .map(|call| wire(&call.activity, call.activity.client.id == reader))
                .collect(),
            setup: if since.is_none() {
                self.setup.clone()
            } else {
                Vec::new()
            },
        }
    }

    /// How long until the page has to hear that a device is no longer driven.
    pub(crate) fn next_expiry(&self) -> Option<Duration> {
        let state = lock(&self.state);
        state
            .calls
            .iter()
            .filter(|call| call.activity.outcome != ActivityOutcome::Running)
            .filter_map(|call| DRIVING.checked_sub(call.at.elapsed()))
            .min()
    }
}

impl ServerObserver for Feed {
    fn status_changed(&self, status: ServerStatus) {
        lock(&self.state).status = status;
        self.changed.send_modify(|change| *change += 1);
    }

    fn activity(&self, activity: AgentActivity) {
        self.changed.send_modify(|change| {
            *change += 1;
            let calls = &mut lock(&self.state).calls;
            let call = Call {
                activity,
                change: *change,
                at: Instant::now(),
            };
            match calls
                .iter_mut()
                .find(|known| known.activity.id == call.activity.id)
            {
                Some(known) => *known = call,
                None => {
                    calls.push_front(call);
                    calls.truncate(KEPT);
                }
            }
        });
    }
}

fn wire(activity: &AgentActivity, by_this_client: bool) -> RemoteActivity {
    let milliseconds = |time: SystemTime| {
        let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    };
    RemoteActivity {
        id: activity.id.clone(),
        tool: activity.tool.clone(),
        summary: activity.summary.clone(),
        device_id: activity.device_id.clone(),
        started_at_ms: milliseconds(activity.started_at),
        finished_at_ms: activity.finished_at.map(milliseconds),
        outcome: match &activity.outcome {
            ActivityOutcome::Running => RemoteActivityOutcome::Running,
            ActivityOutcome::Succeeded => RemoteActivityOutcome::Succeeded,
            ActivityOutcome::Failed(message) => RemoteActivityOutcome::Failed(message.clone()),
            ActivityOutcome::Denied => RemoteActivityOutcome::Denied,
        },
        by_this_client,
    }
}

/// What a person pastes to connect an agent, as the Mac words it (`AgentSetup.swift`).
fn snippets(setup: &AgentSetup) -> Vec<RemoteAgentSetup> {
    let helper = &setup.helper;
    let quoted = |text: &str| format!("'{}'", text.replace('\'', r"'\''"));
    let flags: String = setup
        .environment
        .iter()
        .map(|(key, value)| format!("--env {} ", quoted(&format!("{key}={value}"))))
        .collect();
    let entry = |mut entry: serde_json::Value| {
        if !setup.environment.is_empty() {
            entry["env"] = setup.environment.iter().cloned().collect();
        }
        entry
    };
    let document = |key: &str, server: serde_json::Value| {
        serde_json::to_string_pretty(&serde_json::json!({key: {"tether": server}}))
            .unwrap_or_default()
    };
    let servers = document(
        "mcpServers",
        entry(serde_json::json!({"command": helper, "args": []})),
    );
    let vs_code = document(
        "servers",
        entry(serde_json::json!({"type": "stdio", "command": helper})),
    );
    let add = "Add it to";
    [
        (
            "Claude Code",
            format!(
                "claude mcp add --scope user {flags}tether -- {}",
                quoted(helper)
            ),
            "Run it in a terminal.".to_owned(),
        ),
        (
            "Codex",
            format!("codex mcp add tether {flags}-- {}", quoted(helper)),
            "Run it in a terminal.".to_owned(),
        ),
        (
            "Cursor",
            servers.clone(),
            format!("{add} ~/.cursor/mcp.json."),
        ),
        (
            "VS Code",
            vs_code,
            format!("{add} your mcp.json (MCP: Open User Configuration)."),
        ),
        (
            "Antigravity",
            servers.clone(),
            format!("{add} ~/.gemini/config/mcp_config.json."),
        ),
        (
            "Other clients",
            servers,
            format!("{add} your client’s MCP settings."),
        ),
    ]
    .into_iter()
    .map(|(client, snippet, hint)| RemoteAgentSetup {
        client: client.into(),
        snippet,
        hint,
    })
    .collect()
}
