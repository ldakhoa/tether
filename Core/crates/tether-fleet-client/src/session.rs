use serde_json::{Map, Value};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    First,
    Additional,
    Replay,
}

pub type Registrations = std::collections::HashMap<String, String>;

pub trait LocalSession: Send {
    /// A registration narrows a selector to one continuous presence on this host.
    fn registrations(&mut self) -> Result<Registrations, Failure> {
        Err(Failure::new(
            exit::REFUSED,
            "This host cannot pin recipients.",
        ))
    }
    fn pin(&mut self, _id: &str, _expected: &str) -> Result<(), Failure> {
        Err(Failure::new(
            exit::REFUSED,
            "This host cannot pin recipients.",
        ))
    }
    fn receipt(&mut self, _binding: &str, _claim: Option<&str>) -> Option<String> {
        None
    }
    fn registration(&self) -> Option<&str> {
        None
    }
    fn instance(&self) -> Option<&str> {
        None
    }
    fn require(&self, name: &str) -> Result<(), Failure>;
    fn call(&mut self, name: &str, arguments: Map<String, Value>) -> Result<Value, Failure>;
    fn hang_up_handle(&self) -> Option<std::os::unix::net::UnixStream>;
}

pub type Session = Box<dyn LocalSession>;
pub type Connector = Arc<dyn Fn(Mode) -> Result<Session, Failure> + Send + Sync>;

pub mod exit {
    pub const OK: i32 = 0;
    /// The tool reported an error.
    pub const FAILED: i32 = 1;
    pub const USAGE: i32 = 2;
    /// Tether is not running, not reachable, or its server is off.
    pub const UNREACHABLE: i32 = 3;
    /// The person declined an approval in Tether.
    pub const DECLINED: i32 = 4;
    /// The running Tether does not have the tool.
    pub const MISSING_TOOL: i32 = 5;
    /// `tether headless`: another Tether already serves the socket.
    pub const ALREADY_RUNNING: i32 = 6;
    /// The call needs a person (an approval or `request_user`) and nobody could be asked: no
    /// Tether window, no terminal for the daemon, and this command not run in a terminal.
    pub const NOBODY_HERE: i32 = 7;
    /// `tether-fleet device`: the hold ended, or the holder stopped during the action so its
    /// outcome is unknown. Connect again and check the device before repeating anything.
    pub const HOLD_ENDED: i32 = 8;
    /// `tether-fleet device`: there is no device session by that name on this machine.
    pub const NO_SESSION: i32 = 9;
    /// A fleet command was refused: the token's scope or device pool, a policy, or something that
    /// is not possible as asked. The same command is refused again.
    pub const REFUSED: i32 = 10;
    /// A fleet command got no device before its wait ended.
    pub const NO_DEVICE: i32 = 11;
    /// `tether-fleet run`: the hold on the device ended while the command was running.
    pub const HOLD_LOST: i32 = 12;
}

/// An error that ends the command: what to say on stderr, and the exit code.
#[derive(Debug)]
pub struct Failure {
    pub code: i32,
    pub message: String,
}

impl Failure {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
