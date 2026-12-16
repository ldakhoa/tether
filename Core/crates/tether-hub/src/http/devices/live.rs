use std::io::{self, ErrorKind};
use std::sync::Arc;
use std::time::Duration;

use tether_hub_link::agent::local::ProofTimer;
use tether_hub_link::agent::{ACTIVITY, FRAME, MAX_REQUEST, Reply, Request, SHARE, receive, send};
use tether_hub_link::watch::capture::{ENABLED, Session, Update};
use tether_hub_link::watch::{FRAME_LIMIT, valid_frame};
use tokio::io::AsyncReadExt;
use tokio::time::{Interval, MissedTickBehavior, interval, timeout};

use super::super::watch::Publication;
use super::{Circuit, Shared};

#[derive(Default)]
pub(super) struct Watch {
    feed: Option<(Publication, Interval)>,
    session: Session,
}

impl Watch {
    pub(super) fn end(&mut self) {
        *self = Self::default();
    }

    pub(super) async fn handle(
        &mut self,
        shared: &Arc<Shared>,
        hash: &str,
        session: &str,
        request: &Request,
        host: &mut Circuit,
    ) -> io::Result<Option<Reply>> {
        let reply = match request.tool.as_str() {
            SHARE if self.feed.is_none() && request.arguments.is_empty() => {
                let Some(publication) = Publication::device(shared, hash, session) else {
                    return Ok(Some(Reply::Failed {
                        message: "Cannot start another watch.".into(),
                    }));
                };
                let response: Reply = timeout(Duration::from_secs(5), async {
                    send(host, request, MAX_REQUEST).await?;
                    receive(host, MAX_REQUEST).await
                })
                .await??;
                if !matches!(response, Reply::WatchEnabled) || !shared.allows_device_agent(hash) {
                    return Ok(Some(Reply::Failed {
                        message: "This Mac cannot share live sessions.".into(),
                    }));
                }
                let id = publication.id();
                let mut ticks = interval(Duration::from_millis(200));
                ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
                self.feed = Some((publication, ticks));
                Reply::Watching {
                    id,
                    origin: shared.policy.public().map(|origin| origin.serialized()),
                }
            }
            ACTIVITY
                if let Some((publication, _)) = &self.feed
                    && let Some(update) = self.session.accept(request.arguments.clone()) =>
            {
                let text = match update {
                    Update::Enabled => ENABLED.into(),
                    Update::Broadcast(event) => {
                        publication.activity(event);
                        String::new()
                    }
                };
                Reply::Done { text }
            }
            SHARE | FRAME | ACTIVITY => Reply::Failed {
                message: "Invalid watch request.".into(),
            },
            _ => return Ok(None),
        };
        Ok(Some(reply))
    }

    pub(super) async fn next(
        &mut self,
        shared: &Shared,
        hash: &str,
        client: &mut Circuit,
        host: &mut Circuit,
    ) -> io::Result<(Request, ProofTimer)> {
        // Include any wait for an already-dispatched Watch frame in relay timing.
        let incoming = async {
            let request: Request = receive(client, MAX_REQUEST).await?;
            let timer = ProofTimer::start(&request.tool);
            Ok((request, timer))
        };
        tokio::pin!(incoming);
        loop {
            tokio::select! {
                biased;
                _ = host.read_u8() => return Err(ErrorKind::UnexpectedEof.into()),
                result = &mut incoming => return result,
                _ = async {
                    if let Some((_, ticks)) = &mut self.feed { ticks.tick().await; }
                }, if self.feed.is_some() => {}
            }
            if self
                .feed
                .as_ref()
                .is_some_and(|(publication, _)| publication.viewed())
            {
                if !shared.allows_device_agent(hash) {
                    return Err(ErrorKind::PermissionDenied.into());
                }
                let capture = timeout(Duration::from_secs(5), capture(host));
                tokio::pin!(capture);
                let (request, frame) = tokio::select! {
                    biased;
                    result = &mut incoming => {
                        let request = result?;
                        if request.0.disconnect() { self.end(); }
                        (Some(request), capture.await??)
                    }
                    result = &mut capture => (None, result??),
                };
                if let Some(png) = frame
                    && let Some((publication, _)) = &self.feed
                    && shared.allows_device_agent(hash)
                {
                    publication.frame(png.into());
                }
                if let Some(request) = request {
                    return Ok(request);
                }
            }
        }
    }
}

async fn capture(host: &mut Circuit) -> io::Result<Option<Vec<u8>>> {
    let request = Request {
        tool: FRAME.into(),
        arguments: Default::default(),
    };
    send(host, &request, MAX_REQUEST).await?;
    let size = host.read_u32().await? as usize;
    if size == 0 {
        return Ok(None);
    }
    if size > FRAME_LIMIT {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut data = vec![0; size];
    host.read_exact(&mut data).await?;
    if !valid_frame(&data) {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(Some(data))
}
