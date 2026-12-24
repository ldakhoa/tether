//! The versions of the pools of disposable workers, and asking a pool to remove one of them.

use std::time::Duration;

use tether_hub_link::baseline::removal::{Answer, PATIENCE};
use tether_hub_link::baseline::report::Report;
use tether_hub_link::protocol::HubMessage;
use tokio_util::sync::CancellationToken;

use super::{ControlBudget, Shared, lock, now};
use crate::secrets;

/// How much longer than the worker the hub waits: for the way there and back.
const WAY: Duration = Duration::from_secs(3);

/// What one connected Mac says about its pool.
pub(crate) struct Pool {
    pub id: String,
    pub name: String,
    pub report: Report,
}

impl Shared {
    /// What each connected Mac says about its pool, in the fleet's order.
    pub(crate) fn pool_reports(&self) -> Vec<Pool> {
        let fleet = self.fleet();
        let hosts = lock(&self.hosts);
        (fleet.hosts.iter())
            .filter_map(|record| {
                let live = hosts
                    .get(&record.id)
                    .filter(|host| host.token_hash == record.token_hash)?;
                Some(Pool {
                    id: record.id.clone(),
                    name: record.name.clone(),
                    report: live.baselines.clone()?,
                })
            })
            .collect()
    }

    /// Asks the pool of worker `id` to remove the version `baseline`, for `actor` (none: the
    /// hub's own user). An error means that the worker was not asked. Once it was, a lost answer
    /// is [`Answer::Pending`]: the pool may still do it.
    pub(crate) async fn remove_baseline(
        &self,
        id: &str,
        baseline: &str,
        actor: Option<&str>,
    ) -> Result<Answer, String> {
        let request = self.next_number();
        let asked = secrets::random_secret().replace('_', "-");
        // Before the worker is asked: the event can come before its answer.
        if let Some(actor) = actor {
            (self.operations.reports).asked_to_remove(&asked, actor, now());
        }
        let wait = {
            let mut hosts = lock(&self.hosts);
            let host = hosts
                .get_mut(id)
                .ok_or_else(|| "This Mac is not connected to the hub.".to_owned())?;
            // Its report can have changed since the caller looked, and a worker that does not
            // say so may not know the message.
            if !host.baselines.as_ref().is_some_and(|report| report.removes) {
                return Ok(Answer::NotAllowed);
            }
            let message = HubMessage::RemoveBaseline {
                request,
                baseline: baseline.to_owned(),
                asked,
            };
            let budget = ControlBudget {
                deadline: tokio::time::Instant::now() + PATIENCE + WAY,
                member: CancellationToken::new(),
            };
            self.queue_control(id, host, request, message, budget, |host| {
                &mut host.removals
            })?
        };
        Ok(wait.receive().await.unwrap_or(Answer::Pending))
    }

    /// Delivers a worker's answer to removal request `request`.
    pub fn answer_removal(&self, id: &str, connection: u64, request: u64, answer: Answer) {
        if let Some(host) = lock(&self.hosts).get_mut(id)
            && host.connection == connection
            && let Some(reply) = host.removals.remove(&request)
        {
            let _ = reply.sender.send(Ok(answer));
        }
    }
}
