//! Requests name an enrolled project and an immutable Git revision. Only the
//! Mac knows the remote, trusted branch, build settings and approval policy.
use serde::{Deserialize, Serialize};

pub const PATH: &str = "/api/v1/builders";
pub const FEATURE: &str = "ios-builder";
pub const QUEUE_SECONDS: u64 = 600;
pub const BUILD_SECONDS: u64 = 1800;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    Check {
        project: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commit: Option<String>,
    },
    Request {
        id: String,
        project: String,
        commit: String,
    },
    Status {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
    },
    Cancel {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
    },
    Next {
        project: String,
        agent: String,
        claim: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commit: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        busy: bool,
        /// After a lost reply, read this claim without starting another build.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        recover: bool,
    },
    Pulse {
        id: String,
        claim: String,
    },
    Fail {
        id: String,
        claim: String,
        reason: Failure,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        errors: Vec<String>,
    },
}

/// Observations from this exact project's last poll for the current agent.
/// Availability is a hint. Only a ready request is evidence of a build.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Availability {
    NotSeen,
    Ready,
    Busy,
    OtherRevision,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Access {
    pub agent_id: String,
    pub project: String,
    pub availability: Availability,
}

pub fn valid_name(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}

/// Public identifiers from the token list, never the bearer credential.
pub fn token_id(id: &str) -> bool {
    id.len() == 22
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

pub fn project_parts(project: &str) -> Option<(&str, &str)> {
    project
        .split_once('@')
        .filter(|(name, worker)| valid_name(name) && token_id(worker))
}

pub fn valid_commit(commit: &str) -> bool {
    matches!(commit.len(), 40 | 64) && lower_hex(commit)
}

fn lower_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 32 && lower_hex(id)
}

fn text(s: &str, limit: usize) -> bool {
    !s.trim().is_empty() && s.len() <= limit && !s.chars().any(char::is_control)
}

fn diagnostics(reason: Failure, lines: &[String]) -> bool {
    lines.is_empty()
        || reason == Failure::Compile && lines.len() <= 5 && lines.iter().all(|s| text(s, 320))
}

impl Action {
    pub fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::Check { project, .. }
            | Self::Request { project, .. }
            | Self::Status {
                project: Some(project),
                ..
            }
            | Self::Cancel {
                project: Some(project),
                ..
            } if project_parts(project).is_none() => {
                Err("Use the project address printed on the Mac, such as notes@BUILDER_ID.")
            }
            Self::Next {
                busy: true,
                recover: true,
                ..
            } => Err("Recover a claim only when the Mac has a free slot."),
            Self::Next { project, agent, .. } if !valid_name(project) || !token_id(agent) => {
                Err("Use a short project name and the agent’s 22-character token ID.")
            }
            Self::Check {
                commit: Some(commit),
                ..
            }
            | Self::Next {
                commit: Some(commit),
                ..
            }
            | Self::Request { commit, .. }
                if !valid_commit(commit) =>
            {
                Err("Use a full lowercase Git commit ID (git rev-parse HEAD).")
            }
            Self::Request { id, .. }
            | Self::Status { id, .. }
            | Self::Cancel { id, .. }
            | Self::Pulse { id, .. }
            | Self::Fail { id, .. }
                if !valid_id(id) =>
            {
                Err("Use a request ID of 32 lowercase hexadecimal digits.")
            }
            Self::Next { claim, .. } | Self::Pulse { claim, .. } | Self::Fail { claim, .. }
                if !valid_id(claim) =>
            {
                Err("Use the claim ID of the Mac’s pickup attempt.")
            }
            Self::Fail { reason, errors, .. } if !diagnostics(*reason, errors) => {
                Err("Share at most five short compiler errors.")
            }
            _ => Ok(()),
        }
    }
}

/// The Mac sends this record only with the new upload. The hub supplies the
/// archive digest, bundle and build number after inspecting the actual file.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Upload {
    pub id: String,
    pub claim: String,
    pub commit: String,
    pub scheme: String,
    pub xcode: String,
}

impl Upload {
    pub fn valid(&self) -> bool {
        valid_id(&self.id)
            && valid_id(&self.claim)
            && valid_commit(&self.commit)
            && text(&self.scheme, 128)
            && text(&self.xcode, 128)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub project: String,
    pub commit: String,
    #[serde(flatten)]
    pub state: State,
}

impl Job {
    pub fn valid(&self) -> bool {
        valid_id(&self.id)
            && project_parts(&self.project).is_some()
            && valid_commit(&self.commit)
            && match &self.state {
                State::Ready {
                    build,
                    bundle,
                    sha256,
                    scheme,
                    xcode,
                } => {
                    *build > 0
                        && text(bundle, 512)
                        && sha256.len() == 64
                        && lower_hex(sha256)
                        && text(scheme, 128)
                        && text(xcode, 128)
                }
                State::Failed { reason, errors } => diagnostics(*reason, errors),
                State::Queued | State::Building => true,
            }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", deny_unknown_fields)]
pub enum State {
    Queued,
    Building,
    Ready {
        build: i64,
        bundle: String,
        sha256: String,
        scheme: String,
        xcode: String,
    },
    Failed {
        reason: Failure,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        errors: Vec<String>,
    },
}

impl State {
    pub fn failed(reason: Failure) -> Self {
        Self::Failed {
            reason,
            errors: vec![],
        }
    }

    pub fn pending(&self) -> bool {
        matches!(self, Self::Queued | Self::Building)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Failure {
    Offline,
    Timeout,
    Cancelled,
    Revoked,
    Revision,
    Fetch,
    Checkout,
    Dependencies,
    Compile,
    Package,
    Upload,
    Capacity,
}

impl Failure {
    pub fn message(self) -> &'static str {
        match self {
            Self::Offline => {
                "The Mac did not pick up the request in time. Check the agent ID, project address, Mac and builder."
            }
            Self::Timeout => {
                "The build timed out or lost contact with the Mac. Check the original request before trying again."
            }
            Self::Cancelled => {
                "The build was cancelled. No later upload can complete this request."
            }
            Self::Revoked => "Access ended before the build finished.",
            Self::Fetch => {
                "The Mac could not fetch its configured branch. Check Git access on the Mac."
            }
            Self::Revision => {
                "The requested commit is not the approved tip of the Mac’s configured branch."
            }
            Self::Checkout => "The Mac could not check out the commit or find its project.",
            Self::Dependencies => {
                "This revision needs submodules or unresolved Git LFS files. Use a trusted CI checkout that resolves them."
            }
            Self::Compile => {
                "The project did not build. Check compiler errors in the Mac terminal."
            }
            Self::Package => "The Mac could not package the simulator app. Check the product name.",
            Self::Upload => {
                "The Mac could not confirm the upload. Check the original request before trying again."
            }
            Self::Capacity => {
                "The Mac has insufficient build capacity. Check available disk space and active builds."
            }
        }
    }
}
