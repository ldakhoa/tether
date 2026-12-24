//! `GET /api/operations/events/stream` and `GET /api/v1/admin/events/stream`: the event history
//! as server-sent events. A listener gets what the list with the same query holds, and then every
//! event the moment it is in the history.
//!
//! The ID of an event is the cursor behind it, so a listener that lost its connection goes on in
//! the history itself, also after the hub started again. Everything is read from the database, on
//! the connection for long reads: whatever happens in the fleet never waits for a listener.
use std::sync::atomic::Ordering;

use super::super::listening::{self, Listening, QUIET_TICKS, Sender};
use super::*;
use crate::administration::By;
use crate::journal::Page;
use crate::operations::events::SelectError;

/// The most listeners of one person, their tokens included, and of the hub.
const PER_PERSON: usize = 4;
const IN_ALL: usize = 32;

/// Whoever listens, asked again as long as they do whether they may.
pub(in crate::http) enum Listener {
    Administrator(By),
    /// A token made to read the operational history, by its hash.
    Operations(String),
}

impl Listener {
    fn allowed(&self, shared: &Shared) -> bool {
        match self {
            Self::Administrator(by) => by.allowed(shared),
            Self::Operations(hash) => shared.fleet().team.operations_token(hash).is_some(),
        }
    }

    /// The ID of the person who listens. A token listens for its owner.
    fn person(&self, shared: &Shared) -> Option<String> {
        let team = shared.fleet().team;
        let token = match self {
            // `member.id` is the name Macs know a session by, not the person's.
            Self::Administrator(By::Person(member)) => {
                return team.actor(&member.key).map(|actor| actor.id);
            }
            Self::Administrator(by) => by.actor()?,
            Self::Operations(hash) => team.operations_token(hash)?,
        };
        team.token_owners().remove(token).map(|(_, owner)| owner)
    }
}

/// A page of the history as `options` ask for it, and the stream its cursors belong to.
async fn read(
    shared: &Arc<Shared>,
    options: &Options,
) -> Result<(Page, String), Option<&'static str>> {
    let turn = shared.history.turn().await;
    let (reader, options) = (shared.clone(), options.clone());
    let read = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        crate::operations::events::select(&reader.history.reader(), &options)
    });
    match read.await {
        Ok(Ok(page)) => Ok(page),
        Ok(Err(SelectError::Cursor(message))) => Err(Some(message)),
        _ => Err(None),
    }
}

/// `page` as it goes over the wire. An event has no name of its own there: a listener would have
/// to know every name to hear them all, and miss those of a newer hub.
fn written(page: &Page, stream: &str, text: bool) -> String {
    let mut out = String::new();
    for entry in &page.entries {
        let mut data = json!(entry);
        if text {
            data["text"] = json!(entry.line().unwrap_or_default());
        }
        out.push_str(&format!(
            "id: {stream}:{}\ndata: {data}\n\n",
            entry.sequence()
        ));
    }
    out
}

/// Answers `listener` with the stream its query asks for.
pub(in crate::http) async fn follow(
    shared: Arc<Shared>,
    listener: Listener,
    request: &Request<Incoming>,
) -> Response<Body> {
    let refused = |message: &str| error(&shared, StatusCode::BAD_REQUEST, message);
    let names = ["lines", "since", "after", "event", "host", "format"];
    let Some(pairs) = query(request, &names) else {
        return refused("Check the query.");
    };
    let get = |name: &str| pairs.get(name).map(String::as_str);
    let text = match get("format") {
        None | Some("json") => false,
        Some("text") => true,
        Some(_) => return refused("Ask for format json or text."),
    };
    let Ok(last) = listening::last_event(request.headers()) else {
        return refused("Last-Event-ID names no event.");
    };
    // A browser connects again with the query it began with: what it saw last counts then.
    let (since, after) = match last {
        Some(id) => (None, Some(id)),
        None => (get("since"), get("after")),
    };
    let mut options = match Options::parse(get("lines"), since, after, true)
        .and_then(|options| options.filters(get("event"), get("host"), false))
    {
        Ok(options) => options,
        Err(message) => return refused(&message),
    };
    options.resolve_host(&shared.fleet().hosts);
    let listening = listener
        .person(&shared)
        .and_then(|person| (shared.operations.listeners).admit(&[(person, PER_PERSON)], IN_ALL));
    let Some(listening) = listening else {
        return error(
            &shared,
            StatusCode::TOO_MANY_REQUESTS,
            "Too many listeners. Close one, or read the events without following them.",
        );
    };
    // Asked for before the page is read, so that nothing saved meanwhile is overlooked.
    let saved = shared.operations.saved.load(Ordering::Acquire);
    let (page, stream) = match read(&shared, &options).await {
        Ok(read) => read,
        Err(Some(expired)) => return error(&shared, StatusCode::GONE, expired),
        Err(None) => {
            return error(
                &shared,
                StatusCode::SERVICE_UNAVAILABLE,
                "The event history cannot be read now.",
            );
        }
    };
    let (sender, response) = listening::open(&shared);
    let first = written(&page, &stream, text);
    options.go_on(&stream, page.sequence);
    let following = Following {
        shared,
        listener,
        options,
        text,
        saved,
        more: page.more,
        _listening: listening,
    };
    tokio::spawn(following.tell(first, sender));
    response
}

struct Following {
    shared: Arc<Shared>,
    listener: Listener,
    options: Options,
    text: bool,
    /// How often events had been saved before the last look.
    saved: u64,
    more: bool,
    _listening: Listening,
}

impl Following {
    /// Sends the events until the listener leaves or does not read them, or may not see them any
    /// more.
    async fn tell(mut self, first: String, sender: Sender) {
        let mut text = first;
        // The first answer says something in any case, with the place to go on from.
        let mut quiet = QUIET_TICKS;
        loop {
            if text.is_empty() && quiet >= QUIET_TICKS {
                // Shows that the connection works, and where to go on: with a filter, much may
                // have happened that was not for this listener.
                text = match self.options.after() {
                    Some((stream, sequence)) => format!(":\nid: {stream}:{sequence}\n\n"),
                    None => ":\n\n".to_owned(),
                };
            }
            if !text.is_empty() {
                quiet = 0;
                if !sender.send(std::mem::take(&mut text)).await {
                    return;
                }
            }
            if !self.more && !sender.tick().await {
                return;
            }
            if !self.listener.allowed(&self.shared) {
                return;
            }
            quiet += 1;
            let saved = self.shared.operations.saved.load(Ordering::Acquire);
            if !self.more && saved == self.saved {
                continue;
            }
            match read(&self.shared, &self.options).await {
                Ok((page, stream)) => {
                    text = written(&page, &stream, self.text);
                    self.options.go_on(&stream, page.sequence);
                    self.more = page.more;
                    self.saved = saved;
                }
                // It fell so far behind that events are gone: the next request says so.
                Err(Some(_)) => return,
                // Looked for again with the next tick.
                Err(None) => {
                    self.more = false;
                    self.saved = u64::MAX;
                }
            }
        }
    }
}
