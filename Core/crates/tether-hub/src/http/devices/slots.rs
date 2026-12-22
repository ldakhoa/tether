//! How many direct device connections each token has open, for the `slots` of an explanation.
//! Bookings count themselves.
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

#[derive(Default)]
pub(crate) struct DirectHolds(Mutex<HashMap<String, Count>>);

#[derive(Default, Clone, Copy)]
struct Count {
    held: usize,
    waiting: usize,
}

/// One connection's place, given back when it is dropped.
pub(super) struct Slot<'a> {
    all: &'a DirectHolds,
    token: String,
    state: std::cell::Cell<State>,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    None,
    Waiting,
    Held,
}

impl DirectHolds {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Count>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn enter(&self, token: &str, waits: bool) -> Slot<'_> {
        let slot = Slot {
            all: self,
            token: token.to_owned(),
            state: std::cell::Cell::new(State::None),
        };
        if waits {
            slot.become_(State::Waiting);
        }
        slot
    }

    /// Devices held and waited for by token `hash`.
    pub(super) fn of(&self, token: &str) -> (usize, usize) {
        let count = self.lock().get(token).copied().unwrap_or_default();
        (count.held, count.waiting)
    }
}

impl Slot<'_> {
    pub(super) fn holds(&self) {
        self.become_(State::Held);
    }

    fn become_(&self, next: State) {
        let mut all = self.all.lock();
        let count = all.entry(self.token.clone()).or_default();
        match self.state.replace(next) {
            State::None => {}
            State::Waiting => count.waiting -= 1,
            State::Held => count.held -= 1,
        }
        match next {
            State::None => {}
            State::Waiting => count.waiting += 1,
            State::Held => count.held += 1,
        }
        // A token without a connection takes no room.
        if count.held + count.waiting == 0 {
            all.remove(&self.token);
        }
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.become_(State::None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_that_let_everything_go_is_forgotten() {
        let all = DirectHolds::default();
        let first = all.enter("a", true);
        let second = all.enter("a", false);
        assert_eq!(all.of("a"), (0, 1));
        first.holds();
        second.holds();
        assert_eq!(all.of("a"), (2, 0));
        assert_eq!(all.of("b"), (0, 0));
        drop((first, second));
        assert!(all.lock().is_empty());
    }
}
