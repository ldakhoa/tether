use std::io;

use http::StatusCode;
use rusqlite::{Connection, Row, params};
use serde_json::{Value, json};
use tokio_rustls::TlsConnector;

use crate::StartError;
use crate::history::History;
use crate::library::{Error, Result, invalid, missing};

mod delivery;
pub(crate) use delivery::{
    LIFETIME, Outcome, RETRIES, TIMEOUT, allowed, connector, exchange, prune, public, run,
    signature,
};

const MAX_WEBHOOKS: usize = 32;
const CONFIG: &str = "review-hooks.json";

/// One destination the operator approved.
#[derive(Debug, serde::Deserialize)]
#[serde(untagged)]
enum Entry {
    Url(String),
    Receiver(Receiver),
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Receiver {
    url: String,
    /// Whether it may be on a private or loopback address.
    #[serde(default)]
    private: bool,
}

pub(crate) fn configure(
    history: &History,
) -> std::result::Result<Option<TlsConnector>, StartError> {
    let invalid_config = || {
        StartError::Config(format!(
            "Use a JSON array of up to {MAX_WEBHOOKS} distinct HTTPS destinations in {CONFIG}. See docs/review-hooks.md."
        ))
    };
    let path = history.path().with_file_name(CONFIG);
    let entries: Vec<Entry> = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| invalid_config())?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(_) => return Err(StartError::Config(format!("Could not read {CONFIG}."))),
    };
    let urls: Vec<(String, bool)> = entries
        .into_iter()
        .map(|entry| match entry {
            Entry::Url(url) => (url, false),
            Entry::Receiver(receiver) => (receiver.url, receiver.private),
        })
        .collect();
    if urls.len() > MAX_WEBHOOKS || urls.iter().any(|(url, _)| destination(url).is_none()) {
        return Err(invalid_config());
    }
    // Reaching into the network is new power, so the file that grants it must be the
    // operator's own, as `alerts.json` must be.
    if urls.iter().any(|(_, private)| *private) {
        crate::alerts::private_file(&path, CONFIG).map_err(StartError::Config)?;
    }
    let connector = (!urls.is_empty())
        .then(delivery::connector)
        .transpose()
        .map_err(|_| StartError::Config("Could not set up TLS for review webhooks.".into()))?;
    approve(&mut history.database(), &urls).map_err(|_| invalid_config())?;
    Ok(connector)
}

fn approve(database: &mut Connection, urls: &[(String, bool)]) -> rusqlite::Result<()> {
    let transaction = database.transaction()?;
    transaction.execute(
        "CREATE TEMP TABLE approved_hooks(url TEXT PRIMARY KEY, private INTEGER NOT NULL)",
        [],
    )?;
    for (url, private) in urls {
        transaction.execute(
            "INSERT INTO approved_hooks VALUES(?1,?2)",
            params![url, private],
        )?;
    }
    transaction.execute(
        "UPDATE webhooks SET enabled=0 WHERE url NOT IN (SELECT url FROM approved_hooks)",
        [],
    )?;
    transaction.commit()
}

pub(crate) fn destination(url: &str) -> Option<(&str, &str)> {
    let address = url.strip_prefix("https://")?;
    let (host, path) = address.split_at(address.find('/')?);
    let domain = host.rsplit_once('.')?.1;
    if url.len() > 2048
        || host.len() > 253
        || matches!(domain, "localhost" | "local" | "internal" | "arpa")
        || !domain.bytes().all(|byte| byte.is_ascii_lowercase())
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
        || path.contains("//")
        || path.split('/').any(|part| matches!(part, "." | ".."))
        || !path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte))
    {
        return None;
    }
    Some((host, path))
}

const SUMMARY: &str = "SELECT id,url,enabled,secret IS NOT NULL,created_at FROM webhooks";

fn summary(row: &Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": row.get::<_, i64>(0)?,
        "url": row.get::<_, String>(1)?,
        "enabled": row.get::<_, bool>(2)?,
        "has_secret": row.get::<_, bool>(3)?,
        "created_at": row.get::<_, i64>(4)?,
    }))
}

pub(crate) fn list(database: &Connection) -> Result<Value> {
    let items = database
        .prepare(&format!("{SUMMARY} ORDER BY id"))?
        .query_map([], summary)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Value::Array(items))
}

pub(crate) fn save(
    database: &Connection,
    id: Option<i64>,
    fields: &Value,
    now: i64,
) -> Result<Value> {
    if !fields.as_object().is_some_and(|object| {
        !object.is_empty()
            && object
                .keys()
                .all(|key| matches!(key.as_str(), "url" | "enabled" | "secret"))
    }) {
        return Err(invalid(
            "Specify a webhook URL, signing secret or enabled state.",
        ));
    }
    let get = |id| database.query_row(&format!("{SUMMARY} WHERE id=?1"), [id], summary);
    let previous = id.map(get).transpose()?.unwrap_or(Value::Null);
    let url = fields
        .get("url")
        .unwrap_or(&previous["url"])
        .as_str()
        .ok_or_else(|| invalid("Specify an approved HTTPS URL."))?;
    let enabled = match fields.get("enabled") {
        Some(Value::Bool(enabled)) => *enabled,
        None => previous["enabled"].as_bool().unwrap_or(true),
        _ => return Err(invalid("Use true or false for enabled.")),
    };
    let secret = match fields.get("secret") {
        None => None,
        Some(Value::Null) if id.is_some() => None,
        Some(Value::String(value))
            if !value.trim().is_empty()
                && value.len() <= 512
                && !value.chars().any(char::is_control) =>
        {
            Some(value)
        }
        _ => {
            return Err(invalid(
                "Use a nonempty signing secret of up to 512 bytes on one line.",
            ));
        }
    };
    if (enabled || fields.get("url").is_some())
        && !database
            .prepare("SELECT 1 FROM approved_hooks WHERE url=?1")?
            .exists([url])?
    {
        return Err(invalid(
            "Ask the hub operator to approve this exact HTTPS URL in review-hooks.json.",
        ));
    }
    if database
        .prepare("SELECT 1 FROM webhooks WHERE url=?1 AND id IS NOT ?2")?
        .exists(params![url, id])?
    {
        return Err(Error(
            StatusCode::CONFLICT,
            "A webhook already uses that URL.".into(),
        ));
    }
    let saved = if let Some(id) = id {
        database.execute(
            "UPDATE webhooks SET url=?2,enabled=?3,secret=CASE WHEN ?4 THEN ?5 ELSE secret END WHERE id=?1",
            params![id, url, enabled, fields.get("secret").is_some(), secret],
        )?;
        id
    } else {
        if database.query_row("SELECT COUNT(*) FROM webhooks", [], |row| {
            row.get::<_, i64>(0)
        })? >= MAX_WEBHOOKS as i64
        {
            return Err(invalid("Remove an unused webhook before adding another."));
        }
        database.execute(
            "INSERT INTO webhooks(url,enabled,secret,created_at) VALUES(?1,?2,?3,?4)",
            params![url, enabled, secret, now],
        )?;
        database.last_insert_rowid()
    };
    Ok(get(saved)?)
}

pub(crate) fn remove(database: &Connection, id: i64) -> Result<Value> {
    if database.execute("DELETE FROM webhooks WHERE id=?1", [id])? == 0 {
        return Err(missing());
    }
    Ok(json!({"ok":true}))
}
