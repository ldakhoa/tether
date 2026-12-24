//! A command whose output nobody reads any more: `tether-fleet devices list | head -1`.
//!
//! These programs ignore `SIGPIPE`, because a peer that closes a connection must not end them. A
//! print to a closed pipe then panics. Here that panic ends the command without a message. It
//! still unwinds, so a device the command holds is given back on the way out.

use std::any::Any;
use std::panic::{self, AssertUnwindSafe};
use std::thread;

/// The exit status of such a command. A shell reports the same one for a program that `SIGPIPE`
/// ended.
pub const STATUS: u8 = 141;

/// Runs a command and returns its result, or `None` when it stopped because its reader had ended.
/// Every other panic is reported and goes on as usual, and so is one on another thread, which does
/// not end the command.
pub fn run<T>(command: impl FnOnce() -> T) -> Option<T> {
    let report = panic::take_hook();
    let here = thread::current().id();
    panic::set_hook(Box::new(move |info| {
        if thread::current().id() != here || !is_closed_output(info.payload()) {
            report(info);
        }
    }));
    match panic::catch_unwind(AssertUnwindSafe(command)) {
        Ok(result) => Some(result),
        Err(payload) if is_closed_output(payload.as_ref()) => None,
        Err(payload) => panic::resume_unwind(payload),
    }
}

/// Whether this is the panic of `print!` and `println!` for a closed pipe. The standard library
/// gives it no type of its own; the tests of the programs notice when its words change.
fn is_closed_output(payload: &(dyn Any + Send)) -> bool {
    payload.downcast_ref::<String>().is_some_and(|text| {
        text.starts_with("failed printing to stdout") && text.contains("Broken pipe")
    })
}
