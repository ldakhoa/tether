//! iOS runtimes and Android images over the link: the hub's requests go to the Mac's own
//! [`Service`], which decides and does the work, and its report goes back on every connection
//! and whenever it changes. The service outlives each connection, so an installation goes on
//! while the hub is away and the next connection hears how it ended.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tether_components::{
    Action, Component, ListAnswer, Manager, Notice, Policy, Reason, Request, Service, Tools,
    valid_id,
};
use tokio::sync::{Semaphore, mpsc, watch};

use crate::outbox::EventOutbox;
use crate::protocol::{HostEvent, HostEventKind, HostMessage};
use crate::refusal::Code;

/// The code that says `reason` to a program outside the link. The two tables use the same words;
/// a reason of a later version has no code yet.
pub fn code(reason: Reason) -> Code {
    Code::parse(reason.as_str()).unwrap_or(Code::ActionFailed)
}

/// Reports at most this often: a percentage is not worth more.
const REPORT_INTERVAL: Duration = Duration::from_millis(500);
/// Lists the vendors' tools make at once for the hub.
const LISTS: usize = 2;

/// What this Mac lets its hub do, from the options of whoever serves the Mac.
#[derive(Clone, Debug)]
pub struct ComponentOptions {
    pub policy: Policy,
    /// The person at the Mac lets Tether accept Android licenses.
    pub accept_android_licences: bool,
    pub tools: Tools,
    /// The private folder all of Tether on this account shares
    /// ([`tether_components::state_folder`]).
    pub folder: PathBuf,
}

pub(crate) struct Components {
    service: Arc<Service>,
    changed: watch::Receiver<()>,
    lists: Arc<Semaphore>,
}

impl Components {
    pub fn new(options: ComponentOptions, events: Arc<EventOutbox>) -> Self {
        let (change, changed) = watch::channel(());
        let service = Service::new(
            Manager::new(options.tools, options.folder),
            options.policy,
            options.accept_android_licences,
            move |notice| match event(&notice) {
                Some(event) => events.push(event),
                None => {
                    let _ = change.send(());
                }
            },
        );
        Self {
            service,
            changed,
            lists: Arc::new(Semaphore::new(LISTS)),
        }
    }

    /// Takes a request from the hub. Returns at once; answers go to `outgoing`, and to the
    /// report.
    pub fn take(&self, request: Request, outgoing: &mpsc::Sender<HostMessage>) {
        if request.action != Action::List {
            self.service.request(&request);
            return;
        }
        if !valid_id(&request.id) {
            return;
        }
        let service = Arc::clone(&self.service);
        let outgoing = outgoing.clone();
        let turn = Arc::clone(&self.lists).try_acquire_owned();
        tokio::spawn(async move {
            let id = request.id.clone();
            let answer = match turn {
                Ok(turn) => {
                    let list = tokio::task::spawn_blocking(move || {
                        let answer = service.list(&request);
                        drop(turn);
                        answer
                    });
                    list.await
                        .unwrap_or_else(|_| ListAnswer::refused(id, Reason::ToolsMissing))
                }
                Err(_) => ListAnswer::refused(id, Reason::ComponentBusy),
            };
            let _ = outgoing.send(HostMessage::ComponentList(answer)).await;
        });
    }

    /// Sends the report now and after each change, until the connection ends. `machine` is this
    /// computer's mark ([`crate::machine`]).
    pub fn reporter(
        &self,
        outgoing: mpsc::Sender<HostMessage>,
        machine: Option<String>,
    ) -> impl Future<Output = ()> + use<> {
        let service = Arc::clone(&self.service);
        let mut changed = self.changed.clone();
        async move {
            loop {
                changed.mark_unchanged();
                let report = tether_components::Report {
                    machine: machine.clone(),
                    ..service.report()
                };
                if outgoing
                    .send(HostMessage::Components(report))
                    .await
                    .is_err()
                    || changed.changed().await.is_err()
                {
                    return;
                }
                tokio::time::sleep(REPORT_INTERVAL).await;
            }
        }
    }

    pub fn cancel(&self) {
        self.service.cancel();
    }

    /// Ends what runs; blocks until the installers are gone.
    pub fn stopper(&self) -> impl FnOnce() + Send + use<> {
        let service = Arc::clone(&self.service);
        move || service.stop()
    }
}

/// The journal event of a notice. The component's key goes where a device's id would.
fn event(notice: &Notice) -> Option<HostEvent> {
    let (kind, component, reason): (_, &Component, _) = match notice {
        Notice::Changed => return None,
        Notice::Started(component) => (HostEventKind::ComponentStarted, component, None),
        Notice::Installed(component) => (HostEventKind::ComponentInstalled, component, None),
        Notice::Failed(component, reason) => {
            (HostEventKind::ComponentFailed, component, Some(*reason))
        }
        Notice::Removed(component) => (HostEventKind::ComponentRemoved, component, None),
    };
    Some(HostEvent {
        event: kind,
        at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64),
        device: Some(component.key()),
        reason: reason.map(|reason| reason.as_str().to_owned()),
        count: None,
        more: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reason_has_its_own_code() {
        for &reason in Reason::ALL {
            let code = code(reason);
            assert_eq!(code.word(), reason.as_str());
            assert_eq!(code.retryable(), reason.repeat_helps(), "{}", code.word());
        }
        assert_eq!(code(Reason::Unknown), Code::ActionFailed);
    }
}
