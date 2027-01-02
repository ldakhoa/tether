use std::io::{self, ErrorKind};
use std::sync::Arc;
use std::time::Duration;

use tether_hub_link::agent::local::ProofTimer;
use tether_hub_link::agent::{ACTIVITY, FRAME, MAX_REQUEST, Reply, Request, SHARE, receive, send};
use tether_hub_link::watch::capture::{ENABLED, Session, Update};
use tether_hub_link::watch::{FRAME_LIMIT, valid_frame};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::time::{Interval, MissedTickBehavior, interval, timeout};

use super::super::watch::{Hold, Publication};
use super::{Circuit, Shared, outbound::Writer};

pub(super) struct Watch {
    feed: Option<(Publication, Interval)>,
    session: Session,
    /// The hold keeps nothing (retention `none`), so nobody may watch it.
    keeps_nothing: bool,
}

impl Watch {
    pub(super) fn new(keeps_nothing: bool) -> Self {
        Self {
            feed: None,
            session: Session::default(),
            keeps_nothing,
        }
    }

    pub(super) fn end(&mut self) {
        *self = Self::new(self.keeps_nothing);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn handle(
        &mut self,
        shared: &Arc<Shared>,
        hash: &str,
        summary: &serde_json::Value,
        request: &Request,
        host: &mut Circuit,
        hold: impl FnOnce() -> Hold,
        permitted: impl Fn() -> bool + Copy + Unpin,
    ) -> io::Result<Option<Reply>> {
        let reply = match request.tool.as_str() {
            SHARE | ACTIVITY if self.keeps_nothing => Reply::Failed {
                message: tether_hub_link::agent::NOTHING_KEPT.into(),
            },
            SHARE
                if self.feed.is_none()
                    && (request.arguments.is_empty()
                        || (request.arguments.len() == 1
                            && ["dashboard", "ownerOnly"].iter().any(|key| {
                                request.arguments.get(*key) == Some(&serde_json::Value::Bool(true))
                            }))) =>
            {
                if summary["watching"] == false {
                    return Ok(Some(Reply::Failed {
                        message: tether_hub_link::agent::WATCHING_OFF.into(),
                    }));
                }
                let listed = request.arguments.contains_key("dashboard");
                let private = request.arguments.contains_key("ownerOnly");
                let session = summary["sessionId"].as_str().expect("validated target");
                let Some(publication) = Publication::device(shared, hash, session, private) else {
                    return Ok(Some(Reply::Failed {
                        message: "Cannot start another watch.".into(),
                    }));
                };
                let response: Reply = timeout(Duration::from_secs(5), async {
                    // The hub enforces the audience. The Mac receives
                    // the same explicit, read-only Watch request as before.
                    let start = Request {
                        tool: SHARE.into(),
                        arguments: Default::default(),
                    };
                    send(&mut Writer::new(host, permitted), &start, MAX_REQUEST).await?;
                    receive(host, MAX_REQUEST).await
                })
                .await??;
                if !matches!(response, Reply::WatchEnabled) || !permitted() {
                    return Ok(Some(Reply::Failed {
                        message: "This Mac cannot share live sessions.".into(),
                    }));
                }
                if listed && !publication.list(summary, hold()) {
                    return Ok(Some(Reply::Failed {
                        message: "Cannot list this watch.".into(),
                    }));
                }
                let id = publication.id();
                let mut ticks = interval(Duration::from_millis(200));
                ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
                self.feed = Some((publication, ticks));
                let origin = shared.policy.public().map(|origin| origin.serialized());
                if private {
                    Reply::WatchingPrivate { id, origin }
                } else {
                    Reply::Watching { id, origin }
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
        client: &mut Circuit,
        host: &mut Circuit,
        permitted: impl Fn() -> bool + Copy + Unpin,
        measurements: Option<&super::booking::Measurements>,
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
                let capture = timeout(Duration::from_secs(5), capture(host, permitted));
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
                if let Some((publication, _)) = &self.feed
                    && frame.is_none()
                {
                    publication.heard();
                }
                if let Some(png) = frame
                    && let Some((publication, _)) = &self.feed
                {
                    if !permitted() {
                        return Err(ErrorKind::PermissionDenied.into());
                    }
                    if publication.frame(png.into())
                        && let Some(sample) = measurements
                    {
                        let _ = sample.first_frame.set(sample.elapsed());
                    }
                }
                if let Some(request) = request {
                    return Ok(request);
                }
            }
        }
    }
}

async fn capture(
    host: &mut (impl AsyncRead + AsyncWrite + Unpin),
    permitted: impl Fn() -> bool + Copy + Unpin,
) -> io::Result<Option<Vec<u8>>> {
    let request = Request {
        tool: FRAME.into(),
        arguments: Default::default(),
    };
    send(&mut Writer::new(host, permitted), &request, MAX_REQUEST).await?;
    let size = host.read_u32().await? as usize;
    if !permitted() {
        return Err(ErrorKind::PermissionDenied.into());
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use tokio::io::{AsyncWriteExt, duplex};

    #[tokio::test]
    async fn lost_lease_blocks_watch_request_and_late_frame_header() {
        let (mut relay, mut mac) = duplex(1024);
        let allowed = Cell::new(false);
        let result = capture(&mut relay, || allowed.get()).await;
        assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
        allowed.set(true);
        let (result, ()) = tokio::join!(capture(&mut relay, || allowed.get()), async {
            let request: Request = receive(&mut mac, MAX_REQUEST).await.unwrap();
            assert_eq!(request.tool, FRAME);
            allowed.set(false);
            mac.write_u32(0).await.unwrap();
        });
        assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
    }
}
