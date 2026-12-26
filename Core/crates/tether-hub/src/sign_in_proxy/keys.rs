//! The proxy's public keys, fetched from `keys_url` and kept in memory.
//!
//! One fetch runs at a time, at most one a minute for the whole hub, whatever the requests ask
//! for. A fetch runs in a task of its own: no lock is held while it runs, and only requests that
//! need keys to open a new session wait for it, at most [`WAIT`]. Keys stay in use for
//! [`USABLE`] after the last fetch that worked, so a key address that is out of reach for a
//! while stops only new sign-ins, and only after that time.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::{Request, StatusCode, header};
use http_body_util::{BodyExt, Empty, Limited};
use hyper_util::rt::TokioIo;
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpStream, lookup_host};
use tokio_rustls::TlsConnector;

use super::config::Address;
use super::token::{Key, Reason, key_set};

/// How long one fetch may take, from connecting to the last byte.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(10);
/// The longest answer read, in bytes.
pub(crate) const MAX_ANSWER: usize = 256 * 1024;
/// The shortest time between two fetches.
pub(crate) const BETWEEN: Duration = Duration::from_secs(60);
/// How long keys are used after the last fetch that worked.
pub(crate) const USABLE: Duration = Duration::from_secs(3600);
/// After this, keys are fetched again when a token is checked, while the ones in hand stay in
/// use.
const FRESH: Duration = Duration::from_secs(600);
/// How long a request that needs keys for a new session waits for a fetch under way.
const WAIT: Duration = Duration::from_secs(12);

pub(crate) struct Keys {
    address: Address,
    state: Mutex<State>,
    fetched: tokio::sync::watch::Sender<u64>,
}

#[derive(Default)]
struct State {
    keys: Arc<Vec<Key>>,
    /// When the last fetch that worked ended.
    fetched: Option<Instant>,
    /// When the last fetch started.
    attempted: Option<Instant>,
    running: bool,
    /// Why the last fetch failed, for the log and `sign-in-proxy test`.
    failure: Option<&'static str>,
    /// Fetches started, for tests.
    count: u64,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Keys {
    pub(crate) fn new(address: Address) -> Arc<Self> {
        Arc::new(Self {
            address,
            state: Mutex::default(),
            fetched: tokio::sync::watch::Sender::new(0),
        })
    }

    /// The keys to check a token signed with key `id` (or none named) with. `wait` lets this
    /// request wait for a fetch, for a new session; without it the request goes on with what is
    /// in hand and a fetch, if one is due, runs on its own.
    pub(crate) async fn get(
        self: &Arc<Self>,
        id: Option<&str>,
        wait: bool,
    ) -> Result<Arc<Vec<Key>>, Reason> {
        let mut changes = self.fetched.subscribe();
        let (keys, waiting) = {
            let mut state = lock(&self.state);
            let known =
                id.is_none_or(|id| state.keys.iter().any(|key| key.id.as_deref() == Some(id)));
            let fresh = state.fetched.is_some_and(|at| at.elapsed() < FRESH);
            if (!fresh || !known) && self.due(&state) {
                self.start(&mut state);
            }
            (self.usable(&state, id), state.running)
        };
        match keys {
            Ok(keys) => return Ok(keys),
            Err(_) if wait && waiting => {}
            Err(reason) => return Err(reason),
        }
        // Subscribed before the state was read, so a fetch that ended since is seen at once.
        let _ = tokio::time::timeout(WAIT, changes.changed()).await;
        self.usable(&lock(&self.state), id)
    }

    fn due(&self, state: &State) -> bool {
        !state.running && state.attempted.is_none_or(|at| at.elapsed() >= BETWEEN)
    }

    fn usable(&self, state: &State, id: Option<&str>) -> Result<Arc<Vec<Key>>, Reason> {
        if !state.fetched.is_some_and(|at| at.elapsed() < USABLE) {
            return Err(Reason::KeysUnavailable);
        }
        if id.is_some_and(|id| !state.keys.iter().any(|key| key.id.as_deref() == Some(id))) {
            return Err(Reason::UnknownKey);
        }
        Ok(state.keys.clone())
    }

    /// Starts a fetch now, if none ran in the last minute: when the hub starts or the address
    /// changes.
    pub(crate) fn warm(self: &Arc<Self>) {
        let mut state = lock(&self.state);
        if self.due(&state) {
            self.start(&mut state);
        }
    }

    fn start(self: &Arc<Self>, state: &mut State) {
        state.running = true;
        state.attempted = Some(Instant::now());
        state.count += 1;
        let keys = self.clone();
        tokio::spawn(async move {
            let result = keys.address.fetch().await;
            {
                let mut state = lock(&keys.state);
                state.running = false;
                match result {
                    Ok(set) => {
                        state.keys = Arc::new(set);
                        state.fetched = Some(Instant::now());
                        state.failure = None;
                    }
                    Err(failure) => {
                        if state.failure != Some(failure) {
                            crate::log_warn(&format!(
                                "could not read the sign-in proxy's keys from keys_url: {failure}"
                            ));
                        }
                        state.failure = Some(failure);
                    }
                }
            }
            keys.fetched.send_modify(|count| *count += 1);
        });
    }

    /// Fetches started so far.
    #[cfg(test)]
    pub(crate) fn fetches(&self) -> u64 {
        lock(&self.state).count
    }

    /// Why the last fetch gave no keys, if it did not.
    #[cfg(test)]
    pub(crate) fn failure(&self) -> Option<&'static str> {
        lock(&self.state).failure
    }
}

impl Address {
    /// Fetches the key set once: no redirect, at most [`TIMEOUT`] and [`MAX_ANSWER`].
    pub(crate) async fn fetch(&self) -> Result<Vec<Key>, &'static str> {
        let bytes = tokio::time::timeout(TIMEOUT, self.download())
            .await
            .map_err(|_| "the key address did not answer within 10 seconds")??;
        key_set(&bytes)
    }

    async fn download(&self) -> Result<Bytes, &'static str> {
        const UNREACHABLE: &str = "the key address cannot be reached";
        let addresses: Vec<_> = lookup_host((self.host_name(), self.port))
            .await
            .map_err(|_| UNREACHABLE)?
            .collect();
        if addresses.is_empty() || (!self.secure && !addresses.iter().all(|a| a.ip().is_loopback()))
        {
            return Err(UNREACHABLE);
        }
        let socket = TcpStream::connect(addresses.as_slice())
            .await
            .map_err(|_| UNREACHABLE)?;
        let request = Request::get(self.target.as_str())
            .header(header::HOST, self.authority())
            .header(header::ACCEPT, "application/json")
            .header(header::USER_AGENT, "tether-hub")
            .body(Empty::<Bytes>::new())
            .map_err(|_| UNREACHABLE)?;
        if self.secure {
            let name =
                ServerName::try_from(self.host_name().to_owned()).map_err(|_| UNREACHABLE)?;
            let stream = connector()?
                .connect(name, socket)
                .await
                .map_err(|_| "the key address's certificate is not trusted")?;
            exchange(stream, request).await
        } else {
            exchange(socket, request).await
        }
    }
}

fn connector() -> Result<TlsConnector, &'static str> {
    static CONNECTOR: OnceLock<Option<TlsConnector>> = OnceLock::new();
    CONNECTOR
        .get_or_init(|| {
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let verifier = rustls_platform_verifier::Verifier::new(provider.clone()).ok()?;
            let config = ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .ok()?
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(verifier))
                .with_no_client_auth();
            Some(TlsConnector::from(Arc::new(config)))
        })
        .clone()
        .ok_or("this machine's certificate store cannot be read")
}

async fn exchange(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    request: Request<Empty<Bytes>>,
) -> Result<Bytes, &'static str> {
    const BROKEN: &str = "the key address closed the connection";
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| BROKEN)?;
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(connection);
    let response = sender.send_request(request).await.map_err(|_| BROKEN)?;
    let status = response.status();
    if status.is_redirection() {
        return Err("the key address answered with a redirect, which the hub does not follow");
    }
    if status != StatusCode::OK {
        return Err("the key address did not answer with HTTP 200");
    }
    Limited::new(response.into_body(), MAX_ANSWER)
        .collect()
        .await
        .map(|body| body.to_bytes())
        .map_err(|_| "the key address sent more than 256 KiB, or stopped")
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::super::config;
    use super::super::token::tests::Signer;
    use super::*;

    /// What the stand-in key server answers.
    #[derive(Clone)]
    enum Answer {
        Keys(String),
        Hang,
        Redirect,
        Huge,
        Page,
    }

    struct Server {
        address: Address,
        answer: Arc<Mutex<Answer>>,
        served: Arc<AtomicU64>,
    }

    impl Server {
        async fn start(answer: Answer) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let answer = Arc::new(Mutex::new(answer));
            let served = Arc::new(AtomicU64::new(0));
            let (shared, count) = (answer.clone(), served.clone());
            tokio::spawn(async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    let answer = shared.lock().unwrap().clone();
                    count.fetch_add(1, Ordering::SeqCst);
                    tokio::spawn(async move {
                        let mut request = Vec::new();
                        let mut buffer = [0u8; 1024];
                        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                            match socket.read(&mut buffer).await {
                                Ok(0) | Err(_) => return,
                                Ok(read) => request.extend_from_slice(&buffer[..read]),
                            }
                        }
                        let (status, kind, body) = match answer {
                            Answer::Keys(body) => ("200 OK", "application/json", body),
                            Answer::Hang => {
                                tokio::time::sleep(Duration::from_secs(3600)).await;
                                return;
                            }
                            Answer::Redirect => (
                                "302 Found\r\nLocation: http://127.0.0.1:1/keys",
                                "text/plain",
                                String::new(),
                            ),
                            Answer::Huge => (
                                "200 OK",
                                "application/json",
                                format!("{{\"keys\":[],\"pad\":\"{}\"}}", "a".repeat(1024 * 1024)),
                            ),
                            Answer::Page => (
                                "200 OK",
                                "text/html",
                                "<!doctype html><title>Sign in</title>".to_owned(),
                            ),
                        };
                        let head = format!(
                            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = socket.write_all(head.as_bytes()).await;
                        let _ = socket.write_all(body.as_bytes()).await;
                    });
                }
            });
            Self {
                address: config::address(&format!("http://127.0.0.1:{port}/keys")).unwrap(),
                answer,
                served,
            }
        }

        fn answer(&self, answer: Answer) {
            *self.answer.lock().unwrap() = answer;
        }

        fn served(&self) -> u64 {
            self.served.load(Ordering::SeqCst)
        }
    }

    fn set(signers: &[&Signer]) -> Answer {
        Answer::Keys(
            json!({ "keys": signers.iter().map(|s| s.jwk()).collect::<Vec<_>>() }).to_string(),
        )
    }

    /// Lets the next fetch start now, as if the last one were more than a minute ago.
    fn a_minute_later(keys: &Keys) {
        let mut state = lock(&keys.state);
        state.attempted = state
            .attempted
            .map(|at| at - BETWEEN - Duration::from_secs(1));
    }

    #[tokio::test]
    async fn rotated_keys_are_fetched_at_most_once_a_minute_however_many_unknown_ids_arrive() {
        let (old, new) = (Signer::new("old"), Signer::new("new"));
        let server = Server::start(set(&[&old])).await;
        let keys = Keys::new(server.address.clone());
        assert_eq!(keys.get(Some("old"), true).await.unwrap().len(), 1);
        assert_eq!(server.served(), 1);

        server.answer(set(&[&new]));
        // A flood of tokens naming keys the hub does not have: no fetch within the minute.
        for number in 0..200 {
            let id = format!("unknown-{number}");
            assert_eq!(
                keys.get(Some(&id), true).await.unwrap_err(),
                Reason::UnknownKey
            );
        }
        assert_eq!(
            keys.get(Some("new"), true).await.unwrap_err(),
            Reason::UnknownKey
        );
        assert_eq!(server.served(), 1);
        assert_eq!(keys.fetches(), 1);
        // The old key works on meanwhile.
        assert!(keys.get(Some("old"), false).await.is_ok());

        a_minute_later(&keys);
        let rotated = keys.get(Some("new"), true).await.unwrap();
        assert_eq!(rotated.len(), 1);
        assert_eq!(rotated[0].id.as_deref(), Some("new"));
        assert_eq!(server.served(), 2);
        // And again only one fetch for the next flood.
        for number in 0..50 {
            let id = format!("again-{number}");
            let _ = keys.get(Some(&id), true).await;
        }
        assert_eq!(server.served(), 2);
    }

    #[tokio::test]
    async fn keys_stay_in_use_while_the_key_address_is_out_of_reach() {
        let signer = Signer::new("one");
        let server = Server::start(set(&[&signer])).await;
        let keys = Keys::new(server.address.clone());
        assert!(keys.get(Some("one"), true).await.is_ok());
        server.answer(Answer::Page);
        {
            // The keys are no longer fresh: the next check fetches, and that fails.
            let mut state = lock(&keys.state);
            state.fetched = state.fetched.map(|at| at - FRESH - Duration::from_secs(1));
        }
        a_minute_later(&keys);
        assert!(keys.get(Some("one"), true).await.is_ok());
        tokio::time::timeout(Duration::from_secs(5), async {
            while keys.failure().is_none() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert!(keys.get(Some("one"), false).await.is_ok());
        {
            // An hour after the last fetch that worked, they are not used.
            let mut state = lock(&keys.state);
            state.fetched = state.fetched.map(|at| at - USABLE);
        }
        assert_eq!(
            keys.get(Some("one"), false).await.unwrap_err(),
            Reason::KeysUnavailable
        );
    }

    #[tokio::test]
    async fn a_key_address_that_redirects_floods_or_answers_with_a_page_gives_no_keys() {
        for (answer, expected) in [
            (Answer::Redirect, "redirect"),
            (Answer::Huge, "256 KiB"),
            (Answer::Page, "not JSON"),
        ] {
            let server = Server::start(answer).await;
            let failure = server.address.fetch().await.unwrap_err();
            assert!(failure.contains(expected), "{failure}");
        }
    }

    #[tokio::test]
    async fn a_key_address_that_hangs_gives_up_after_ten_seconds_and_holds_up_nobody_else() {
        let server = Server::start(Answer::Hang).await;
        let keys = Keys::new(server.address.clone());
        // A request with a session does not wait for keys.
        let started = tokio::time::Instant::now();
        assert_eq!(
            keys.get(None, false).await.unwrap_err(),
            Reason::KeysUnavailable
        );
        assert!(started.elapsed() < Duration::from_secs(1));
        tokio::time::timeout(Duration::from_secs(5), async {
            while server.served() != 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        // The server holds the request, so from here the clock can jump to the timeout.
        tokio::time::pause();
        // One for a new session waits for the fetch, which ends at the timeout.
        assert_eq!(
            keys.get(None, true).await.unwrap_err(),
            Reason::KeysUnavailable
        );
        let waited = started.elapsed();
        assert!(
            waited >= TIMEOUT - Duration::from_secs(1) && waited < WAIT + Duration::from_secs(1),
            "{waited:?}"
        );
        assert!(keys.failure().unwrap().contains("10 seconds"));
        assert_eq!(keys.fetches(), 1);
    }
}
