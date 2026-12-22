//! How a client of the fleet hub says which program and version it is, so that a hub can ask for a
//! newer one, and how both compare versions.

/// `tether-fleet/1.2.0`: the program and its version. A request without it is never refused for it.
pub const CLIENT_HEADER: &str = "x-tether-client";
/// The last release whose hub sends no codes and has neither `GET /api/v1/token` nor
/// `GET /api/v1/status`. A client that needs one of those asks for a hub newer than this.
pub const LAST_HUB_WITHOUT_CODES: &str = "0.7.0";
/// The oldest client this hub answers. None: every client is answered.
pub const MINIMUM_CLIENT: Option<&str> = None;

/// What this build sends as [`CLIENT_HEADER`].
pub const THIS_CLIENT: &str = concat!("tether-fleet/", env!("CARGO_PKG_VERSION"));

/// The numbers of a version such as `1.2.0` or `1.2.0-beta.1`.
pub fn release(version: &str) -> Option<[u64; 3]> {
    if version.len() > 32 {
        return None;
    }
    let (numbers, label) = match version.split_once(['-', '+']) {
        Some((numbers, label)) => (numbers, Some(label)),
        None => (version, None),
    };
    if label.is_some_and(|label| {
        label.is_empty()
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
    }) {
        return None;
    }
    let mut parts = numbers.split('.').map(|part| {
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse::<u64>().ok())
            .flatten()
    });
    let release = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(release)
}

/// Whether the client that sent `header` is older than `minimum`. One that says nothing, or
/// something this hub cannot read, is not called old.
pub fn too_old(header: Option<&str>, minimum: Option<&str>) -> bool {
    let sent = header
        .and_then(|value| value.split_once('/'))
        .and_then(|(_, version)| release(version));
    matches!((sent, minimum.and_then(release)), (Some(sent), Some(minimum)) if sent < minimum)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_client_that_names_an_older_version_is_too_old() {
        assert!(too_old(Some("tether-fleet/0.9.9"), Some("1.0.0")));
        for (header, minimum) in [
            (Some("tether-fleet/1.0.0"), Some("1.0.0")),
            (Some("tether-fleet/1.10.0"), Some("1.9.0")),
            (Some("tether-fleet/0.9.9"), None),
            (Some("tether-fleet"), Some("1.0.0")),
            (Some("tether-fleet/new"), Some("1.0.0")),
            (None, Some("1.0.0")),
        ] {
            assert!(!too_old(header, minimum), "{header:?}");
        }
        // No client is refused today.
        assert!(!too_old(Some("tether-fleet/0.0.1"), MINIMUM_CLIENT));
        assert_eq!(release("1.2.3-beta.1"), Some([1, 2, 3]));
        for text in [
            "",
            "1.2",
            "1.2.3.4",
            "1.+2.3",
            "1.2.3-",
            "1.2.3-a b",
            "v1.2.3",
        ] {
            assert_eq!(release(text), None, "{text}");
        }
    }
}
