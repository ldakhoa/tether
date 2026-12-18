use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const DEFAULT_PORT: u16 = 48640;
pub const LISTEN_VARIABLE: &str = "TETHER_HUB_LISTEN";
pub const HUB_HEADER: &str = "x-tether-hub";
/// What the hub puts in [`HUB_HEADER`] of a 503 for a request it has done nothing with. Only an
/// answer with it may be sent again: a 503 from something in between, such as a reverse proxy,
/// does not say whether the hub got the request.
pub const HUB_BUSY: &str = "busy";

pub fn listen_address(text: Option<&str>) -> Result<SocketAddr, String> {
    let Some(text) = text else {
        return Ok(SocketAddr::from((Ipv4Addr::LOCALHOST, DEFAULT_PORT)));
    };
    let text = text.trim();
    if let Ok(address) = text.parse() {
        return Ok(address);
    }
    if let Ok(port) = text
        .strip_prefix("localhost:")
        .unwrap_or(text)
        .parse::<u16>()
    {
        return Ok(SocketAddr::from((Ipv4Addr::LOCALHOST, port)));
    }
    Err(format!(
        "“{text}” is not an address to listen on, such as 127.0.0.1:{DEFAULT_PORT} or 0.0.0.0:{DEFAULT_PORT}."
    ))
}

pub fn local_address(listen: SocketAddr) -> SocketAddr {
    let ip = match listen.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    SocketAddr::new(ip, listen.port())
}

pub async fn response(address: SocketAddr, timeout: Duration) -> io::Result<Vec<u8>> {
    tokio::time::timeout(timeout, async {
        let mut stream = tokio::net::TcpStream::connect(address).await?;
        stream
            .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await?;
        let mut answer = Vec::new();
        stream.take(4096).read_to_end(&mut answer).await?;
        Ok(answer)
    })
    .await
    .map_err(|_| io::ErrorKind::TimedOut)?
}
