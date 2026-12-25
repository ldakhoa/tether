//! Which of a device's recorded requests a tool asks for, and how they are picked.
//!
//! A device can have thousands of requests recorded, while a tool shows a few of them and says
//! how many there are. A [`RequestQuery`] describes that answer, so the host that keeps the
//! records can pick them where they are and copy only the ones shown
//! ([`NetworkHost::select_requests`](super::NetworkHost::select_requests)). The rules are here
//! and nowhere else: a host brings its own records as [`RequestFacts`] and calls
//! [`RequestQuery::select`].

use std::time::SystemTime;

use super::{NetworkRequest, NetworkState};

/// Which requests `network_requests` shows. Every given filter must match.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestFilter {
    /// Lowercased, matched against the lowercased URL.
    pub url_contains: Option<String>,
    /// Uppercased.
    pub method: Option<String>,
    pub status: Option<StatusFilter>,
    /// Only requests with a greater id.
    pub after_id: Option<u64>,
    /// Only requests with a smaller id, to page back through a long list.
    pub before_id: Option<u64>,
    /// Only requests that started, got their response headers or ended after this time, to
    /// follow a capture without reading everything again.
    pub changed_after: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusFilter {
    /// An exact code such as 404.
    Exact(u16),
    /// A class such as "4xx", as its first digit.
    Class(u16),
    /// Failed, or a status of 400 and above.
    Error,
}

impl RequestFilter {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn matches(&self, request: &RequestFacts<'_>) -> bool {
        if self.after_id.is_some_and(|after| request.id <= after) {
            return false;
        }
        if self.before_id.is_some_and(|before| request.id >= before) {
            return false;
        }
        if let Some(time) = self.changed_after
            && ![
                Some(request.started_at),
                request.responded_at,
                request.finished_at,
            ]
            .into_iter()
            .flatten()
            .any(|changed| changed > time)
        {
            return false;
        }
        if let Some(needle) = &self.url_contains
            && !request.url.to_lowercase().contains(needle)
        {
            return false;
        }
        if let Some(method) = &self.method
            && !request.method.eq_ignore_ascii_case(method)
        {
            return false;
        }
        match self.status {
            None => true,
            Some(StatusFilter::Exact(code)) => request.status == Some(code),
            Some(StatusFilter::Class(class)) => request.status.is_some_and(|s| s / 100 == class),
            Some(StatusFilter::Error) => request.is_error(),
        }
    }
}

/// What picking requests looks at, borrowed from a record in whatever type its host keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestFacts<'a> {
    pub id: u64,
    pub method: &'a str,
    pub url: &'a str,
    pub status: Option<u16>,
    /// The exchange failed ([`NetworkState::Failed`]).
    pub failed: bool,
    pub started_at: SystemTime,
    pub responded_at: Option<SystemTime>,
    pub finished_at: Option<SystemTime>,
}

impl RequestFacts<'_> {
    /// True for a failed exchange and for a 4xx or 5xx response.
    pub fn is_error(&self) -> bool {
        self.failed || self.status.unwrap_or(0) >= 400
    }
}

impl NetworkRequest {
    pub fn facts(&self) -> RequestFacts<'_> {
        RequestFacts {
            id: self.id,
            method: &self.method,
            url: &self.url,
            status: self.status,
            failed: matches!(self.state, NetworkState::Failed(_)),
            started_at: self.started_at,
            responded_at: self.responded_at,
            finished_at: self.finished_at,
        }
    }
}

/// Whether a caller who sees only what started after `since` sees a request.
pub fn started_since(started_at: SystemTime, since: Option<SystemTime>) -> bool {
    since.is_none_or(|since| started_at > since)
}

/// What a tool wants to know about a device's requests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestQuery {
    /// Requests that did not start after this time are left out of everything, the counts
    /// included.
    pub since: Option<SystemTime>,
    pub filter: RequestFilter,
    /// Bring at most this many of the newest matches; 0 only counts.
    pub limit: usize,
}

impl RequestQuery {
    /// Only how many requests there are.
    pub fn count(since: Option<SystemTime>) -> Self {
        Self {
            since,
            ..Self::default()
        }
    }

    /// The one request with this id.
    pub fn one(id: u64, since: Option<SystemTime>) -> Self {
        Self {
            since,
            filter: RequestFilter {
                after_id: id.checked_sub(1),
                before_id: id.checked_add(1),
                ..RequestFilter::default()
            },
            limit: 1,
        }
    }

    /// Picks from a device's `requests`, which come oldest first. Nothing is copied.
    pub fn select<'a, R>(
        &self,
        requests: impl DoubleEndedIterator<Item = &'a R>,
        facts: impl Fn(&'a R) -> RequestFacts<'a>,
    ) -> RequestSelection<&'a R> {
        let mut selection = RequestSelection::default();
        for request in requests.rev() {
            let facts = facts(request);
            if !started_since(facts.started_at, self.since) {
                continue;
            }
            let id = facts.id;
            selection.recorded += 1;
            selection.oldest_id = Some(selection.oldest_id.map_or(id, |oldest| oldest.min(id)));
            selection.newest_id = selection.newest_id.max(Some(id));
            if !self.filter.matches(&facts) {
                continue;
            }
            selection.matching += 1;
            if selection.requests.len() < self.limit {
                selection.requests.push(request);
            }
        }
        selection.requests.reverse();
        selection
    }

    /// Picks from a copy of everything the device recorded, oldest first.
    pub fn select_from_all(&self, all: &[NetworkRequest]) -> RequestSelection<NetworkRequest> {
        self.select(all.iter(), NetworkRequest::facts).cloned()
    }
}

/// The answer to a [`RequestQuery`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestSelection<T> {
    /// How many requests the caller may see, matching or not, and the ids they span.
    pub recorded: usize,
    pub oldest_id: Option<u64>,
    pub newest_id: Option<u64>,
    /// How many of them match the filter.
    pub matching: usize,
    /// The newest matches, oldest first.
    pub requests: Vec<T>,
}

impl<T> Default for RequestSelection<T> {
    fn default() -> Self {
        Self {
            recorded: 0,
            oldest_id: None,
            newest_id: None,
            matching: 0,
            requests: Vec::new(),
        }
    }
}

impl<T: Clone> RequestSelection<&T> {
    pub fn cloned(self) -> RequestSelection<T> {
        RequestSelection {
            recorded: self.recorded,
            oldest_id: self.oldest_id,
            newest_id: self.newest_id,
            matching: self.matching,
            requests: self.requests.into_iter().cloned().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    /// Ids 3, 5, 7, …, started at that second; every other one a POST.
    fn history(count: u64) -> Vec<NetworkRequest> {
        (1..=count)
            .map(|n| {
                let method = if n % 2 == 0 { "POST" } else { "GET" };
                let id = 2 * n + 1;
                NetworkRequest::new(id, "D", method, "https://example.com/", "h", at(id))
            })
            .collect()
    }

    fn ids(selection: &RequestSelection<NetworkRequest>) -> Vec<u64> {
        selection.requests.iter().map(|r| r.id).collect()
    }

    #[test]
    fn a_selection_counts_everything_and_brings_the_newest_matches() {
        let all = history(6); // 3, 5, 7, 9, 11, 13
        let posts = RequestFilter {
            method: Some("POST".into()),
            ..RequestFilter::default()
        };
        let select = |since, limit| {
            RequestQuery {
                since,
                filter: posts.clone(),
                limit,
            }
            .select_from_all(&all)
        };
        let two = select(None, 2);
        assert_eq!((two.recorded, two.matching), (6, 3));
        assert_eq!((two.oldest_id, two.newest_id), (Some(3), Some(13)));
        assert_eq!(ids(&two), [9, 13]);
        assert_eq!(ids(&select(None, 0)), [0; 0]);
        assert_eq!(select(None, 0).matching, 3);
        assert_eq!(ids(&select(None, usize::MAX)), [5, 9, 13]);
        // What started at the moment itself or before is not even counted.
        let late = select(Some(at(9)), 50);
        assert_eq!((late.recorded, late.matching), (2, 1));
        assert_eq!((late.oldest_id, late.newest_id), (Some(11), Some(13)));
        assert_eq!(ids(&late), [13]);
        assert_eq!(select(Some(at(13)), 50), RequestSelection::default());
    }

    #[test]
    fn a_count_brings_no_request() {
        let count = RequestQuery::count(None).select_from_all(&history(6));
        assert_eq!((count.recorded, count.matching), (6, 6));
        assert!(count.requests.is_empty());
        assert_eq!(
            RequestQuery::count(None).select_from_all(&[]),
            RequestSelection::default()
        );
    }

    #[test]
    fn one_request_is_found_by_its_id_alone() {
        let mut all = history(6);
        for id in [0, u64::MAX] {
            let request = NetworkRequest::new(id, "D", "GET", "u", "h", at(20));
            let place = if id == 0 { 0 } else { all.len() };
            all.insert(place, request);
        }
        let find = |id, since| ids(&RequestQuery::one(id, since).select_from_all(&all));
        for id in [0, 3, 7, 13, u64::MAX] {
            assert_eq!(find(id, None), [id]);
        }
        for id in [1, 4, 14, u64::MAX - 1] {
            assert_eq!(find(id, None), [0; 0], "{id}");
        }
        assert_eq!(find(7, Some(at(6))), [7]);
        assert_eq!(find(7, Some(at(7))), [0; 0]);
    }
}
