//! One lock per device so tools that send input take turns, first come first served, and one
//! per device and kind of long-running work so the agents' starts and stops of it take turns.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

/// A fair lock for each key, made when first asked for.
type Turns<K> = Mutex<HashMap<K, Arc<AsyncMutex<()>>>>;

#[derive(Default)]
pub struct DeviceLocks {
    table: Turns<String>,
    work: Turns<(String, &'static str)>,
}

impl DeviceLocks {
    /// Waits for the device's turn. Tokio's mutex is fair, so waiters are served in order, and
    /// dropping the future while it waits leaves the queue.
    pub async fn lock(&self, device_id: &str) -> OwnedMutexGuard<()> {
        Self::turn(&self.table, device_id.to_owned()).await
    }

    /// Waits for the turn of `work` on the device: "recording", "network capture" or "rolling
    /// buffer". An agent's start or stop of that work holds it until its report to the agents'
    /// session is in, so those happen in the order they were asked for. It is apart from the
    /// device's turn, which a cancelled call gives up while its start still goes on.
    pub async fn work_turn(&self, device_id: &str, work: &'static str) -> OwnedMutexGuard<()> {
        Self::turn(&self.work, (device_id.to_owned(), work)).await
    }

    async fn turn<K: Eq + std::hash::Hash>(table: &Turns<K>, key: K) -> OwnedMutexGuard<()> {
        let mutex = {
            let mut table = table
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            table.entry(key).or_default().clone()
        };
        mutex.lock_owned().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn callers_take_turns_in_order() {
        let locks = Arc::new(DeviceLocks::default());
        let order = Arc::new(Mutex::new(Vec::new()));
        let first = locks.lock("A").await;
        let mut tasks = Vec::new();
        for index in 0..5 {
            let (locks, order) = (locks.clone(), order.clone());
            tasks.push(tokio::spawn(async move {
                let _turn = locks.lock("A").await;
                order.lock().unwrap().push(index);
            }));
            // Queue them in a known order.
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // Another device is not blocked.
        drop(locks.lock("B").await);
        drop(first);
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(*order.lock().unwrap(), vec![0, 1, 2, 3, 4]);
    }

    #[tokio::test]
    async fn a_kind_of_work_waits_only_for_the_same_kind_on_the_same_device() {
        let locks = DeviceLocks::default();
        let held = locks.work_turn("A", "network capture").await;
        let wait = Duration::from_millis(20);
        let same = tokio::time::timeout(wait, locks.work_turn("A", "network capture")).await;
        assert!(same.is_err());
        // Neither another kind, another device nor the device's own turn waits for it.
        drop(locks.work_turn("A", "rolling buffer").await);
        drop(locks.work_turn("B", "network capture").await);
        drop(locks.lock("A").await);
        drop(held);
        drop(locks.work_turn("A", "network capture").await);
    }

    #[tokio::test]
    async fn a_cancelled_waiter_leaves_the_queue() {
        let locks = DeviceLocks::default();
        let held = locks.lock("A").await;
        let waiting = tokio::time::timeout(Duration::from_millis(20), locks.lock("A")).await;
        assert!(waiting.is_err());
        drop(held);
        drop(locks.lock("A").await);
    }
}
