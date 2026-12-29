use tokio::io::{AsyncReadExt, DuplexStream};

use super::*;

type Client = WebSocketStream<DuplexStream>;

/// Both ends of a socket that goes through the hub, and what ends the hold.
async fn passing(client_buffer: usize) -> (Client, DuplexStream, CancellationToken) {
    let (server, client) = tokio::io::duplex(client_buffer);
    let (hub, mac) = tokio::io::duplex(8 * 1024 * 1024);
    let server =
        WebSocketStream::from_raw_socket(server, Role::Server, Some(socket_config())).await;
    let client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
    let over = CancellationToken::new();
    let ended = over.clone();
    tokio::spawn(async move { pass(server, hub, ended.cancelled()).await });
    (client, mac, over)
}

/// The client's next message that is no ping.
async fn next(client: &mut Client) -> Option<Message> {
    loop {
        match client.next().await? {
            Ok(Message::Ping(_)) => {}
            Ok(message) => return Some(message),
            Err(_) => return None,
        }
    }
}

async fn ended(client: &mut Client) -> Value {
    let Some(Message::Text(text)) = next(client).await else {
        panic!("a last message was expected");
    };
    let last: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(last["type"], "ended");
    assert!(matches!(next(client).await, Some(Message::Close(_)) | None));
    last["code"].clone()
}

#[test]
fn the_query_names_a_codec_and_a_rate_within_its_bounds() {
    let fps = |query| options(query).map(|options| options.jpeg_fps);
    assert_eq!(fps(None), Ok(None));
    assert_eq!(fps(Some("codec=h264")), Ok(None));
    assert_eq!(fps(Some("codec=jpeg")), Ok(Some(DEFAULT_JPEG_FPS)));
    assert_eq!(fps(Some("codec=jpeg&fps=15")), Ok(Some(15)));
    for wrong in [
        "codec=vp9",
        "codec=jpeg&fps=0",
        "codec=jpeg&fps=16",
        "codec=jpeg&fps=999",
        "codec=h264&fps=5",
        "fps=5",
        "codec=jpeg&codec=h264",
        "codec",
        "token=abc",
    ] {
        assert_eq!(fps(Some(wrong)), Err(PARAMETERS), "{wrong}");
    }
}

#[tokio::test]
async fn messages_pass_whole_and_nothing_follows_the_end() {
    let (mut client, mut mac, over) = passing(1 << 20).await;
    client.send(Message::text("{\"seq\":1}")).await.unwrap();
    loop {
        match frames::receive(&mut mac, MAX_TEXT, false).await.unwrap() {
            Frame::Alive => {}
            frame => {
                assert_eq!(frame, Frame::Text(b"{\"seq\":1}".to_vec()));
                break;
            }
        }
    }
    let picture = vec![7; 200_000];
    frames::send(&mut mac, &Frame::Text(b"hello".to_vec()))
        .await
        .unwrap();
    frames::send(&mut mac, &Frame::Picture(picture.clone()))
        .await
        .unwrap();
    assert_eq!(next(&mut client).await, Some(Message::text("hello")));
    assert_eq!(next(&mut client).await, Some(Message::binary(picture)));

    // The hold ends while the Mac still has pictures on their way.
    over.cancel();
    frames::send(&mut mac, &Frame::Picture(vec![1]))
        .await
        .unwrap();
    assert_eq!(ended(&mut client).await, "hold_ended");
}

#[tokio::test]
async fn the_last_word_of_the_mac_is_the_last_message() {
    let (mut client, mut mac, _over) = passing(1 << 20).await;
    let last = json!({"type": "ended", "code": "screen_lost"}).to_string();
    frames::send(&mut mac, &Frame::Last(last.into_bytes()))
        .await
        .unwrap();
    let _ = frames::send(&mut mac, &Frame::Picture(vec![1])).await;
    assert_eq!(ended(&mut client).await, "screen_lost");
}

/// The Mac's circuit closes, whose end lifts the fingers.
async fn closes(mac: &mut DuplexStream) {
    let mut rest = Vec::new();
    mac.read_to_end(&mut rest).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_client_that_stops_reading_loses_the_socket() {
    let (_client, mut mac, _over) = passing(1024).await;
    let started = Instant::now();
    frames::send(&mut mac, &Frame::Picture(vec![0; 100_000]))
        .await
        .unwrap();
    closes(&mut mac).await;
    assert!(started.elapsed() >= STALLED - ALIVE_INTERVAL);
    assert!(started.elapsed() < 2 * STALLED);
}

#[tokio::test(start_paused = true)]
async fn ending_a_hold_during_a_picture_never_flushes_the_rest_to_the_viewer() {
    let (mut client, mut mac, over) = passing(1).await;
    frames::send(&mut mac, &Frame::Picture(vec![7; 4096]))
        .await
        .unwrap();
    // Only the first byte of a binary WebSocket frame fits. End the hold before
    // giving the hub room to send another byte.
    let reader = client.get_mut();
    assert_eq!(reader.read_u8().await.unwrap(), 0x82);
    over.cancel();
    let mut rest = Vec::new();
    reader.read_to_end(&mut rest).await.unwrap();
    assert!(rest.is_empty(), "{} more bytes after the hold", rest.len());
    closes(&mut mac).await;
}

#[tokio::test(start_paused = true)]
async fn a_client_that_answers_no_ping_loses_the_socket() {
    // Its connection still takes what is sent, as one does whose machine went to sleep.
    let (_client, mut mac, _over) = passing(1 << 20).await;
    let started = Instant::now();
    closes(&mut mac).await;
    assert!(started.elapsed() >= STALLED && started.elapsed() < 2 * STALLED);
}

#[tokio::test]
async fn a_message_that_is_too_long_or_not_text_ends_the_socket() {
    let long = "x".repeat(tether_hub_link::lease::screen::MAX_INPUT + 1);
    for wrong in [Message::text(long), Message::binary(vec![1])] {
        let (mut client, mut mac, _over) = passing(1 << 20).await;
        client.send(wrong).await.unwrap();
        assert_eq!(ended(&mut client).await, "invalid_request");
        // It never reached the Mac.
        let mut rest = Vec::new();
        mac.read_to_end(&mut rest).await.unwrap();
        assert!(rest.len() < 64);
    }
}
