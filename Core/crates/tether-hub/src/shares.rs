//! Turns the hub shares out among the people who use it: uploads, reads of stored builds, live
//! views and the places to watch one live view. Each kind has a total for the whole hub and a
//! smaller share for each person. A person's browser sessions and every token they made draw on
//! that one share, so no one gets more turns by making more tokens, and one token gets as many
//! as its person.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::{Instant, timeout_at};

pub struct Shares {
    each: usize,
    all: Arc<Semaphore>,
    people: Mutex<HashMap<String, Arc<Semaphore>>>,
}

/// One turn. Dropping it gives it back to its person and to the hub.
pub struct Share {
    _person: OwnedSemaphorePermit,
    _all: OwnedSemaphorePermit,
}

impl Shares {
    /// `all` turns in all, of which one person holds at most `each` at once.
    pub fn new(each: usize, all: usize) -> Self {
        Self {
            each,
            all: Arc::new(Semaphore::new(all)),
            people: Mutex::default(),
        }
    }

    fn people(&self) -> MutexGuard<'_, HashMap<String, Arc<Semaphore>>> {
        self.people
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn person(&self, person: &str) -> Arc<Semaphore> {
        self.people()
            .entry(person.to_owned())
            .or_insert_with(|| Arc::new(Semaphore::new(self.each)))
            .clone()
    }

    /// A turn for `person`, if one of theirs and one of the hub's are free now.
    pub fn try_take(&self, person: &str) -> Option<Share> {
        let own = self.person(person).try_acquire_owned().ok()?;
        let all = self.all.clone().try_acquire_owned().ok()?;
        Some(Share {
            _person: own,
            _all: all,
        })
    }

    /// Waits up to `wait` for a turn for `person`: first one of their own, then one of the hub's,
    /// each given in the order asked for. `None` means none came in time.
    pub async fn take(&self, person: &str, wait: Duration) -> Option<Share> {
        let deadline = Instant::now() + wait;
        let own = timeout_at(deadline, self.person(person).acquire_owned())
            .await
            .ok()?
            .ok()?;
        let all = timeout_at(deadline, self.all.clone().acquire_owned())
            .await
            .ok()?
            .ok()?;
        Some(Share {
            _person: own,
            _all: all,
        })
    }

    /// Forgets people who hold no turn and wait for none.
    pub fn sweep(&self) {
        self.people()
            .retain(|_, person| Arc::strong_count(person) > 1);
    }
}

#[cfg(test)]
mod tests {
    use futures_util::FutureExt;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn one_person_waits_for_their_own_turns_while_others_go_ahead() {
        let shares = Shares::new(2, 4);
        let mut held = vec![
            shares.try_take("person-a").unwrap(),
            shares.try_take("person-a").unwrap(),
        ];
        assert!(shares.try_take("person-a").is_none());
        let mut waiting = Box::pin(shares.take("person-a", Duration::from_secs(5)));
        assert!((&mut waiting).now_or_never().is_none());
        let others = [
            shares.try_take("person-b").unwrap(),
            shares.try_take("person-b").unwrap(),
        ];
        assert!(
            shares.try_take("person-c").is_none(),
            "the hub has no turn left"
        );

        held.pop();
        assert!(
            waiting.await.is_some(),
            "person-a's own turn came back to them"
        );
        drop(others);
        assert!(shares.try_take("person-c").is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_wait_ends_on_time_and_every_turn_comes_back() {
        let shares = Shares::new(2, 2);
        let held = [
            shares.try_take("person-a").unwrap(),
            shares.try_take("person-b").unwrap(),
        ];
        let started = Instant::now();
        assert!(
            shares
                .take("person-c", Duration::from_secs(5))
                .await
                .is_none()
        );
        assert_eq!(started.elapsed(), Duration::from_secs(5));
        drop(held);
        let again = [
            shares.try_take("person-c").unwrap(),
            shares.try_take("person-c").unwrap(),
        ];
        drop(again);
        shares.sweep();
        assert!(shares.people().is_empty());
        assert_eq!(shares.all.available_permits(), 2);
    }
}
