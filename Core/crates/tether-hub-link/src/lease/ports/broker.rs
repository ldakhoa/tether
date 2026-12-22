//! Reversed ports of simulators: one listener for each port, shared by every hold that asked for
//! it.
//!
//! The apps of every simulator reach the same loopback interface, so two simulators that both
//! want `localhost:8081` meet at one listener. For each connection the broker asks each hold
//! whether a process of its simulator has the other end ([`SocketOwner`]) and gives the
//! connection to that hold. A connection nobody claims (another simulator, a browser, a tool on
//! the Mac) is closed before a byte of it is read.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet};

use super::super::Code;
use super::Arrivals;

/// The two loopback addresses, which are separate for every port.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    V4,
    V6,
}

impl Family {
    pub const BOTH: [Self; 2] = [Self::V4, Self::V6];

    pub fn loopback(self) -> IpAddr {
        match self {
            Self::V4 => Ipv4Addr::LOCALHOST.into(),
            Self::V6 => Ipv6Addr::LOCALHOST.into(),
        }
    }

    fn address(self, port: u16) -> SocketAddr {
        SocketAddr::new(self.loopback(), port)
    }
}

/// A TCP socket on the Mac's loopback interface, as the process that owns it sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Socket {
    pub family: Family,
    /// The owner's own port.
    pub local: u16,
    /// The port at the other end, or None for a socket that listens.
    pub remote: Option<u16>,
}

/// Says which sockets belong to the simulator of one hold.
#[async_trait::async_trait]
pub trait SocketOwner: Send + Sync + 'static {
    /// Whether a process of the held simulator has `socket` now. False when that cannot be told.
    async fn owns(&self, socket: Socket) -> bool;

    /// Whether Tether or another tool of the Mac needs `port`, also while nothing listens there.
    fn reserves(&self, port: u16) -> bool;
}

/// How many connections of one port are looked up at once; the rest wait in the listener.
const LOOKUPS: usize = 16;
/// How long finding the owner of a connection may take.
const LOOKUP_LIMIT: Duration = Duration::from_secs(5);
/// How long the check for another listener on a port may take.
const PROBE_LIMIT: Duration = Duration::from_millis(500);
const BACKLOG: u32 = 128;

struct Member {
    seat: u64,
    owner: Arc<dyn SocketOwner>,
    arrivals: Arrivals,
}

type Members = Arc<Mutex<Vec<Member>>>;

struct Listening {
    members: Members,
    accepting: Vec<JoinHandle<()>>,
}

/// The reversed ports of this process.
#[derive(Default)]
pub struct Broker {
    ports: tokio::sync::Mutex<HashMap<u16, Listening>>,
    seats: std::sync::atomic::AtomicU64,
}

/// A hold's place at a port. Given back with [`Broker::leave`].
pub struct Seat {
    port: u16,
    seat: u64,
}

fn lock(members: &Members) -> MutexGuard<'_, Vec<Member>> {
    members
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Broker {
    /// The one broker of this process: a second listener on the same port could not start.
    pub fn shared() -> Arc<Self> {
        static SHARED: LazyLock<Arc<Broker>> = LazyLock::new(Arc::default);
        SHARED.clone()
    }

    /// Give `arrivals` the connections to `port` whose other end `owner` has. Refused with
    /// [`Code::PortInUse`] when something else on the Mac listens there.
    pub async fn join(
        &self,
        port: u16,
        owner: Arc<dyn SocketOwner>,
        arrivals: Arrivals,
    ) -> Result<Seat, Code> {
        let seat = self
            .seats
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let member = Member {
            seat,
            owner,
            arrivals,
        };
        let mut ports = self.ports.lock().await;
        if let Some(listening) = ports.get(&port) {
            lock(&listening.members).push(member);
            return Ok(Seat { port, seat });
        }
        let mut listeners = Vec::new();
        for family in Family::BOTH {
            match listen(family, port).await {
                Ok(listener) => listeners.push((family, listener)),
                Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
                    return Err(Code::PortInUse);
                }
                // A machine without IPv6 has nobody who could connect to that address.
                Err(_) if family == Family::V6 => {}
                Err(_) => return Err(Code::Internal),
            }
        }
        let members: Members = Arc::new(Mutex::new(vec![member]));
        let accepting = listeners
            .into_iter()
            .map(|(family, listener)| tokio::spawn(accept(listener, family, port, members.clone())))
            .collect();
        ports.insert(port, Listening { members, accepting });
        Ok(Seat { port, seat })
    }

    /// Give `seat` back. The port is closed on return when nobody else has it.
    pub async fn leave(&self, seat: &Seat) {
        let mut ports = self.ports.lock().await;
        let Some(listening) = ports.get_mut(&seat.port) else {
            return;
        };
        let empty = {
            let mut members = lock(&listening.members);
            members.retain(|member| member.seat != seat.seat);
            members.is_empty()
        };
        if empty && let Some(listening) = ports.remove(&seat.port) {
            for accepting in &listening.accepting {
                accepting.abort();
            }
            for accepting in listening.accepting {
                let _ = accepting.await;
            }
        }
    }
}

/// Listen on `port` of one loopback address (0 for any free one), and only when nothing else does.
/// A listener on every address of the machine would let this one in beside it, and lose its own
/// loopback connections to it: the port then counts as taken.
pub async fn listen(family: Family, port: u16) -> io::Result<TcpListener> {
    let bind = |reuse: bool| {
        let socket = match family {
            Family::V4 => TcpSocket::new_v4()?,
            Family::V6 => TcpSocket::new_v6()?,
        };
        socket.set_reuseaddr(reuse)?;
        socket.bind(family.address(port))?;
        socket.listen(BACKLOG)
    };
    // On Linux the option never lets two servers share a port. There it has to be set from the
    // start: a connection that just closed frees the port only if its own listener had it too.
    match bind(cfg!(target_os = "linux")) {
        // Connections of an earlier rule that just closed also hold the port for a while. Only
        // they do when nothing answers on it.
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
            for family in Family::BOTH {
                if !refuses(family, port).await {
                    return Err(error);
                }
            }
            bind(true)
        }
        result => result,
    }
}

/// Whether nothing listens on `port` of this loopback address.
async fn refuses(family: Family, port: u16) -> bool {
    let connect = TcpStream::connect(family.address(port));
    match tokio::time::timeout(PROBE_LIMIT, connect).await {
        // Refused, or the machine does not have this address. A listener that is too busy resets
        // the connection or lets it wait.
        Ok(Err(error)) => !matches!(
            error.kind(),
            io::ErrorKind::ConnectionReset
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::TimedOut
        ),
        _ => false,
    }
}

/// Take the connections of one listener and give each to the hold whose simulator made it.
async fn accept(listener: TcpListener, family: Family, port: u16, members: Members) {
    let looking = Arc::new(Semaphore::new(LOOKUPS));
    let mut lookups = JoinSet::new();
    loop {
        while lookups.try_join_next().is_some() {}
        let Ok(permit) = looking.clone().acquire_owned().await else {
            return;
        };
        let (connection, peer) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(_) => {
                // The process has no descriptor left, or the peer left already.
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        if peer.ip() != family.loopback() {
            continue;
        }
        let holds: Vec<_> = lock(&members)
            .iter()
            .map(|member| (member.owner.clone(), member.arrivals.clone()))
            .collect();
        let socket = Socket {
            family,
            local: peer.port(),
            remote: Some(port),
        };
        lookups.spawn(async move {
            let _permit = permit;
            // All at once: a hold that is slow to answer does not keep the others waiting.
            let mut asked: FuturesUnordered<_> = holds
                .into_iter()
                .map(
                    |(owner, arrivals)| async move { owner.owns(socket).await.then_some(arrivals) },
                )
                .collect();
            let found = tokio::time::timeout(LOOKUP_LIMIT, async {
                while let Some(answer) = asked.next().await {
                    if answer.is_some() {
                        return answer;
                    }
                }
                None
            })
            .await;
            if let Ok(Some(arrivals)) = found {
                let _ = connection.set_nodelay(true);
                // A hold that ended meanwhile, or whose client does not keep up, drops it.
                let _ = arrivals.try_send(Box::new(connection));
            }
        });
    }
}
