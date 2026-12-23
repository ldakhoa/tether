//! What the `queue-wait`, `queue-wait-max` and `routing` settings make of a request: how long it
//! waits for a busy device, and which of several devices it gets.

use std::time::Duration;

use http::HeaderMap;
use tether_hub_link::dial::{NO_WAIT_HEADER, ROUTING_HEADER};
use tether_hub_link::refusal::Code;

use crate::settings::{Limits, span_text};

/// The refusal of a wait longer than `queue-wait-max`, which names the limit.
fn too_long(limits: &Limits) -> String {
    format!(
        "This hub lets a request wait {} at most. Ask for a shorter wait.",
        span_text(limits.queue_wait_max)
    )
}

/// The wait of a new booking, in seconds: the one it asks for, else `queue-wait`, else none.
pub(super) fn booking_wait(limits: &Limits, asked: Option<u64>) -> Result<u64, (Code, String)> {
    match asked {
        Some(wait) if wait > limits.queue_wait_max => Err((Code::WaitTooLong, too_long(limits))),
        Some(wait) => Ok(wait),
        None => Ok(limits.queue_wait.unwrap_or(0)),
    }
}

/// The wait of a connection. `named` is what its query asks for, zero when it asks for nothing:
/// then `queue-wait` applies, unless the client said that it wants no wait.
pub(super) fn connect_wait(
    limits: &Limits,
    headers: &HeaderMap,
    named: Duration,
) -> Result<Duration, String> {
    if named.as_secs() > limits.queue_wait_max {
        return Err(too_long(limits));
    }
    if named.is_zero() && !headers.contains_key(NO_WAIT_HEADER) {
        return Ok(Duration::from_secs(limits.queue_wait.unwrap_or(0)));
    }
    Ok(named)
}

/// How a request that may get any of several devices chooses between them.
pub(super) struct Routing {
    /// Whether started devices come first.
    pub warm: bool,
    /// The rule to name in the answer, for a client that asked which one is used.
    pub told: Option<&'static str>,
}

/// An explicit choice wins: `routing=warm` in the query, or `list` in the header. A request that
/// makes none gets what the `routing` setting says.
pub(super) fn routing(limits: &Limits, headers: &HeaderMap, asked_warm: bool) -> Routing {
    let header = headers.get(ROUTING_HEADER);
    let listed = header.is_some_and(|value| value == "list");
    let warm = asked_warm || (limits.warm_routing && !listed);
    Routing {
        warm,
        told: header.map(|_| if warm { "warm" } else { "list" }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(queue_wait: Option<u64>, queue_wait_max: u64, warm_routing: bool) -> Limits {
        Limits {
            queue_wait,
            queue_wait_max,
            warm_routing,
            ..Default::default()
        }
    }

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        pairs
            .iter()
            .map(|(name, value)| {
                (
                    http::HeaderName::from_static(name),
                    http::HeaderValue::from_static(value),
                )
            })
            .collect()
    }

    #[test]
    fn a_named_wait_is_kept_up_to_the_maximum_and_none_gets_the_hubs() {
        let without = limits(None, 300, false);
        assert_eq!(booking_wait(&without, None), Ok(0));
        assert_eq!(booking_wait(&without, Some(0)), Ok(0));
        assert_eq!(booking_wait(&without, Some(300)), Ok(300));
        let (code, sentence) = booking_wait(&without, Some(301)).unwrap_err();
        assert_eq!(code, Code::WaitTooLong);
        assert!(sentence.contains("5m at most"), "{sentence}");

        let set = limits(Some(120), 3600, false);
        assert_eq!(booking_wait(&set, None), Ok(120));
        assert_eq!(booking_wait(&set, Some(0)), Ok(0));
        assert_eq!(booking_wait(&set, Some(3600)), Ok(3600));

        let plain = HeaderMap::new();
        let none = headers(&[(NO_WAIT_HEADER, "1")]);
        let zero = Duration::ZERO;
        let minute = Duration::from_secs(60);
        assert_eq!(connect_wait(&without, &plain, zero), Ok(zero));
        assert_eq!(
            connect_wait(&set, &plain, zero),
            Ok(Duration::from_secs(120))
        );
        assert_eq!(connect_wait(&set, &none, zero), Ok(zero));
        assert_eq!(connect_wait(&set, &plain, minute), Ok(minute));
        assert!(connect_wait(&limits(None, 59, false), &plain, minute).is_err());
    }

    #[test]
    fn an_explicit_routing_choice_wins_and_the_rule_is_named_to_who_asks() {
        for (setting, header, asked_warm, warm, told) in [
            (false, None, false, false, None),
            (true, None, false, true, None),
            (true, Some("ask"), false, true, Some("warm")),
            (false, Some("ask"), false, false, Some("list")),
            (true, Some("list"), false, false, Some("list")),
            (false, Some("ask"), true, true, Some("warm")),
            (false, None, true, true, None),
        ] {
            let headers =
                header.map_or_else(HeaderMap::new, |value| headers(&[(ROUTING_HEADER, value)]));
            let routing = routing(&limits(None, 300, setting), &headers, asked_warm);
            assert_eq!((routing.warm, routing.told), (warm, told), "{header:?}");
        }
    }
}
