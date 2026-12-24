//! What the proxy makes of a request, and the conversations it carries, with a server on this
//! machine that stands for every host.

use std::net::SocketAddr;
use std::sync::Mutex;

use tokio::io::DuplexStream;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use super::*;

fn plain(request: &str) -> (String, Body) {
    match Request::read(request.as_bytes()).expect(request).kind {
        Kind::Plain(head, body) => (String::from_utf8(head).unwrap(), body),
        _ => panic!("not a plain request: {request}"),
    }
}

#[test]
fn a_plain_request_reaches_its_server_as_one_of_its_own() {
    let (head, body) = plain(
        "GET http://api.example.com:8080/v1/items?all=1#top HTTP/1.1\r\n\
         Host: other.example.com\r\nUser-Agent: Test\r\nX-Hop: 1\r\n\
         Proxy-Connection: keep-alive\r\nProxy-Authorization: Basic abc\r\n\
         Connection: keep-alive, x-hop\r\n\r\n",
    );
    // The host that was checked, and nothing that was only for the proxy.
    assert_eq!(
        head,
        "GET /v1/items?all=1 HTTP/1.1\r\nHost: api.example.com:8080\r\nUser-Agent: Test\r\n\
         Connection: close\r\n\r\n"
    );
    assert!(body.is_over());
    let (head, body) = plain("POST http://example.com?a=b HTTP/1.1\r\nContent-Length: 12\r\n\r\n");
    assert!(head.starts_with("POST /?a=b HTTP/1.1\r\nHost: example.com\r\n"));
    assert_eq!(body, Body::Bytes(12));
}

#[test]
fn a_request_two_readers_could_take_apart_differently_is_refused() {
    for request in [
        "GET / HTTP/1.1\r\nHost: example.com\r\n\r\n",
        "GET https://example.com/ HTTP/1.1\r\n\r\n",
        "GET http://someone@example.com/ HTTP/1.1\r\n\r\n",
        "GET http:///path HTTP/1.1\r\n\r\n",
        "GET http://127.1/ HTTP/1.1\r\n\r\n",
        "GET http://example.com/ HTTP/2\r\n\r\n",
        "GET http://example.com/ more HTTP/1.1\r\n\r\n",
        "GET http://example.com/ HTTP/1.1\r\nA: b\nHost: other\r\n\r\n",
        "GET http://example.com/ HTTP/1.1\r\nA: b\r\n folded\r\n\r\n",
        "GET http://example.com/ HTTP/1.1\r\nA : b\r\n\r\n",
        "GET http://example.com/ HTTP/1.1\r\nno colon\r\n\r\n",
        "POST http://example.com/ HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\n",
        "POST http://example.com/ HTTP/1.1\r\nContent-Length: +1\r\n\r\n",
        "POST http://example.com/ HTTP/1.1\r\nContent-Length:\r\n\r\n",
        "POST http://example.com/ HTTP/1.1\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n",
        "POST http://example.com/ HTTP/1.1\r\nTransfer-Encoding: gzip, chunked\r\n\r\n",
        "POST http://example.com/ HTTP/1.1\r\nTransfer-Encoding: identity\r\n\r\n",
        "POST http://example.com/ HTTP/1.0\r\nTransfer-Encoding: chunked\r\n\r\n",
        "CONNECT example.com HTTP/1.1\r\n\r\n",
        "CONNECT example.com:0 HTTP/1.1\r\n\r\n",
        "CONNECT http://example.com:443 HTTP/1.1\r\n\r\n",
    ] {
        assert!(Request::read(request.as_bytes()).is_none(), "{request:?}");
    }
    let many = "A: b\r\n".repeat(MAX_FIELDS + 1);
    let request = format!("GET http://example.com/ HTTP/1.1\r\n{many}\r\n");
    assert!(Request::read(request.as_bytes()).is_none());
}

#[test]
fn the_end_of_a_body_is_found_however_it_arrives() {
    let chunked = b"4;name=value\r\nWiki\r\n00a\r\n0123456789\r\n0\r\nTrailer: x\r\n\r\n";
    let (_, body) =
        plain("POST http://example.com/ HTTP/1.1\r\nTransfer-Encoding: Chunked\r\n\r\n");
    let after = [chunked.as_slice(), b"GET / HTTP/1.1"].concat();
    for size in [1, 2, 3, 7, after.len()] {
        let (mut body, mut taken) = (body, 0);
        for piece in after.chunks(size) {
            let count = body.take(piece).unwrap();
            taken += count;
            if body.is_over() {
                break;
            }
            assert_eq!(count, piece.len());
        }
        assert!(body.is_over(), "in pieces of {size}");
        assert_eq!(taken, chunked.len(), "in pieces of {size}");
    }
    let mut counted = Body::Bytes(5);
    assert_eq!(counted.take(b"abc"), Some(3));
    assert_eq!(counted.take(b"defg"), Some(2));
    assert!(counted.is_over());
    for wrong in [
        "\r\n",
        "g\r\n",
        "-1\r\n",
        "4\nWiki",
        "4\r\nWikipedia",
        "4;a\nWiki",
        "1000000000000000\r\n",
    ] {
        let mut body = SIZE;
        assert_eq!(body.take(wrong.as_bytes()), None, "{wrong:?}");
    }
}

/// Leads `*.example.com` to the test's server and refuses everything else.
struct ToServer {
    server: SocketAddr,
    asked: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl Way for ToServer {
    async fn connect(&self, host: &Host, port: u16) -> Result<TcpStream, Refused> {
        self.asked.lock().unwrap().push(format!("{host}:{port}"));
        if !host.to_string().ends_with(".example.com") {
            return Err(Refused {
                status: FORBIDDEN,
                note: format!("{host} is not listed."),
            });
        }
        Ok(TcpStream::connect(self.server).await.unwrap())
    }
}

struct Talk {
    app: DuplexStream,
    server: TcpListener,
    served: JoinHandle<(Result<(), String>, Vec<String>)>,
}

async fn talk() -> Talk {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let way = ToServer {
        server: server.local_addr().unwrap(),
        asked: Mutex::default(),
    };
    let (app, mut ours) = tokio::io::duplex(1024);
    let served = tokio::spawn(async move {
        let served = serve(&mut ours, &way).await;
        (served, way.asked.into_inner().unwrap())
    });
    Talk {
        app,
        server,
        served,
    }
}

const PATIENCE: Duration = Duration::from_secs(60);

/// Read until `end` has been read.
async fn until(from: &mut (impl AsyncRead + Unpin), end: &str) -> String {
    let mut read = Vec::new();
    let all = async {
        while !read.ends_with(end.as_bytes()) {
            read.push(from.read_u8().await.unwrap());
        }
    };
    let done = tokio::time::timeout(PATIENCE, all).await.is_ok();
    let read = String::from_utf8(read).unwrap();
    assert!(done, "{end:?} never came after {read:?}");
    read
}

async fn everything(from: &mut (impl AsyncRead + Unpin)) -> String {
    let mut read = String::new();
    tokio::time::timeout(PATIENCE, from.read_to_string(&mut read))
        .await
        .expect("the connection ends")
        .unwrap();
    read
}

#[tokio::test]
async fn a_tunnel_carries_what_it_does_not_read() {
    let mut talk = talk().await;
    // The first bytes for the server may come with the request.
    talk.app
        .write_all(
            b"CONNECT api.example.com:443 HTTP/1.1\r\nHost: api.example.com:443\r\n\r\n\x16\x03",
        )
        .await
        .unwrap();
    let (mut server, _) = talk.server.accept().await.unwrap();
    until(&mut talk.app, "\r\n\r\n").await;
    let mut read = [0; 2];
    server.read_exact(&mut read).await.unwrap();
    assert_eq!(read, *b"\x16\x03");
    server.write_all(b"\xff\0").await.unwrap();
    talk.app.read_exact(&mut read).await.unwrap();
    assert_eq!(read, *b"\xff\0");
    drop((server, talk.app));
    let (served, asked) = talk.served.await.unwrap();
    assert_eq!(
        (served, asked),
        (Ok(()), vec!["api.example.com:443".into()])
    );
}

/// The second request of a connection may be for a host nobody checked.
#[tokio::test]
async fn a_connection_carries_one_request_and_one_answer() {
    let mut talk = talk().await;
    let app = b"POST http://a.example.com/one HTTP/1.1\r\nContent-Length: 3\r\n\r\nabc\
        GET http://169.254.169.254/two HTTP/1.1\r\n\r\n";
    talk.app.write_all(app).await.unwrap();
    let (mut server, _) = talk.server.accept().await.unwrap();
    let request = until(&mut server, "abc").await;
    assert!(request.starts_with("POST /one HTTP/1.1\r\nHost: a.example.com\r\n"));
    server
        .write_all(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nConnection: keep-alive\r\nKeep-Alive: timeout=5\r\nContent-Length: 2\r\n\r\nhi")
        .await
        .unwrap();
    server.shutdown().await.unwrap();
    assert_eq!(
        everything(&mut talk.app).await,
        "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi"
    );
    assert_eq!(
        everything(&mut server).await,
        "",
        "the second one went nowhere"
    );
    let (served, asked) = talk.served.await.unwrap();
    assert_eq!((served, asked), (Ok(()), vec!["a.example.com:80".into()]));
}

#[tokio::test]
async fn a_web_socket_goes_on_after_its_upgrade() {
    let mut talk = talk().await;
    let app = b"GET http://a.example.com/socket HTTP/1.1\r\nHost: a.example.com\r\n\
        Connection: keep-alive, Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: x\r\n\r\n";
    talk.app.write_all(app).await.unwrap();
    let (mut server, _) = talk.server.accept().await.unwrap();
    let request = until(&mut server, "\r\n\r\n").await;
    assert!(request.contains("\r\nUpgrade: websocket\r\nConnection: upgrade\r\n"));
    let switch =
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n";
    server
        .write_all(format!("{switch}first").as_bytes())
        .await
        .unwrap();
    assert_eq!(
        until(&mut talk.app, "first").await,
        format!("{switch}first")
    );
    talk.app.write_all(b"second").await.unwrap();
    until(&mut server, "second").await;
}

#[tokio::test]
async fn a_refused_app_hears_no_more_than_that() {
    for (request, status, note) in [
        (
            "CONNECT secret.internal:443 HTTP/1.1\r\n\r\n",
            FORBIDDEN,
            "secret.internal is not listed.",
        ),
        (
            "SSH-2.0-client\r\n\r\n",
            BAD_REQUEST,
            "a request it does not take",
        ),
    ] {
        let mut talk = talk().await;
        talk.app.write_all(request.as_bytes()).await.unwrap();
        let answer = everything(&mut talk.app).await;
        assert!(
            answer.starts_with(&format!("HTTP/1.1 {status}\r\n")),
            "{answer}"
        );
        assert!(
            !answer.contains("internal") && !answer.contains("listed"),
            "{answer}"
        );
        assert!(talk.served.await.unwrap().0.unwrap_err().contains(note));
    }
    // A head without an end is given up at its limit.
    let mut talk = talk().await;
    let long = vec![b'a'; MAX_HEAD + 4096];
    let _ = talk.app.write_all(&long).await;
    assert!(talk.served.await.unwrap().0.is_err());
}

#[tokio::test]
async fn a_server_that_speaks_something_else_is_a_bad_gateway() {
    let mut talk = talk().await;
    let app = b"GET http://a.example.com/ HTTP/1.1\r\n\r\n";
    talk.app.write_all(app).await.unwrap();
    let (mut server, _) = talk.server.accept().await.unwrap();
    until(&mut server, "\r\n\r\n").await;
    server.write_all(b"220 mail ready\r\n\r\n").await.unwrap();
    let answer = everything(&mut talk.app).await;
    assert!(answer.starts_with("HTTP/1.1 502 "), "{answer}");
}
