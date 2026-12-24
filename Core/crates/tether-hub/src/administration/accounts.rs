//! A person's address, changed on the hub's own computer: the way out when the hub sends no mail
//! and no other administrator is there to agree.

use std::io::{self, Write};
use std::sync::Arc;

use http::StatusCode;
use serde_json::{Value, json};

use super::{Answer, By, not_saved, ok, only_fields, refusal, text_field, unreadable};
use crate::accounts::{Error, email_change};
use crate::fleet::Shared;

/// Gives whoever has the address `old` the address `new`. Whoever may write the hub's files may
/// do this anyway; nobody else may, so it is refused here as well as where requests arrive.
pub(super) async fn change_email(
    shared: &Arc<Shared>,
    by: &By,
    body: &Value,
    text: bool,
) -> Answer {
    if !matches!(by, By::Local) {
        return refusal(StatusCode::NOT_FOUND, "Nothing here.");
    }
    if let Err(refused) = only_fields(body, &["old", "new"]) {
        return refused;
    }
    let (Ok(Some(old)), Ok(Some(new))) = (text_field(body, "old"), text_field(body, "new")) else {
        return unreadable();
    };
    let (old, new) = (old.to_owned(), new.to_owned());
    let writer = shared.clone();
    let done = tokio::task::spawn_blocking(move || {
        let moved = writer
            .state
            .update(|fleet| fleet.team.change_address(&old, &new))?;
        let ended = email_change::finish(&writer, &moved, None);
        Ok::<_, Error>(json!({"person": moved.person, "name": moved.name, "ended": ended}))
    })
    .await;
    match done {
        Ok(Ok(answer)) => ok(answer, text, write),
        Ok(Err(Error::Store(cause))) => not_saved(&cause),
        Ok(Err(error)) => refusal(StatusCode::BAD_REQUEST, &error.to_string()),
        Err(error) => not_saved(&error),
    }
}

fn write(answer: &Value, out: &mut Vec<u8>) -> io::Result<()> {
    writeln!(
        out,
        "Changed the address of {}. Their browsers have to sign in again with it; their tokens still work.",
        crate::status::plain(answer["name"].as_str().unwrap_or("?"))
    )
}
