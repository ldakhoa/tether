use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tether_hub_link::watch::{FRAME_LIMIT, socket_config};
use tether_hub_link::{HubAddress, dial::Dialer};
use tokio_tungstenite::tungstenite::{
    Message,
    protocol::frame::{
        Frame,
        coding::{Data, OpCode},
    },
};

use super::{Fleet, admin, ok, png, send, support::WAIT, watch_message};

// Insert a private ancillary chunk with a valid CRC before IEND. Both
// payloads remain complete PNGs and differ only in the padding length.
fn sized_png(size: usize) -> Vec<u8> {
    let mut image = png();
    let padding = size - image.len() - 12;
    let end = image.split_off(image.len() - 12);
    image.extend_from_slice(&(padding as u32).to_be_bytes());
    let start = image.len();
    image.extend_from_slice(b"teSt");
    image.resize(image.len() + padding, 0);
    let mut crc = flate2::Crc::new();
    crc.update(&image[start..]);
    image.extend_from_slice(&crc.sum().to_be_bytes());
    image.extend(end);
    assert_eq!(image.len(), size);
    image
}

#[tokio::test]
async fn fragmented_watch_enforces_the_message_limit_without_disrupting_another_feed() {
    let fleet = Fleet::start("watch-fragments").await;
    let cookie = admin(&fleet).await;
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let open = async |name: &str| {
        let account = ok(send(
            &fleet,
            &cookie,
            "POST",
            "/api/account",
            json!({"action":"token","name":name,"host":false,"write":true}),
        )
        .await);
        let token = account["token"].as_str().unwrap();
        let mut publisher = dial
            .open_with_config("/api/v1/watch", token, socket_config())
            .await
            .unwrap();
        let ready = publisher.next().await.unwrap().unwrap();
        let reply: Value = serde_json::from_str(ready.to_text().unwrap()).unwrap();
        let path = format!("/api/watch/{}", reply["id"].as_str().unwrap());
        let mut viewer = fleet.socket(&path, Some(&cookie), None).await.unwrap();
        assert_eq!(
            watch_message(&mut viewer).await,
            Message::text(r#"{"state":"live"}"#)
        );
        (publisher, viewer)
    };
    let (mut publisher, mut viewer) = open("Fragmented").await;
    let (mut sibling, mut other) = open("Independent").await;

    tokio::time::timeout(WAIT, async {
        for size in [FRAME_LIMIT, FRAME_LIMIT + 1] {
            let image = sized_png(size);
            let (first, last) = image.split_at(FRAME_LIMIT / 2);
            let start = Frame::message(first.to_vec(), OpCode::Data(Data::Binary), false);
            publisher.send(Message::Frame(start)).await.unwrap();

            // The second publisher can still make progress mid-message.
            let small = Message::binary(png());
            sibling.send(small.clone()).await.unwrap();
            assert_eq!(watch_message(&mut other).await, small);

            let end = Frame::message(last.to_vec(), OpCode::Data(Data::Continue), true);
            publisher.send(Message::Frame(end)).await.unwrap();
            let received = watch_message(&mut viewer).await;
            if size == FRAME_LIMIT {
                assert!(matches!(received, Message::Binary(bytes) if bytes == image));
            } else {
                assert_eq!(received, Message::text(r#"{"state":"ended"}"#));
            }
        }
        let event = Message::text(r#"{"action":"tap","flow":1,"status":"passed","step":1}"#);
        sibling.send(event.clone()).await.unwrap();
        assert_eq!(watch_message(&mut other).await, event);
    })
    .await
    .expect("fragmented Watch stalled");
}

/// The resident memory of this process, which holds the hub, in KiB.
fn resident_kib() -> u64 {
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps runs");
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .expect("ps gives a number")
}

/// What one viewer that stops reading costs the hub: the other viewer's frame times and the
/// memory, with the largest picture a source may send. A measurement, run by hand on a quiet
/// machine: `cargo test -p tether-hub --test library -- --ignored --nocapture stops_reading`.
/// A limit would be worth a setting if the second line's p99 were more than 50 ms above the
/// first's, or its memory grew by more than four pictures (4 MiB).
#[tokio::test]
#[ignore = "a measurement, not a check"]
async fn what_a_viewer_that_stops_reading_costs_the_others() {
    const FRAMES: usize = 300;
    let fleet = Fleet::start("watch-stalled").await;
    let cookie = admin(&fleet).await;
    let token = ok(send(
        &fleet,
        &cookie,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Source","host":false,"write":true}),
    )
    .await)["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let frame = Message::binary(sized_png(FRAME_LIMIT));
    for stalled in [false, true] {
        let mut publisher = dial
            .open_with_config("/api/v1/watch", &token, socket_config())
            .await
            .unwrap();
        let ready = publisher.next().await.unwrap().unwrap();
        let reply: Value = serde_json::from_str(ready.to_text().unwrap()).unwrap();
        let path = format!("/api/watch/{}", reply["id"].as_str().unwrap());
        let mut viewer = fleet.socket(&path, Some(&cookie), None).await.unwrap();
        watch_message(&mut viewer).await;
        // Connected and never read: its buffers fill, and it stays until the hub lets it go.
        let _silent = match stalled {
            true => Some(fleet.socket(&path, Some(&cookie), None).await.unwrap()),
            false => None,
        };
        let before = resident_kib();
        let mut highest = before;
        let start = std::time::Instant::now();
        let mut released = None;
        let mut times = Vec::with_capacity(FRAMES);
        for number in 0..FRAMES {
            let sent = std::time::Instant::now();
            publisher.send(frame.clone()).await.unwrap();
            while !matches!(watch_message(&mut viewer).await, Message::Binary(_)) {}
            times.push(sent.elapsed());
            if number % 10 == 0 {
                highest = highest.max(resident_kib());
                // These two sockets use both of this member's places. Probe between
                // samples so we can see when the hub frees one without reading the
                // stopped socket and letting its writes go through.
                if stalled && released.is_none() {
                    let mut probe = fleet.socket(&path, Some(&cookie), None).await.unwrap();
                    let message = watch_message(&mut probe).await;
                    let reply: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
                    match reply["state"].as_str() {
                        Some("full") => {}
                        Some("live") => released = Some(start.elapsed()),
                        _ => panic!("the feed ended during measurement"),
                    }
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        times.sort();
        println!(
            "viewer that stops reading: {stalled}; {FRAMES} pictures of {FRAME_LIMIT} bytes; \
             frame time p50 {:?}, p99 {:?}, longest {:?}; sampled peak {highest} KiB; \
             memory grew by {} KiB at most",
            times[FRAMES / 2],
            times[FRAMES * 99 / 100],
            times[FRAMES - 1],
            highest - before
        );
        if stalled {
            println!("first free place (checked every ten pictures): {released:?}");
        }
    }
}
