//! Updates of Tether on the Macs from the fleet page: the same request as `tether hub host
//! update` (see [`crate::updates`]), and how far it is.

use std::sync::Arc;

use http::StatusCode;
use serde_json::{Value, json};
use tether_update::Version;

use super::editing::{changing, flag};
use super::{Answer, By, coded, ok, only_fields, refusal, unreadable};
use crate::components::NotTaken;
use crate::fleet::Shared;
use crate::updates::{self, Ask};

/// The most Macs one request names.
const MAX_HOSTS: usize = 1000;

/// Begins the update `body` asks for, or says with `dry_run` what it would do.
pub(super) async fn begin(shared: &Arc<Shared>, by: &By, body: Value, text: bool) -> Answer {
    let (ask, dry_run) = match read(&body) {
        Ok(read) => read,
        Err(refused) => return refused,
    };
    // The request goes on in the runtime of the hub, not in the thread that may wait for files.
    let runtime = tokio::runtime::Handle::current();
    changing(shared, by, move |shared, by| {
        let _entered = runtime.enter();
        if dry_run {
            let plan = updates::plan(shared, &ask).map_err(refused)?;
            return Ok(ok(plan, text, updates::write_view));
        }
        let (_, view) = match updates::begin(shared, &ask, by) {
            Ok(view) => ok(view, text, updates::write_view),
            Err(error) => {
                let running = (error.status == StatusCode::CONFLICT)
                    .then(|| shared.updates.latest())
                    .flatten();
                let (status, mut answer) = refused(error);
                if let Some(running) = running {
                    answer["error"] =
                        json!("The hub already updates Macs, one after the other. Wait for it.");
                    answer["id"] = running["id"].clone();
                }
                return Err((status, answer));
            }
        };
        Ok((StatusCode::ACCEPTED, view))
    })
    .await
}

fn refused(error: NotTaken) -> Answer {
    coded(error.status, error.code, &error.message)
}

fn read(body: &Value) -> Result<(Ask, bool), Answer> {
    only_fields(body, &["hosts", "all", "version", "now", "dry_run"])?;
    let hosts = super::ids_field(body, "hosts")?.unwrap_or_default();
    if hosts.len() > MAX_HOSTS {
        return Err(unreadable());
    }
    let version = match super::text_field(body, "version")? {
        None => None,
        Some(text) => Some(Version::parse(text).ok_or_else(|| {
            refusal(
                StatusCode::BAD_REQUEST,
                "Give a released version of Tether, such as 1.2.3.",
            )
        })?),
    };
    let ask = Ask {
        hosts: hosts.into_iter().map(str::to_owned).collect(),
        all_hosts: flag(body, "all")?,
        version,
        now: flag(body, "now")?,
    };
    Ok((ask, flag(body, "dry_run")?))
}

/// How far the update `id` is; `latest` is the last one that was asked for.
pub(super) fn progress(shared: &Shared, id: &str, text: bool) -> Answer {
    let view = match id {
        "latest" => shared.updates.latest(),
        id => shared.updates.view(id),
    };
    match view {
        Some(view) => ok(view, text, updates::write_view),
        None => refusal(
            StatusCode::NOT_FOUND,
            "The hub does not know this update. It keeps the last eight and forgets them when it starts again. A Mac that was at it goes on by itself; the list of Macs says which version each runs.",
        ),
    }
}
