use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http::{HeaderMap, Method, Request, Response, StatusCode, header};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tether_hub_link::watch::{Activity, EDGE, socket_config, valid_frame};
use tokio::sync::{broadcast, watch};
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{Message, protocol::Role};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{
    Body, ConnectionPermit, Shared, error, library, member, same_origin, switching,
    websocket_accept,
};
use crate::library::{Actor, Error, Result, denied};
use crate::shares::{Share, Shares};

type Socket = WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>;

/// Live views the hub carries at once. Each holds the latest frame and 100 recent steps.
const FEEDS: usize = 32;
/// Live views one person's tokens publish at once: two runs with all six device slots each, and
/// fewer than half of [`FEEDS`] so that one CI job cannot take every live view from the rest of
/// the team.
const FEEDS_EACH: usize = 12;
/// People watching one live view at once.
const VIEWERS: usize = 4;
/// Of those, the places one person may take, in several tabs or browsers.
const VIEWERS_EACH: usize = 2;
/// Standing links open at once, and how many of those one person may have.
const STANDING: usize = 32;
const STANDING_EACH: usize = 2;
/// How long a standing link stays open.
const STANDING_FOR: Duration = Duration::from_secs(30 * 60);
/// How often a standing link looks whether its device is shared.
const STANDING_EVERY: Duration = Duration::from_millis(500);
/// How long a viewed source may say nothing before its viewers are told.
const STALLED_AFTER: Duration = Duration::from_secs(30);

pub(crate) struct Watches {
    feeds: Mutex<HashMap<Uuid, Feed>>,
    /// One turn for each live view, held by its feed and shared by the person who publishes it.
    turns: Shares,
    /// The places for standing links ([`standing`]).
    standing: Shares,
}

impl Default for Watches {
    fn default() -> Self {
        Self {
            feeds: Mutex::default(),
            turns: Shares::new(FEEDS_EACH, FEEDS),
            standing: Shares::new(STANDING_EACH, STANDING),
        }
    }
}

// A separately generated, short-lived directory handle. It never resolves
// through /api/watch and cannot be exchanged for a private Watch link.
struct Preview {
    id: Uuid,
    started: tokio::time::Instant,
    latest: Option<(tokio::time::Instant, Value)>,
    host: String,
    device: String,
    platform: String,
    hold: Hold,
}

/// Whose hold a shared device is, and until when.
pub(super) struct Hold {
    /// The Mac's and the device's ids, which the standing link names.
    pub host: String,
    pub device: String,
    /// The member whose token holds the device. The agent itself is never named.
    pub owner: String,
    /// When the hold ends whatever its holder does.
    pub cap: Option<tokio::time::Instant>,
    /// When it ends unless its holder renews it.
    pub deadline: Option<watch::Receiver<tokio::time::Instant>>,
}

impl Hold {
    fn until(&self) -> Option<tokio::time::Instant> {
        let deadline = self.deadline.as_ref().map(|deadline| *deadline.borrow());
        self.cap.into_iter().chain(deadline).min()
    }
}

struct Feed {
    preview: Option<Preview>,
    ended: CancellationToken,
    run: Option<String>,
    source: Source,
    slot: u8,
    /// When the source last said anything, even that its screen has not changed.
    heard: tokio::time::Instant,
    _turn: Share,
    viewers: Shares,
    frame: watch::Sender<Option<Bytes>>,
    activity: broadcast::Sender<Message>,
}

impl Drop for Feed {
    fn drop(&mut self) {
        // Closing watch/broadcast alone would let viewers drain buffered
        // frames and actions after the source was removed.
        self.ended.cancel();
    }
}

enum Source {
    Publisher(String),
    Device {
        hash: String,
        session: String,
        writer: Option<String>,
        /// Restrict the unlisted feed to this account, even with its URL.
        owner_only: Option<String>,
    },
}

struct Subscription {
    ended: CancellationToken,
    _place: Share,
    live: Message,
    frames: watch::Receiver<Option<Bytes>>,
    actions: broadcast::Receiver<Message>,
}

impl Watches {
    fn feeds(&self) -> MutexGuard<'_, HashMap<Uuid, Feed>> {
        self.feeds.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Forgets people who publish no live view.
    pub(crate) fn sweep(&self) {
        self.turns.sweep();
        self.standing.sweep();
    }

    /// The grid's id for the device `device` of Mac `host`, while its holder shares it with the
    /// team. A private watch link never shows here.
    fn shared_with_team(&self, host: &str, device: &str) -> Option<Uuid> {
        self.feeds().values().find_map(|feed| {
            let preview = feed.preview.as_ref()?;
            (preview.hold.host == host && preview.hold.device == device).then_some(preview.id)
        })
    }

    /// When feed `id` was last heard from, and until when its device is held.
    fn pulse(&self, id: Uuid) -> Option<(tokio::time::Instant, Option<tokio::time::Instant>)> {
        let feeds = self.feeds();
        let feed = feeds.get(&id)?;
        Some((
            feed.heard,
            feed.preview
                .as_ref()
                .and_then(|preview| preview.hold.until()),
        ))
    }

    pub(crate) fn enforce(&self, team: &crate::accounts::Team) {
        self.feeds().retain(|_, feed| match &feed.source {
            Source::Publisher(hash) => team.api_key_hash(hash, true).is_some(),
            Source::Device { hash, writer, .. } => {
                team.device_key(hash).is_some()
                    && writer
                        .as_deref()
                        .is_none_or(|key| team.api_key_hash(key, true).is_some())
            }
        });
    }

    /// Starts a live view that `source` publishes, in one of the turns of `owner`, the person who
    /// made its token.
    fn register(
        &self,
        run: Option<&str>,
        slot: u8,
        source: Source,
        owner: &str,
    ) -> Result<(Uuid, CancellationToken)> {
        let refused = || Error(StatusCode::CONFLICT, "Cannot start another watch.".into());
        let mut feeds = self.feeds();
        if run.is_some()
            && feeds
                .values()
                .any(|feed| feed.run.as_deref() == run && feed.slot == slot)
        {
            return Err(refused());
        }
        let turn = self.turns.try_take(owner).ok_or_else(refused)?;
        let id = Uuid::new_v4();
        let ended = CancellationToken::new();
        feeds.insert(
            id,
            Feed {
                preview: None,
                ended: ended.clone(),
                run: run.map(str::to_owned),
                source,
                slot,
                heard: tokio::time::Instant::now(),
                _turn: turn,
                viewers: Shares::new(VIEWERS_EACH, VIEWERS),
                frame: watch::channel(None).0,
                activity: broadcast::channel(100).0,
            },
        );
        Ok((id, ended))
    }

    pub(super) fn link_device(
        &self,
        team: &crate::accounts::Team,
        writer_hash: String,
        run: &str,
        fields: &Value,
    ) -> Option<()> {
        let (owner, _) = team.api_key_hash(&writer_hash, true)?;
        let id = Uuid::parse_str(fields["watchId"].as_str()?).ok()?;
        let session = fields["sessionId"].as_str()?;
        let slot = session
            .strip_prefix(run)?
            .strip_prefix('-')?
            .parse::<u8>()
            .ok()?;
        if slot >= 16 || session != format!("{run}-{slot}") {
            return None;
        }
        let mut feeds = self.feeds();
        if feeds
            .values()
            .any(|feed| feed.run.as_deref() == Some(run) && feed.slot == slot)
        {
            return None;
        }
        let feed = feeds.get_mut(&id)?;
        let Source::Device {
            hash,
            session,
            writer,
            owner_only: None,
        } = &mut feed.source
        else {
            return None;
        };
        if feed.run.is_some()
            || fields["deviceId"].as_str()? != session
            || team.device_key(hash)? != owner
        {
            return None;
        }
        feed.run = Some(run.to_owned());
        feed.slot = slot;
        *writer = Some(writer_hash);
        let _ = feed.activity.send(watch_state("live", feed.run.as_deref()));
        Some(())
    }

    /// Takes one of the places to watch feed `id` for `person`.
    fn subscribe(&self, id: Uuid, person: &str) -> std::result::Result<Subscription, &'static str> {
        let feeds = self.feeds();
        let feed = feeds.get(&id).ok_or("ended")?;
        if let Source::Device {
            owner_only: Some(owner),
            ..
        } = &feed.source
            && owner != person
        {
            // As for a missing feed, before reserving a viewer or accessing a frame.
            return Err("ended");
        }
        feed.viewers.sweep();
        Ok(Subscription {
            ended: feed.ended.clone(),
            live: watch_state("live", feed.run.as_deref()),
            _place: feed.viewers.try_take(person).ok_or("full")?,
            frames: feed.frame.subscribe(),
            actions: feed.activity.subscribe(),
        })
    }

    pub(super) fn describe(&self, run: &str, detail: &mut Value) {
        let feeds = self.feeds();
        let mut active: Vec<_> = feeds
            .iter()
            .filter(|(_, feed)| feed.run.as_deref() == Some(run))
            .collect();
        active.sort_by_key(|(_, feed)| feed.slot);
        let ids: Vec<_> = active.iter().map(|(id, _)| id.to_string()).collect();
        detail["watchSessionId"] = json!(ids.first());
        detail["watchSessionIds"] = json!(ids);
        detail["watchDevices"] = Value::Array(active.iter().map(|(id, feed)| {
            json!({"id":id.to_string(), "slot":feed.slot, "sessionId":format!("{run}-{}", feed.slot)})
        }).collect());
    }

    /// Hub expiry has no client finish request. Check at most 32 live
    /// feeds without holding the Watch lock during SQLite queries.
    pub(crate) fn reconcile_runs(&self, database: &rusqlite::Connection) -> rusqlite::Result<()> {
        let runs: std::collections::HashSet<_> = self
            .feeds()
            .values()
            .filter_map(|feed| feed.run.clone())
            .collect();
        if runs.is_empty() {
            return Ok(());
        }
        let mut active = database
            .prepare("SELECT EXISTS(SELECT 1 FROM flow_runs WHERE id=?1 AND status='running')")?;
        for run in runs {
            if !active.query_row([&run], |row| row.get::<_, bool>(0))? {
                self.finish(&run);
            }
        }
        Ok(())
    }

    pub(super) fn finish(&self, run: &str) {
        self.feeds()
            .retain(|_, feed| feed.run.as_deref() != Some(run));
    }
}

pub(super) struct Publication {
    shared: Arc<Shared>,
    id: Uuid,
}

impl Publication {
    pub(super) fn device(
        shared: &Arc<Shared>,
        hash: &str,
        session: &str,
        private: bool,
    ) -> Option<Self> {
        let owner = shared.device_owner(hash)?;
        let (id, _) = shared
            .watches
            .register(
                None,
                0,
                Source::Device {
                    hash: hash.into(),
                    session: session.into(),
                    writer: None,
                    owner_only: private.then(|| owner.clone()),
                },
                &owner,
            )
            .ok()?;
        Some(Self {
            shared: shared.clone(),
            id,
        })
    }

    pub(super) fn list(&self, summary: &Value, hold: Hold) -> bool {
        let (Some(host), Some(device), Some(platform)) = (
            summary["host"].as_str(),
            summary["displayName"].as_str(),
            summary["platform"].as_str(),
        ) else {
            return false;
        };
        let mut feeds = self.shared.watches.feeds();
        let Some(feed) = feeds.get_mut(&self.id) else {
            return false;
        };
        if matches!(
            &feed.source,
            Source::Device {
                owner_only: Some(_),
                ..
            }
        ) {
            return false;
        }
        feed.preview = Some(Preview {
            id: Uuid::new_v4(),
            started: tokio::time::Instant::now(),
            latest: None,
            host: host.to_owned(),
            device: device.to_owned(),
            platform: platform.to_owned(),
            hold,
        });
        true
    }

    /// The Mac answered that the screen has not changed.
    pub(super) fn heard(&self) {
        if let Some(feed) = self.shared.watches.feeds().get_mut(&self.id) {
            feed.heard = tokio::time::Instant::now();
        }
    }

    pub(super) fn id(&self) -> String {
        self.id.to_string()
    }

    pub(super) fn viewed(&self) -> bool {
        self.shared
            .watches
            .feeds()
            .get(&self.id)
            .is_some_and(|feed| feed.frame.receiver_count() > 0)
    }

    /// True only for a publication to a live feed with a subscriber.
    /// This is not an acknowledgement from the viewer's display.
    pub(super) fn frame(&self, bytes: Bytes) -> bool {
        if let Some(feed) = self.shared.watches.feeds().get_mut(&self.id) {
            feed.heard = tokio::time::Instant::now();
            let viewed = feed.frame.receiver_count() > 0;
            feed.frame.send_replace(Some(bytes));
            return viewed;
        }
        false
    }

    pub(super) fn activity(&self, event: Value) {
        if let Some(feed) = self.shared.watches.feeds().get_mut(&self.id) {
            feed.heard = tokio::time::Instant::now();
            if let Some(preview) = &mut feed.preview
                && let Some(step) = redacted_step(&event)
            {
                preview.latest = Some((tokio::time::Instant::now(), step));
            }
            let _ = feed.activity.send(Message::text(event.to_string()));
        }
    }
}

impl Drop for Publication {
    fn drop(&mut self) {
        self.shared.watches.feeds().remove(&self.id);
    }
}

async fn upgrade(request: Request<Incoming>, publishing: bool) -> Option<Socket> {
    let stream = timeout(Duration::from_secs(5), hyper::upgrade::on(request))
        .await
        .ok()?
        .ok()?;
    let config = if publishing {
        socket_config()
    } else {
        socket_config()
            .max_message_size(Some(128))
            .max_frame_size(Some(128))
    };
    Some(WebSocketStream::from_raw_socket(TokioIo::new(stream), Role::Server, Some(config)).await)
}

fn authorized(shared: &Shared, headers: &HeaderMap, run: Option<&str>) -> Result<Actor> {
    if !headers.contains_key(header::AUTHORIZATION) || headers.contains_key(header::ORIGIN) {
        return Err(denied());
    }
    let actor = library::authenticate(shared, &Method::POST, "runs", headers)?;
    if let Some(run) = run {
        let database = shared.history.database();
        crate::runs::writable(&database, &actor, run)?;
        crate::unkept::check_run(&database, run, &["watch", "0"], &Value::Null)?;
    } else {
        crate::unkept::check_watch(&shared.history.database(), &actor.id)?;
    }
    Ok(actor)
}

pub(super) fn publish(
    shared: Arc<Shared>,
    request: Request<Incoming>,
    run: Option<&str>,
    slot: &str,
) -> Response<Body> {
    let Some(accept) = websocket_accept(request.headers()) else {
        return error(&shared, StatusCode::BAD_REQUEST, "Expected a WebSocket.");
    };
    let Ok(slot @ 0..=5) = slot.parse::<u8>() else {
        return error(&shared, StatusCode::BAD_REQUEST, "Invalid device slot.");
    };
    let headers = request.headers().clone();
    let (id, ended) = match authorized(&shared, &headers, run).and_then(|actor| {
        let token = super::bearer(&headers).ok_or_else(denied)?;
        let source = Source::Publisher(crate::secrets::hash(token));
        shared.watches.register(run, slot, source, &actor.id)
    }) {
        Ok(id) => id,
        Err(failure) => return library::failed(&shared, &failure),
    };
    let publication = Publication { shared, id };
    let run = run.map(str::to_owned);
    tokio::spawn(async move {
        let _permit = request.extensions().get::<ConnectionPermit>().cloned();
        let Some(mut socket) = upgrade(request, true).await else {
            return;
        };
        let shared = &publication.shared;
        let ready = json!({
            "id": id.to_string(), "maxLongEdge": EDGE,
            "origin": shared.policy.public().map(|origin| origin.serialized()),
        });
        if !send_live(
            &mut socket,
            Message::text(ready.to_string()),
            Recipient::Publisher,
            &ended,
            &shared.shutdown,
        )
        .await
        {
            return;
        }
        let waiting = tokio::time::sleep(Duration::from_secs(120));
        tokio::pin!(waiting);
        let mut started = run.is_some();
        loop {
            let message = tokio::select! {
                _ = shared.shutdown.cancelled() => return,
                _ = ended.cancelled() => return,
                _ = &mut waiting, if !started => return,
                message = timeout(Duration::from_secs(35), socket.next()) => message,
            };
            let Ok(Some(Ok(message))) = message else {
                return;
            };
            if authorized(shared, &headers, run.as_deref()).is_err() {
                return;
            }
            let mut feeds = shared.watches.feeds();
            let Some(feed) = feeds.get_mut(&id) else {
                return;
            };
            feed.heard = tokio::time::Instant::now();
            match message {
                Message::Binary(bytes) if valid_frame(&bytes) => {
                    started = true;
                    feed.frame.send_replace(Some(bytes));
                }
                Message::Text(text) => {
                    let Some(step) = Activity::parse(&text) else {
                        return;
                    };
                    let _ = feed.activity.send(Message::text(json!(step).to_string()));
                }
                Message::Ping(_) | Message::Pong(_) => {}
                _ => return,
            }
        }
    });
    switching(accept)
}

enum Recipient {
    Publisher,
    Viewer,
}

async fn send_live(
    socket: &mut (impl futures_util::Sink<Message> + Unpin),
    message: Message,
    recipient: Recipient,
    ended: &CancellationToken,
    session: &CancellationToken,
) -> bool {
    let mut started = false;
    let sent = tokio::select! {
        biased;
        _ = ended.cancelled() => false,
        _ = session.cancelled() => false,
        result = async {
            started = true;
            send(socket, message).await
        } => result,
    };
    // A viewer can be revoked between selecting an update and polling its
    // write. Only then is the socket still idle. After a write starts, a
    // terminal message could flush a partially buffered frame.
    if !started && matches!(recipient, Recipient::Viewer) {
        send(socket, state("ended")).await;
    }
    sent
}

async fn send(socket: &mut (impl futures_util::Sink<Message> + Unpin), message: Message) -> bool {
    matches!(
        timeout(Duration::from_secs(4), socket.send(message)).await,
        Ok(Ok(()))
    )
}

fn state(label: &str) -> Message {
    watch_state(label, None)
}

fn watch_state(label: &str, run: Option<&str>) -> Message {
    let mut event = json!({"state":label});
    if let Some(run) = run {
        event["runId"] = json!(run);
    }
    Message::text(event.to_string())
}

pub(super) fn directory(shared: &Shared, headers: &HeaderMap) -> Response<Body> {
    let Some(user) = member(shared, headers) else {
        return error(
            shared,
            StatusCode::UNAUTHORIZED,
            "Sign in to view Live Grid.",
        );
    };
    let fleet = shared.fleet();
    if fleet.team.actor(&user.key).is_none() {
        return error(
            shared,
            StatusCode::UNAUTHORIZED,
            "Sign in to view Live Grid.",
        );
    }
    shared.watches.enforce(&fleet.team);
    let people = fleet.team.contributors();
    let items: Vec<_> = shared
        .watches
        .feeds()
        .values()
        .filter_map(|feed| {
            let preview = feed.preview.as_ref()?;
            let mut item = json!({
                "id":preview.id.to_string(), "host":preview.host, "device":preview.device,
                "platform":preview.platform, "elapsed":preview.started.elapsed().as_secs(),
                "latest":preview.latest.as_ref().map(|(_, event)| event),
                "age":preview.latest.as_ref().map(|(at, _)| at.elapsed().as_secs())
            });
            held_by(
                &mut item,
                people.get(preview.hold.owner.as_str()).copied(),
                preview.hold.until(),
            );
            Some(item)
        })
        .collect();
    super::json_response(shared, StatusCode::OK, json!({"items":items}))
}

/// Adds whose hold a card shows and how long it lasts, each only when it is known.
fn held_by(item: &mut Value, owner: Option<&str>, until: Option<tokio::time::Instant>) {
    if let Some(owner) = owner {
        item["owner"] = json!(owner);
    }
    if let Some(until) = until {
        let left = until.saturating_duration_since(tokio::time::Instant::now());
        item["ends_in_seconds"] = json!(left.as_secs());
    }
}

/// What one viewer was told about whether the feed goes on.
struct Progress {
    joined: tokio::time::Instant,
    stalled: bool,
    ends: Option<tokio::time::Instant>,
}

impl Progress {
    const STALLED: &str = "stalled";
    const LIVE: &str = "live";

    fn new(ends: Option<tokio::time::Instant>) -> Self {
        Self {
            joined: tokio::time::Instant::now(),
            stalled: false,
            ends,
        }
    }

    /// The state to tell the viewer now, if it is news: the source was last heard from at `heard`
    /// and the hold ends at `ends`. Nobody asks a source for pictures while nobody watches, so
    /// what counts is its silence since this viewer came.
    fn look(
        &mut self,
        heard: tokio::time::Instant,
        ends: Option<tokio::time::Instant>,
    ) -> Option<&'static str> {
        let silent = heard.max(self.joined).elapsed() >= STALLED_AFTER;
        let renewed = std::mem::replace(&mut self.ends, ends) != ends;
        let was = std::mem::replace(&mut self.stalled, silent);
        match (was, silent) {
            (false, true) => Some(Self::STALLED),
            (true, false) => Some(Self::LIVE),
            (false, false) if renewed => Some(Self::LIVE),
            _ => None,
        }
    }
}

/// The message a viewer of feed `id` starts with, and gets again once the feed goes on after a
/// pause or its hold is renewed. The team is read first: its lock comes before the feeds'.
fn live_state(shared: &Shared, id: Uuid, grid: bool) -> Message {
    if !grid {
        let feeds = shared.watches.feeds();
        return watch_state("live", feeds.get(&id).and_then(|feed| feed.run.as_deref()));
    }
    let fleet = shared.fleet();
    let people = fleet.team.contributors();
    let mut event = json!({"state":"live"});
    if let Some(preview) = shared
        .watches
        .feeds()
        .get(&id)
        .and_then(|feed| feed.preview.as_ref())
    {
        held_by(
            &mut event,
            people.get(preview.hold.owner.as_str()).copied(),
            preview.hold.until(),
        );
    }
    Message::text(event.to_string())
}

// Re-validate against the narrow Activity schema even if the private
// Watch link permits extra capture details or a verified YAML export.
fn preview_action(message: &Message) -> Option<Message> {
    let text = message.to_text().ok()?;
    if text.len() > 4096 {
        return None;
    }
    let value: Value = serde_json::from_str(text).ok()?;
    Some(Message::text(redacted_step(&value)?.to_string()))
}

fn redacted_step(value: &Value) -> Option<Value> {
    let mut fields = serde_json::Map::new();
    for key in [
        "flow",
        "step",
        "direct",
        "action",
        "status",
        "characters",
        "point",
        "end",
    ] {
        if let Some(field) = value.get(key) {
            fields.insert(key.into(), field.clone());
        }
    }
    let event = Activity::parse(&Value::Object(fields).to_string())?;
    Some(json!(event))
}

pub(super) fn view(
    shared: Arc<Shared>,
    request: Request<Incoming>,
    id: &str,
    grid: bool,
) -> Response<Body> {
    let headers = request.headers().clone();
    if !same_origin(&shared, &headers) {
        return error(
            &shared,
            StatusCode::FORBIDDEN,
            "Open the watch link on this hub.",
        );
    }
    let Some((user, person)) = member(&shared, &headers).and_then(|user| {
        let person = shared.fleet().team.actor(&user.key)?.id;
        Some((user, person))
    }) else {
        return error(
            &shared,
            StatusCode::UNAUTHORIZED,
            "Sign in to watch this session.",
        );
    };
    let (Ok(id), Some(accept)) = (Uuid::parse_str(id), websocket_accept(&headers)) else {
        return error(
            &shared,
            StatusCode::BAD_REQUEST,
            "Invalid watch link or socket.",
        );
    };
    shared.watches.enforce(&shared.fleet().team);
    let feed = if grid {
        shared
            .watches
            .feeds()
            .iter()
            .find_map(|(private, feed)| (feed.preview.as_ref()?.id == id).then_some(*private))
    } else {
        Some(id)
    };
    let subscription = feed
        .ok_or("ended")
        .and_then(|key| shared.watches.subscribe(key, &person));
    tokio::spawn(async move {
        let _permit = request.extensions().get::<ConnectionPermit>().cloned();
        let Some(mut socket) = upgrade(request, false).await else {
            return;
        };
        let (mut viewer, key) = match (subscription, feed) {
            (Ok(viewer), Some(key)) => (viewer, key),
            (subscription, _) => {
                let reason = subscription.err().unwrap_or("ended");
                send(&mut socket, state(reason)).await;
                return;
            }
        };
        viewer.frames.mark_changed();
        let mut check = tokio::time::interval(Duration::from_secs(10));
        let mut actions_open = true;
        let mut last_reply = tokio::time::Instant::now();
        let mut pulse = tokio::time::interval(Duration::from_secs(1));
        pulse.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let ends = shared.watches.pulse(key).and_then(|(_, ends)| ends);
        let mut progress = Progress::new(ends.filter(|_| grid));
        if !send_live(
            &mut socket,
            if grid {
                live_state(&shared, key, true)
            } else {
                viewer.live
            },
            Recipient::Viewer,
            &viewer.ended,
            &user.cancel,
        )
        .await
        {
            return;
        }
        loop {
            let message = tokio::select! {
                biased;
                _ = shared.shutdown.cancelled() => return,
                _ = user.cancel.cancelled() => break,
                _ = viewer.ended.cancelled() => break,
                incoming = socket.next() => match incoming {
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {
                        last_reply = tokio::time::Instant::now();
                        continue;
                    },
                    _ => return,
                },
                _ = check.tick() => {
                    if last_reply.elapsed() >= Duration::from_secs(30) || member(&shared, &headers).is_none() { break }
                    Message::Ping(Bytes::new())
                },
                _ = pulse.tick() => {
                    let Some((heard, ends)) = shared.watches.pulse(key) else { continue };
                    match progress.look(heard, ends.filter(|_| grid)) {
                        Some(Progress::STALLED) => state(Progress::STALLED),
                        Some(_) => {
                            // A page waits for a picture after `live`: it gets the latest again.
                            viewer.frames.mark_changed();
                            live_state(&shared, key, grid)
                        }
                        None => continue,
                    }
                },
                action = viewer.actions.recv(), if actions_open => match action {
                    Ok(action) if grid => match preview_action(&action) {
                        Some(action) => action,
                        None => continue,
                    },
                    Ok(action) => action,
                    Err(broadcast::error::RecvError::Lagged(_)) if grid => state("lagged"),
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let feeds = shared.watches.feeds();
                        watch_state("lagged", feeds.get(&id).and_then(|feed| feed.run.as_deref()))
                    }
                    Err(_) => {
                        actions_open = false;
                        continue;
                    },
                },
                updated = viewer.frames.changed() => {
                    if updated.is_err() { break }
                    if std::mem::take(&mut progress.stalled) {
                        // The picture says the feed goes on; its viewers hear that first.
                        viewer.frames.mark_changed();
                        let live = live_state(&shared, key, grid);
                        if !send_live(&mut socket, live, Recipient::Viewer, &viewer.ended, &user.cancel).await {
                            return;
                        }
                        continue;
                    }
                    let Some(frame) = viewer.frames.borrow_and_update().clone() else { continue };
                    Message::Binary(frame)
                },
            };
            if !send_live(
                &mut socket,
                message,
                Recipient::Viewer,
                &viewer.ended,
                &user.cancel,
            )
            .await
            {
                return;
            }
        }
        send(&mut socket, state("ended")).await;
    });
    switching(accept)
}

/// A device's id as an address names it.
pub(super) fn device_id(text: &str) -> Option<String> {
    String::from_utf8(super::percent_decode(text)?)
        .ok()
        .filter(|id| !id.is_empty() && id.len() <= 256)
}

/// `GET /api/watch/device/<host>/<device>`: says when a device is shared with the team, for a page
/// that wants to show it whenever an agent uses it. It only ever names the card the grid shows
/// every member; a watch link that was not shared with the team, or a device the hub does not
/// know, looks like a device nobody shares.
pub(super) fn standing(
    shared: Arc<Shared>,
    request: Request<Incoming>,
    host: &str,
    device: &str,
) -> Response<Body> {
    let headers = request.headers().clone();
    if !same_origin(&shared, &headers) {
        return error(
            &shared,
            StatusCode::FORBIDDEN,
            "Open the watch link on this hub.",
        );
    }
    let Some((user, person)) = member(&shared, &headers).and_then(|user| {
        let person = shared.fleet().team.actor(&user.key)?.id;
        Some((user, person))
    }) else {
        return error(
            &shared,
            StatusCode::UNAUTHORIZED,
            "Sign in to watch this device.",
        );
    };
    let device = device_id(device);
    let (Some(device), Some(accept)) = (device, websocket_accept(&headers)) else {
        return error(
            &shared,
            StatusCode::BAD_REQUEST,
            "Invalid watch link or socket.",
        );
    };
    if !shared.knows_host(host) {
        return error(&shared, StatusCode::NOT_FOUND, "No such Mac.");
    }
    shared.watches.standing.sweep();
    let place = shared.watches.standing.try_take(&person);
    let host = host.to_owned();
    tokio::spawn(async move {
        let _permit = request.extensions().get::<ConnectionPermit>().cloned();
        let Some(mut socket) = upgrade(request, false).await else {
            return;
        };
        let Some(_place) = place else {
            send(&mut socket, state("full")).await;
            return;
        };
        let over = tokio::time::sleep(STANDING_FOR);
        tokio::pin!(over);
        let mut look = tokio::time::interval(STANDING_EVERY);
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut check = tokio::time::interval(Duration::from_secs(10));
        let mut last_reply = tokio::time::Instant::now();
        // What the page was told last; nothing yet.
        let mut told: Option<Option<Uuid>> = None;
        loop {
            let message = tokio::select! {
                biased;
                _ = shared.shutdown.cancelled() => return,
                _ = user.cancel.cancelled() => break,
                _ = &mut over => break,
                incoming = socket.next() => match incoming {
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {
                        last_reply = tokio::time::Instant::now();
                        continue;
                    }
                    _ => return,
                },
                _ = look.tick() => {
                    let current = shared.watches.shared_with_team(&host, &device);
                    if told == Some(current) {
                        continue;
                    }
                    told = Some(current);
                    match current {
                        None => state("waiting"),
                        Some(id) => Message::text(
                            json!({"state":"live", "grid":id.to_string()}).to_string(),
                        ),
                    }
                }
                _ = check.tick() => {
                    if last_reply.elapsed() >= Duration::from_secs(30)
                        || member(&shared, &headers).is_none()
                        || !shared.knows_host(&host)
                    {
                        break;
                    }
                    Message::Ping(Bytes::new())
                }
            };
            if !send(&mut socket, message).await {
                return;
            }
        }
        send(&mut socket, state("ended")).await;
    });
    switching(accept)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashboard_never_inherits_watch_link_exports_or_run_details() {
        let message = |event: Value| Message::text(event.to_string());
        let step = json!({"action":"swipe","point":[0.1,0.2],"end":[0.8,0.9],"flow":2,"step":4,"status":"running"});
        let mut rich = step.clone();
        rich["verification"] = json!({"name":"private"});
        rich["result"] = json!({"yaml":"private"});
        assert_eq!(preview_action(&message(rich)), Some(message(step)));
        assert!(preview_action(&message(json!({"result":{"yaml":"private"}}))).is_none());
        assert!(preview_action(&watch_state("live", Some("private"))).is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn a_viewer_hears_once_that_a_feed_stalled_and_once_that_it_goes_on() {
        use tokio::time::{Instant, advance};
        let old = Instant::now();
        advance(Duration::from_secs(600)).await;
        // Nobody watched for ten minutes: the silence counts from when this viewer came.
        let mut progress = Progress::new(None);
        assert_eq!(progress.look(old, None), None);
        advance(STALLED_AFTER - Duration::from_secs(1)).await;
        assert_eq!(progress.look(old, None), None);
        advance(Duration::from_secs(1)).await;
        assert_eq!(progress.look(old, None), Some("stalled"));
        advance(Duration::from_secs(60)).await;
        assert_eq!(progress.look(old, None), None);
        // A renewal does not say that a silent feed is live.
        let ends = Some(Instant::now() + Duration::from_secs(90));
        assert_eq!(progress.look(old, ends), None);
        assert_eq!(progress.look(Instant::now(), ends), Some("live"));
        assert_eq!(progress.look(Instant::now(), ends), None);
        let later = Some(Instant::now() + Duration::from_secs(900));
        assert_eq!(progress.look(Instant::now(), later), Some("live"));
        assert_eq!(progress.look(Instant::now(), later), None);
    }

    #[test]
    fn one_person_cannot_take_every_standing_link() {
        let watches = Watches::default();
        let mine: Vec<_> = (0..STANDING_EACH)
            .map(|_| watches.standing.try_take("person-a").unwrap())
            .collect();
        assert!(watches.standing.try_take("person-a").is_none());
        let others: Vec<_> = (0..STANDING - STANDING_EACH)
            .map(|n| watches.standing.try_take(&format!("person-{n}")).unwrap())
            .collect();
        assert!(watches.standing.try_take("person-z").is_none());
        drop((mine, others));
        assert!(watches.standing.try_take("person-z").is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_viewer_retired_before_the_first_poll_of_a_ping_receives_only_ended() {
        for retire_feed in [false, true] {
            let ended = CancellationToken::new();
            let session = CancellationToken::new();
            let (reader, writer) = tokio::io::duplex(1024);
            let mut socket = WebSocketStream::from_raw_socket(writer, Role::Server, None).await;
            let mut viewer = WebSocketStream::from_raw_socket(reader, Role::Client, None).await;
            // The heartbeat was selected, but the run or membership ended
            // before the task started writing it.
            let ping = send_live(
                &mut socket,
                Message::Ping(Bytes::new()),
                Recipient::Viewer,
                &ended,
                &session,
            );
            if retire_feed {
                ended.cancel();
            } else {
                session.cancel();
            }
            assert!(!ping.await);
            drop(socket);
            assert_eq!(viewer.next().await.unwrap().unwrap(), state("ended"));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_reader_does_not_queue_old_pictures_or_hold_up_the_next_viewer() {
        use futures_util::FutureExt;
        use tether_hub_link::watch::FRAME_LIMIT;

        let watches = Watches::default();
        let (id, ended) = watches
            .register(None, 0, Source::Publisher("source".into()), "owner")
            .unwrap();
        let mut slow = watches.subscribe(id, "first").unwrap();
        let mut fast = watches.subscribe(id, "second").unwrap();
        let session = CancellationToken::new();
        let config = socket_config();
        assert_eq!(config.max_write_buffer_size, FRAME_LIMIT + 1024);
        let (writer, _reader) = tokio::io::duplex(1);
        let mut socket = WebSocketStream::from_raw_socket(writer, Role::Server, Some(config)).await;
        let start = tokio::time::Instant::now();
        let write = send_live(
            &mut socket,
            Message::binary(vec![0; FRAME_LIMIT]),
            Recipient::Viewer,
            &ended,
            &session,
        );
        tokio::pin!(write);
        assert!(write.as_mut().now_or_never().is_none());

        for number in 1..=8 {
            let image = Bytes::from(vec![number; FRAME_LIMIT]);
            let previous = watches.feeds()[&id].frame.send_replace(Some(image.clone()));
            // No viewer keeps a copy of the previous update while a write is blocked.
            assert!(previous.is_none_or(|bytes| bytes.is_unique()));
            fast.frames.changed().await.unwrap();
            assert_eq!(fast.frames.borrow_and_update().as_ref(), Some(&image));
        }
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert!(!write.await);
        assert_eq!(start.elapsed(), Duration::from_secs(4));
        slow.frames.changed().await.unwrap();
        assert_eq!(slow.frames.borrow_and_update().as_ref().unwrap()[0], 8);
        assert!(!slow.frames.has_changed().unwrap());
        assert!(!ended.is_cancelled());
    }

    #[tokio::test(start_paused = true)]
    async fn retiring_a_feed_or_viewer_interrupts_blocked_writes_without_draining_backlog() {
        use futures_util::FutureExt;
        for retire_feed in [false, true] {
            let watches = Watches::default();
            let (id, _) = watches
                .register(
                    Some("run"),
                    0,
                    Source::Publisher("source".into()),
                    "person-a",
                )
                .unwrap();
            let viewer = watches.subscribe(id, "person-a").unwrap();
            let neighbor = watches.subscribe(id, "person-b").unwrap();
            let session = CancellationToken::new();
            let (writer, _stalled_reader) = tokio::io::duplex(1);
            let mut socket = WebSocketStream::from_raw_socket(writer, Role::Server, None).await;
            let start = tokio::time::Instant::now();
            let write = send_live(
                &mut socket,
                Message::Binary(Bytes::from_static(b"frame")),
                Recipient::Viewer,
                &viewer.ended,
                &session,
            );
            tokio::pin!(write);
            assert!(write.as_mut().now_or_never().is_none());
            if retire_feed {
                watches.finish("run");
            } else {
                session.cancel();
            }
            assert_eq!(write.as_mut().now_or_never(), Some(false));
            assert_eq!(neighbor.ended.is_cancelled(), retire_feed);
            // A publisher must receive neither a ready message nor a viewer event.
            let (writer, mut reader) = tokio::io::duplex(1024);
            let mut fresh = WebSocketStream::from_raw_socket(writer, Role::Server, None).await;
            assert!(
                !send_live(
                    &mut fresh,
                    state("ready"),
                    Recipient::Publisher,
                    &viewer.ended,
                    &session
                )
                .await
            );
            drop(fresh);
            let mut byte = [0];
            assert_eq!(
                tokio::io::AsyncReadExt::read(&mut reader, &mut byte)
                    .await
                    .unwrap(),
                0
            );
            assert_eq!(tokio::time::Instant::now(), start);
        }
    }

    #[test]
    fn expiring_a_report_drops_its_viewers_and_preserves_independent_feeds() {
        let scratch = tempfile::tempdir().unwrap();
        let history = crate::history::History::open(scratch.path(), 100).unwrap();
        let db = history.database();
        db.execute_batch("INSERT INTO flow_runs(id,owner,author,client,reset_requested,created_at,updated_at,report_deadline)
            VALUES ('due','m','tester','cli',0,100,100,280), ('alive','m','tester','cli',0,100,100,281);").unwrap();
        let watches = Watches::default();
        let open = |run| {
            watches
                .register(run, 0, Source::Publisher("writer".into()), "person-a")
                .unwrap()
                .0
        };
        let due = open(Some("due"));
        let active = open(Some("alive"));
        let replay = open(None);
        let viewer = watches.subscribe(due, "person-a").unwrap();
        crate::runs::expire_reports(&db, 280).unwrap();
        watches.reconcile_runs(&db).unwrap();
        assert!(viewer.frames.has_changed().is_err());
        assert!(watches.subscribe(due, "person-a").is_err());
        assert!(watches.subscribe(active, "person-a").is_ok());
        assert!(watches.subscribe(replay, "person-a").is_ok());
    }

    /// Any member can make a few write tokens: three of them must not hold every live view.
    #[test]
    fn a_few_tokens_cannot_take_every_live_view() {
        let watches = Watches::default();
        let mut taken = 0;
        for token in ["ci-1", "ci-2", "ci-3"] {
            while watches
                .register(None, 0, Source::Publisher(token.into()), "person-a")
                .is_ok()
            {
                taken += 1;
            }
        }
        assert!(
            watches
                .register(
                    None,
                    0,
                    Source::Publisher("someone-else".into()),
                    "person-b"
                )
                .is_ok(),
            "three tokens hold all {taken} live views"
        );
    }

    /// One token publishes as many live views as its person: two runs with six devices each.
    #[test]
    fn one_token_publishes_two_full_runs_and_a_live_view_ending_frees_its_turn() {
        let watches = Watches::default();
        let feeds = (0..FEEDS_EACH)
            .map(|_| {
                watches
                    .register(None, 0, Source::Publisher("ci".into()), "person-a")
                    .unwrap()
                    .0
            })
            .collect::<Vec<_>>();
        let another = || watches.register(None, 0, Source::Publisher("ci".into()), "person-a");
        assert!(another().is_err());
        watches.feeds().remove(&feeds[0]);
        assert!(another().is_ok());
    }

    /// One person opening a live view in many tabs leaves places for the rest of the team.
    #[test]
    fn one_person_cannot_take_every_place_to_watch_a_live_view() {
        let watches = Watches::default();
        let (id, _) = watches
            .register(None, 0, Source::Publisher("ci".into()), "person-a")
            .unwrap();
        let mine = (0..VIEWERS_EACH)
            .map(|_| watches.subscribe(id, "person-a").unwrap())
            .collect::<Vec<_>>();
        assert_eq!(watches.subscribe(id, "person-a").err(), Some("full"));
        let others = [
            watches.subscribe(id, "person-b").unwrap(),
            watches.subscribe(id, "person-c").unwrap(),
        ];
        assert_eq!(watches.subscribe(id, "person-d").err(), Some("full"));
        drop(mine);
        assert!(watches.subscribe(id, "person-d").is_ok());
        drop(others);
    }
}
