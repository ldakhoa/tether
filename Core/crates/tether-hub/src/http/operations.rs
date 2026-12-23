//! `GET /api/operations/events` (and `/events/stream`), `/bookings`, `/usage` and `/attention`:
//! the operational history and what needs someone now, for a signed-in administrator or an API
//! token made for it (`"operations": true`, which only an administrator can create). Members,
//! build tokens and device tokens are refused. Access is checked again on every request, so a revoked token or a
//! former administrator is refused at once.
//!
//! An administrator token reads the events and the usage as well. With `format=text` both also
//! come as the hub's own commands print them, for `tether-fleet admin`.
//!
//! `POST /api/operations/bookings/<id>/handover` and `/handover/revoke` are for a signed-in
//! administrator alone.

use std::collections::HashMap;

use super::*;
use crate::accounts::administrator;
use crate::administration::By;
use crate::journal::Options;
use crate::operations::usage::{self, GroupBy};

pub(super) mod stream;

const REFUSED: &str =
    "Only administrators and tokens made to read the operational history can read this.";

fn authorized(
    shared: &Shared,
    request: &Request<Incoming>,
    protected: Result<(), &'static str>,
) -> Result<stream::Listener, Response<Body>> {
    let headers = request.headers();
    if bearer(headers).is_some_and(|token| administrator::hash_of(token).is_some())
        && let Some(by) = admin::by_token(shared, headers, protected)
    {
        let by = by?;
        let read = match request.uri().path() {
            "/api/operations/events" => "events",
            "/api/operations/usage" => "usage",
            _ => return Err(error(shared, StatusCode::FORBIDDEN, REFUSED)),
        };
        crate::administration::used(shared, &by, read);
        return Ok(stream::Listener::Administrator(by));
    }
    if headers.contains_key(header::AUTHORIZATION) {
        shared.refresh();
        let token = bearer(headers)
            .filter(|token| token.starts_with("thub_api_"))
            .ok_or_else(|| error(shared, StatusCode::UNAUTHORIZED, REFUSED))?;
        if headers.contains_key(header::ORIGIN) && !same_origin(shared, headers) {
            return Err(error(shared, StatusCode::FORBIDDEN, REFUSED));
        }
        let hash = crate::secrets::hash(token);
        if shared.fleet().team.operations_token(&hash).is_none() {
            return Err(error(shared, StatusCode::FORBIDDEN, REFUSED));
        }
        return Ok(stream::Listener::Operations(hash));
    }
    let user = member(shared, headers).ok_or_else(|| not_member(shared))?;
    match shared.fleet().team.actor(&user.key) {
        Some(actor) if actor.role == accounts::Role::Admin => {
            Ok(stream::Listener::Administrator(By::Person(user)))
        }
        _ => Err(error(shared, StatusCode::FORBIDDEN, REFUSED)),
    }
}

fn csv_response(shared: &Shared, body: String) -> Response<Body> {
    let mut response = Response::new(full(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    secure(shared, response)
}

/// The query's pairs, decoded; None when a name repeats or is not one of `allowed`.
pub(super) fn query(
    request: &Request<Incoming>,
    allowed: &[&str],
) -> Option<HashMap<String, String>> {
    let mut pairs = HashMap::new();
    for (name, value) in
        form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
    {
        if !allowed.contains(&name.as_ref())
            || pairs
                .insert(name.into_owned(), value.into_owned())
                .is_some()
        {
            return None;
        }
    }
    Some(pairs)
}

/// How an answer is written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Json,
    Csv,
    /// The JSON, and in `text` what a command prints.
    Text,
}

fn format(shared: &Shared, wanted: Option<&str>) -> Result<Format, Response<Body>> {
    match wanted {
        None | Some("json") => Ok(Format::Json),
        Some("csv") => Ok(Format::Csv),
        Some("text") => Ok(Format::Text),
        Some(_) => Err(error(
            shared,
            StatusCode::BAD_REQUEST,
            "Ask for format json, csv or text.",
        )),
    }
}

pub(super) async fn handle(
    shared: Arc<Shared>,
    request: Request<Incoming>,
    protected: Result<(), &'static str>,
) -> Response<Body> {
    if request.method() == Method::POST
        && request
            .uri()
            .path()
            .starts_with(devices::ADMINISTERED_BOOKINGS)
    {
        return devices::administer_booking(&shared, request).await;
    }
    if request.method() != Method::GET {
        return error(&shared, StatusCode::METHOD_NOT_ALLOWED, "Use GET.");
    }
    let listener = match authorized(&shared, &request, protected) {
        Ok(listener) => listener,
        Err(refused) => return refused,
    };
    match request.uri().path() {
        "/api/operations/events" => events(shared, &request).await,
        "/api/operations/events/stream" => stream::follow(shared, listener, &request).await,
        "/api/operations/bookings" => bookings(&shared, &request),
        "/api/operations/attention" => json_response(
            &shared,
            StatusCode::OK,
            crate::alerts::attention::list(&shared),
        ),
        "/api/operations/usage" => usage(shared, &request).await,
        _ => error(&shared, StatusCode::NOT_FOUND, "Nothing here."),
    }
}

fn bookings(shared: &Shared, request: &Request<Incoming>) -> Response<Body> {
    use crate::operations::bookings;
    let Some(pairs) = query(request, &["format"]) else {
        return error(shared, StatusCode::BAD_REQUEST, "Check the query.");
    };
    match format(shared, pairs.get("format").map(String::as_str)) {
        Ok(Format::Csv) => {
            let every = bookings::overview(shared, bookings::CSV_LIMIT);
            csv_response(shared, bookings::csv(&every))
        }
        Ok(format) => {
            let mut reply = bookings::overview(shared, bookings::OVERVIEW_LIMIT);
            if format == Format::Text {
                let mut body = Vec::new();
                // Writing to memory does not fail.
                let _ = bookings::write_overview(&json!({"bookings": reply}), &mut body);
                reply["text"] = String::from_utf8_lossy(&body).into();
            }
            json_response(shared, StatusCode::OK, reply)
        }
        Err(refused) => refused,
    }
}

async fn events(shared: Arc<Shared>, request: &Request<Incoming>) -> Response<Body> {
    let Some(pairs) = query(
        request,
        &["lines", "since", "after", "event", "host", "format"],
    ) else {
        return error(&shared, StatusCode::BAD_REQUEST, "Check the query.");
    };
    let get = |name: &str| pairs.get(name).map(String::as_str);
    let format = match format(&shared, get("format")) {
        Ok(format) => format,
        Err(refused) => return refused,
    };
    let csv = format == Format::Csv;
    let options = match Options::parse(get("lines"), get("since"), get("after"), false)
        .and_then(|options| options.filters(get("event"), get("host"), csv))
    {
        Ok(mut options) => {
            options.resolve_host(&shared.fleet().hosts);
            options
        }
        Err(message) => return error(&shared, StatusCode::BAD_REQUEST, &message),
    };
    let reader = shared.clone();
    let turn = shared.history.turn().await;
    let page = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        crate::operations::events::select(&reader.history.reader(), &options)
    })
    .await;
    let page = match page {
        Ok(Ok((page, _))) => page,
        Ok(Err(crate::operations::events::SelectError::Cursor(message))) => {
            return error(&shared, StatusCode::GONE, message);
        }
        _ => {
            return error(
                &shared,
                StatusCode::SERVICE_UNAVAILABLE,
                "The event history cannot be read now.",
            );
        }
    };
    if format != Format::Json {
        let mut body = Vec::new();
        if crate::journal::write_page(&mut body, &page, false, csv, true).is_err() {
            return error(
                &shared,
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not write.",
            );
        }
        let body = String::from_utf8_lossy(&body).into_owned();
        if csv {
            return csv_response(&shared, body);
        }
        let mut reply = json!(page);
        reply["text"] = body.into();
        return json_response(&shared, StatusCode::OK, reply);
    }
    json_response(&shared, StatusCode::OK, json!(page))
}

async fn usage(shared: Arc<Shared>, request: &Request<Incoming>) -> Response<Body> {
    let Some(pairs) = query(request, &["since", "by", "format"]) else {
        return error(&shared, StatusCode::BAD_REQUEST, "Check the query.");
    };
    let since = match pairs.get("since").map(|text| usage::parse_since(text)) {
        None => usage::DEFAULT_SINCE,
        Some(Ok(seconds)) => seconds,
        Some(Err(message)) => return error(&shared, StatusCode::BAD_REQUEST, &message),
    };
    let by = match pairs.get("by").map(|text| GroupBy::parse(text)) {
        None => GroupBy::default(),
        Some(Ok(by)) => by,
        Some(Err(message)) => return error(&shared, StatusCode::BAD_REQUEST, &message),
    };
    let format = match format(&shared, pairs.get("format").map(String::as_str)) {
        Ok(format) => format,
        Err(refused) => return refused,
    };
    let reader = shared.clone();
    let from = crate::fleet::now() - since;
    let turn = shared.history.turn().await;
    let summary = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        usage::summary(&reader.history.reader(), from, by)
    })
    .await;
    let Ok(Ok(mut summary)) = summary else {
        return error(
            &shared,
            StatusCode::SERVICE_UNAVAILABLE,
            "The usage cannot be read now.",
        );
    };
    let names = usage::names(&shared.fleet(), by);
    if let Some(groups) = summary["groups"].as_array_mut() {
        for group in groups {
            let name = group["key"]
                .as_str()
                .and_then(|key| names.get(key))
                .cloned();
            group["name"] = json!(name);
        }
    }
    match format {
        Format::Csv => return csv_response(&shared, usage::csv(&summary, by)),
        Format::Text => {
            let mut body = Vec::new();
            // Writing to memory does not fail.
            let _ = usage::write_table(&summary, by, &mut body);
            summary["text"] = String::from_utf8_lossy(&body).into();
        }
        Format::Json => {}
    }
    json_response(&shared, StatusCode::OK, summary)
}
