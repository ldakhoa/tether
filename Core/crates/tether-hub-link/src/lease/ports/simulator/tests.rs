//! The ports of simulators, with real loopback sockets. Which process owns a socket is what each
//! test says it is.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Mutex;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket};
use tokio::sync::mpsc;

use super::super::super::MAX_CONNECTIONS;
use super::super::broker::listen;
use super::*;

/// A simulator that owns the sockets it was given.
#[derive(Default)]
struct Owner {
    /// Local ports of its connections.
    ends: Mutex<HashSet<u16>>,
    /// Ports its servers listen on.
    listens: Mutex<HashSet<u16>>,
    /// Whether it also has the ends its servers accepted.
    accepts: bool,
    /// Ports the Mac needs for itself.
    reserved: Vec<u16>,
    /// The threads that look up sockets, shared by every hold, when a lookup takes time.
    threads: Option<Arc<Semaphore>>,
}

#[async_trait::async_trait]
impl SocketOwner for Owner {
    async fn owns(&self, socket: Socket) -> bool {
        if let Some(threads) = &self.threads {
            let _thread = threads.acquire().await.unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        match socket.remote {
            None => self.listens.lock().unwrap().contains(&socket.local),
            Some(_) if self.listens.lock().unwrap().contains(&socket.local) => self.accepts,
            Some(_) => self.ends.lock().unwrap().contains(&socket.local),
        }
    }

    fn reserves(&self, port: u16) -> bool {
        self.reserved.contains(&port)
    }
}

impl Owner {
    /// One of its apps connects to `localhost:port`.
    async fn connect(&self, family: Family, port: u16) -> std::io::Result<TcpStream> {
        let socket = match family {
            Family::V4 => TcpSocket::new_v4()?,
            Family::V6 => TcpSocket::new_v6()?,
        };
        socket.bind(SocketAddr::new(family.loopback(), 0))?;
        self.ends
            .lock()
            .unwrap()
            .insert(socket.local_addr()?.port());
        socket
            .connect(SocketAddr::new(family.loopback(), port))
            .await
    }
}

/// The loopback addresses this machine has: a container can be without IPv6.
fn families() -> impl Iterator<Item = Family> {
    let has = |family: &Family| std::net::UdpSocket::bind((family.loopback(), 0)).is_ok();
    let families: Vec<_> = Family::BOTH.into_iter().filter(has).collect();
    assert!(families.contains(&Family::V4));
    families.into_iter()
}

/// A port nothing listens on.
async fn free_port() -> u16 {
    let has_v6 = families().any(|family| family == Family::V6);
    loop {
        let first = listen(Family::V4, 0).await.unwrap();
        let port = first.local_addr().unwrap().port();
        if !has_v6 || listen(Family::V6, port).await.is_ok() {
            return port;
        }
    }
}

struct Held {
    simulator: Simulator,
    owner: Arc<Owner>,
}

fn held(broker: &Arc<Broker>) -> Held {
    held_by(broker, Owner::default())
}

fn held_by(broker: &Arc<Broker>, owner: Owner) -> Held {
    let owner = Arc::new(owner);
    Held {
        simulator: Simulator::with_broker(owner.clone(), broker.clone()),
        owner,
    }
}

async fn next(arriving: &mut mpsc::Receiver<Box<dyn Io>>) -> Box<dyn Io> {
    tokio::time::timeout(Duration::from_secs(5), arriving.recv())
        .await
        .expect("the connection arrives")
        .unwrap()
}

/// Whether the other side closed `stream` without sending a byte.
async fn hung_up(stream: &mut TcpStream) -> bool {
    let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut [0])).await;
    matches!(read, Ok(Ok(0) | Err(_)))
}

#[tokio::test]
async fn only_the_held_simulators_processes_reach_a_reversed_port() {
    let device = held(&Arc::default());
    let port = free_port().await;
    let (arrivals, mut arriving) = mpsc::channel(8);
    device.simulator.reverse(port, arrivals).await.unwrap();
    for family in families() {
        // Another process of the Mac: closed, and nobody hears of it.
        let mut stranger = TcpStream::connect((family.loopback(), port)).await.unwrap();
        let _ = stranger.write_all(b"GET / HTTP/1.1\r\n\r\n").await;
        assert!(hung_up(&mut stranger).await);
        assert!(arriving.try_recv().is_err());
        let mut app = device.owner.connect(family, port).await.unwrap();
        let mut arrived = next(&mut arriving).await;
        app.write_all(b"ping").await.unwrap();
        let mut read = [0; 4];
        arrived.read_exact(&mut read).await.unwrap();
        assert_eq!(&read, b"ping");
    }
}

#[tokio::test]
async fn two_simulators_share_a_port_and_each_reaches_its_own_client() {
    let broker = Arc::default();
    let (first, second) = (held(&broker), held(&broker));
    let port = free_port().await;
    let (arrivals, mut to_first) = mpsc::channel(8);
    first.simulator.reverse(port, arrivals).await.unwrap();
    let (arrivals, mut to_second) = mpsc::channel(8);
    second.simulator.reverse(port, arrivals).await.unwrap();
    let mut app = second.owner.connect(Family::V4, port).await.unwrap();
    app.write_all(b"2").await.unwrap();
    let mut arrived = next(&mut to_second).await;
    assert_eq!(arrived.read_u8().await.unwrap(), b'2');
    assert!(to_first.try_recv().is_err());
    let _app = first.owner.connect(Family::V4, port).await.unwrap();
    next(&mut to_first).await;
    // One hold's end leaves the other's rule, and only the last closes the port.
    assert!(first.simulator.close().await);
    let mut late = first.owner.connect(Family::V4, port).await.unwrap();
    assert!(hung_up(&mut late).await);
    let _app = second.owner.connect(Family::V4, port).await.unwrap();
    next(&mut to_second).await;
    second.simulator.end_reverse(port).await.unwrap();
    for family in Family::BOTH {
        assert!(TcpStream::connect((family.loopback(), port)).await.is_err());
    }
}

#[tokio::test]
async fn a_port_something_on_the_mac_listens_on_is_refused() {
    let device = held(&Arc::default());
    let addresses = families().flat_map(|family| match family {
        Family::V4 => ["127.0.0.1:0", "0.0.0.0:0"],
        Family::V6 => ["[::1]:0", "[::]:0"],
    });
    for address in addresses {
        let other = TcpListener::bind(address).await.unwrap();
        let port = other.local_addr().unwrap().port();
        let (arrivals, _arriving) = mpsc::channel(8);
        assert_eq!(
            device.simulator.reverse(port, arrivals).await,
            Err(Code::PortInUse),
            "{address}"
        );
        // Nothing of the attempt is left: the port is free once the other server is gone.
        drop(other);
        let (arrivals, _arriving) = mpsc::channel(8);
        assert_eq!(device.simulator.reverse(port, arrivals).await, Ok(()));
        device.simulator.end_reverse(port).await.unwrap();
    }
}

#[tokio::test]
async fn a_port_the_mac_needs_is_refused_while_nothing_listens_on_it() {
    let port = free_port().await;
    let owner = Owner {
        reserved: vec![port],
        ..Owner::default()
    };
    let device = held_by(&Arc::default(), owner);
    for port in [port, health::DEFAULT_PORT] {
        let (arrivals, _arriving) = mpsc::channel(8);
        let refused = device.simulator.reverse(port, arrivals).await;
        assert_eq!(refused, Err(Code::PortInUse));
    }
    for family in Family::BOTH {
        assert!(TcpStream::connect((family.loopback(), port)).await.is_err());
    }
}

#[tokio::test]
async fn no_rule_opens_after_the_hold_ended() {
    let device = held(&Arc::default());
    let port = free_port().await;
    assert!(device.simulator.close().await);
    let (arrivals, _arriving) = mpsc::channel(8);
    let late = device.simulator.reverse(port, arrivals).await;
    assert_eq!(late, Err(Code::Ended));
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
}

#[tokio::test]
async fn a_busy_hold_does_not_keep_another_waiting() {
    let broker = Arc::default();
    let threads = Arc::new(Semaphore::new(4));
    let slow = || Owner {
        threads: Some(threads.clone()),
        ..Owner::default()
    };
    let (busy, other) = (held_by(&broker, slow()), held_by(&broker, slow()));
    let port = free_port().await;
    let (arrivals, _to_busy) = mpsc::channel(8);
    busy.simulator.reverse(port, arrivals).await.unwrap();
    let (arrivals, mut to_other) = mpsc::channel(8);
    other.simulator.reverse(port, arrivals).await.unwrap();
    // A server that never accepts, and as many connections to it as a hold may have.
    let server = listen(Family::V4, 0).await.unwrap();
    let silent = server.local_addr().unwrap().port();
    busy.owner.listens.lock().unwrap().insert(silent);
    let simulator = Arc::new(busy.simulator);
    let mut connections = tokio::task::JoinSet::new();
    for _ in 0..MAX_CONNECTIONS {
        let simulator = simulator.clone();
        connections.spawn(async move { simulator.connect(silent).await.is_ok() });
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let _app = other.owner.connect(Family::V4, port).await.unwrap();
    // One after another on the four threads, their lookups alone take more than three seconds.
    tokio::time::timeout(Duration::from_secs(2), to_other.recv())
        .await
        .expect("the other hold's connection is not behind them")
        .unwrap();
}

#[tokio::test]
async fn a_port_is_free_again_right_after_a_rule_with_connections() {
    let broker = Arc::default();
    let port = free_port().await;
    for _ in 0..3 {
        // One hold after another; a hold that ended takes no new rule.
        let device = held(&broker);
        let (arrivals, mut arriving) = mpsc::channel(8);
        device.simulator.reverse(port, arrivals).await.unwrap();
        let mut app = device.owner.connect(Family::V4, port).await.unwrap();
        // The Mac's side closes first, which leaves the connection waiting on its port.
        drop(next(&mut arriving).await);
        assert!(hung_up(&mut app).await);
        assert!(device.simulator.close().await);
    }
}

/// A server on both loopback addresses, which says whether it heard a byte.
async fn server() -> (u16, tokio::task::JoinHandle<bool>) {
    let listener = listen(Family::V4, 0).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let serving = tokio::spawn(async move {
        let (mut connection, _) = listener.accept().await.unwrap();
        let mut byte = [0];
        let heard = matches!(connection.read(&mut byte).await, Ok(1));
        let _ = connection.write_all(&byte).await;
        heard
    });
    (port, serving)
}

#[tokio::test]
async fn a_forwarded_connection_reaches_the_simulators_server() {
    let owner = Arc::new(Owner {
        accepts: true,
        ..Owner::default()
    });
    let simulator = Simulator::with_broker(owner.clone(), Arc::default());
    let (port, serving) = server().await;
    owner.listens.lock().unwrap().insert(port);
    let mut connection = simulator.connect(port).await.ok().unwrap();
    connection.write_all(b"x").await.unwrap();
    assert_eq!(connection.read_u8().await.unwrap(), b'x');
    assert!(serving.await.unwrap());
}

#[tokio::test]
async fn a_server_of_the_mac_is_not_forwarded() {
    let device = held(&Arc::default());
    let (port, serving) = server().await;
    let refused = device.simulator.connect(port).await.err();
    assert_eq!(refused, Some(Code::NothingListening));
    assert!(!serving.is_finished(), "it was never connected to");
    serving.abort();
}

#[tokio::test]
async fn a_port_that_changes_hands_after_the_check_carries_nothing() {
    // The simulator's process listened when it was asked, and another one accepted.
    let mut device = held(&Arc::default());
    device.simulator.accept_limit = Duration::from_millis(50);
    let (port, serving) = server().await;
    device.owner.listens.lock().unwrap().insert(port);
    let refused = device.simulator.connect(port).await.err();
    assert_eq!(refused, Some(Code::NothingListening));
    assert!(!serving.await.unwrap(), "not a byte reached it");
}
