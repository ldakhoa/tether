//! One lock per device so tools that send input take turns, first come first served.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

#[derive(Default)]
pub struct DeviceLocks {
    table: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
}

impl DeviceLocks {
    /// Waits for the device's turn. Tokio's mutex is fair, so waiters are served in order, and
    /// dropping the future while it waits leaves the queue.
    pub async fn lock(&self, device_id: &str) -> OwnedMutexGuard<()> {
        let mutex = {
            let mut table = self
                .table
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            table.entry(device_id.to_owned()).or_default().clone()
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
    async fn a_cancelled_waiter_leaves_the_queue() {
        let locks = DeviceLocks::default();
        let held = locks.lock("A").await;
        let waiting = tokio::time::timeout(Duration::from_millis(20), locks.lock("A")).await;
        assert!(waiting.is_err());
        drop(held);
        drop(locks.lock("A").await);
    }
}
