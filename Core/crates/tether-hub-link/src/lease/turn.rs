//! One order of actions on a held device: its tool calls and the input of its screen socket
//! ([`super::screen`]) take turns, and neither waits for the other. Whoever comes second is
//! refused, so nothing runs later than its sender thinks.

use std::sync::{Arc, Mutex, PoisonError};

#[derive(Clone, Default)]
pub(crate) struct Turn(Arc<Mutex<Taken>>);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Taken {
    #[default]
    Free,
    Calls(usize),
    Input,
}

/// The turn, until it is dropped.
pub(crate) struct Guard(Turn);

impl Turn {
    /// For a tool call. None while a finger is down or an input step runs.
    pub(crate) fn call(&self) -> Option<Guard> {
        self.take(|taken| match taken {
            Taken::Free => Some(Taken::Calls(1)),
            Taken::Calls(count) => Some(Taken::Calls(count + 1)),
            Taken::Input => None,
        })
    }

    /// For the input of the screen socket. None while anything else has the turn.
    pub(crate) fn input(&self) -> Option<Guard> {
        self.take(|taken| (taken == Taken::Free).then_some(Taken::Input))
    }

    fn take(&self, next: impl FnOnce(Taken) -> Option<Taken>) -> Option<Guard> {
        let mut taken = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *taken = next(*taken)?;
        Some(Guard(self.clone()))
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let mut taken = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        *taken = match *taken {
            Taken::Calls(count) if count > 1 => Taken::Calls(count - 1),
            _ => Taken::Free,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_and_input_exclude_each_other_until_the_last_guard_goes() {
        let turn = Turn::default();
        let (first, second) = (turn.call().unwrap(), turn.call().unwrap());
        assert!(turn.input().is_none());
        drop(first);
        assert!(turn.input().is_none());
        drop(second);
        let input = turn.input().unwrap();
        assert!(turn.call().is_none() && turn.input().is_none());
        drop(input);
        assert!(turn.call().is_some());
    }
}
