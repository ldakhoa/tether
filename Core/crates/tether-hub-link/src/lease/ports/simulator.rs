//! The ports of a held simulator: loopback sockets of the Mac that belong to its processes.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::time::Instant;

use super::super::Code;
use super::broker::{Broker, Family, Seat, Socket, SocketOwner};
use super::{Arrivals, Io, PortDevice, PortList};
use crate::health;

/// How long connecting to a port of the Mac's own loopback interface may take.
const CONNECT_LIMIT: Duration = Duration::from_secs(5);
/// How long the simulator's server may take to accept a connection.
const ACCEPT_LIMIT: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 10_000 });
/// The first and the longest pause between two looks for the accepted connection.
const LOOK_AGAIN: (Duration, Duration) = (Duration::from_millis(5), Duration::from_millis(250));

/// How many lookups of one hold run at once. A lookup reads the sockets of many processes, and
/// all holds of the Mac share the threads that do it.
const TURNS: usize = 2;

/// The owner of a hold's sockets, asked at most [`TURNS`] questions at a time. A question whose
/// asker gave up is not put.
struct InTurn {
    owner: Arc<dyn SocketOwner>,
    turns: Semaphore,
}

#[async_trait::async_trait]
impl SocketOwner for InTurn {
    async fn owns(&self, socket: Socket) -> bool {
        let Ok(_turn) = self.turns.acquire().await else {
            return false;
        };
        self.owner.owns(socket).await
    }

    fn reserves(&self, port: u16) -> bool {
        self.owner.reserves(port)
    }
}

/// One hold's way to the ports of its simulator.
pub struct Simulator {
    owner: Arc<dyn SocketOwner>,
    broker: Arc<Broker>,
    seats: tokio::sync::Mutex<Seats>,
    reachable: Option<PortList>,
    /// [`ACCEPT_LIMIT`], except in a test that shortens it.
    accept_limit: Duration,
}

#[derive(Default)]
struct Seats {
    taken: HashMap<u16, Seat>,
    /// The hold ended.
    closed: bool,
}

impl Simulator {
    pub fn new(owner: Arc<dyn SocketOwner>) -> Self {
        Self::with_broker(owner, Broker::shared())
    }

    pub(crate) fn with_broker(owner: Arc<dyn SocketOwner>, broker: Arc<Broker>) -> Self {
        Self {
            owner: Arc::new(InTurn {
                owner,
                turns: Semaphore::new(TURNS),
            }),
            broker,
            seats: Default::default(),
            reachable: None,
            accept_limit: ACCEPT_LIMIT,
        }
    }

    /// For a simulator in a sandbox, whose apps reach only `ports` of the Mac's loopback
    /// interface. None for any.
    pub fn reaching(mut self, ports: Option<PortList>) -> Self {
        self.reachable = ports;
        self
    }

    /// Whether the simulator has the server's end of `connection`, a connection to its `port`.
    /// The process that listened a moment ago may have gone, and another one on the Mac taken the
    /// port; the end that accepted says for certain who is there.
    async fn accepted(&self, family: Family, port: u16, connection: &TcpStream) -> bool {
        let Ok(own) = connection.local_addr() else {
            return false;
        };
        let end = Socket {
            family,
            local: port,
            remote: Some(own.port()),
        };
        let deadline = Instant::now() + self.accept_limit;
        let mut pause = LOOK_AGAIN.0;
        while Instant::now() < deadline {
            if self.owner.owns(end).await {
                return true;
            }
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(LOOK_AGAIN.1);
        }
        false
    }
}

#[async_trait::async_trait]
impl PortDevice for Simulator {
    async fn reverse(&self, port: u16, arrivals: Arrivals) -> Result<(), Code> {
        let mut seats = self.seats.lock().await;
        if seats.closed {
            return Err(Code::Ended);
        }
        if seats.taken.contains_key(&port) {
            return Err(Code::RuleExists);
        }
        // Listening there would keep the program the port is for from starting.
        if port == health::DEFAULT_PORT || self.owner.reserves(port) {
            return Err(Code::PortInUse);
        }
        let seat = self.broker.join(port, self.owner.clone(), arrivals).await?;
        seats.taken.insert(port, seat);
        Ok(())
    }

    async fn end_reverse(&self, port: u16) -> Result<(), Code> {
        let mut seats = self.seats.lock().await;
        if let Some(seat) = seats.taken.get(&port) {
            self.broker.leave(seat).await;
            seats.taken.remove(&port);
        }
        Ok(())
    }

    async fn reachable(&self) -> Result<Option<PortList>, Code> {
        Ok(self.reachable.clone())
    }

    async fn check_forward(&self, _port: u16) -> Result<(), Code> {
        // Each connection looks for the process that listens.
        Ok(())
    }

    async fn connect(&self, port: u16) -> Result<Box<dyn Io>, Code> {
        for family in Family::BOTH {
            let listener = Socket {
                family,
                local: port,
                remote: None,
            };
            if !self.owner.owns(listener).await {
                continue;
            }
            let connect = TcpStream::connect((family.loopback(), port));
            let Ok(Ok(connection)) = tokio::time::timeout(CONNECT_LIMIT, connect).await else {
                continue;
            };
            if self.accepted(family, port, &connection).await {
                let _ = connection.set_nodelay(true);
                return Ok(Box::new(connection));
            }
        }
        Err(Code::NothingListening)
    }

    async fn close(&self) -> bool {
        let mut seats = self.seats.lock().await;
        seats.closed = true;
        for seat in seats.taken.values() {
            self.broker.leave(seat).await;
        }
        seats.taken.clear();
        true
    }
}

#[cfg(test)]
mod tests;
