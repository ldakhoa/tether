use super::*;

#[test]
fn reach_handles_legacy_hosts_but_never_forwards_untrusted_failures_or_bad_points() {
    let done = |rows: Value| Reply::Done {
        text: json!({"results":rows}).to_string(),
    };
    assert_eq!(
        reach_results(
            Reply::Failed {
                message: "Unsupported device operation or arguments.".into()
            },
            1
        )
        .unwrap(),
        None
    );
    assert_eq!(reach_results(done(json!([])), 1).unwrap(), None);
    assert_eq!(
        reach_results(done(json!([{"state":"offscreen"}])), 1).unwrap(),
        Some(vec![Outcome::Offscreen])
    );
    for reply in [
        Reply::Failed {
            message: "private".into(),
        },
        done(json!([{"state":"reachable"}])),
        done(
            json!([{"state":"reachable","frame":{"x":1,"y":2,"width":5,"height":8},"atCentre":false,"point":[6,2]}]),
        ),
        done(json!([{"state":"unknown","reason":"x".repeat(513)}])),
        done(json!([{"state":"unrecognized"}])),
        jpeg(12),
    ] {
        assert_eq!(reach_results(reply, 1).unwrap_err(), INVALID);
    }
}

fn jpeg(size: usize) -> Reply {
    let mut bytes = vec![0; size];
    bytes[..3].copy_from_slice(b"\xff\xd8\xff");
    bytes[size - 2..].copy_from_slice(b"\xff\xd9");
    Reply::Image {
        mime: "image/jpeg".into(),
        data: STANDARD.encode(bytes),
    }
}

#[test]
fn rejects_inconsistent_images_and_does_not_return_host_failure_text() {
    let screen = Read::Screen("png");
    for reply in [
        jpeg(12),
        Reply::Image {
            mime: "image/png".into(),
            data: "not base64".into(),
        },
        Reply::Image {
            mime: "image/png".into(),
            data: STANDARD.encode(b"\x89PNG\r\n\x1a\n"),
        },
        Reply::Image {
            mime: "text/html".into(),
            data: STANDARD.encode(b"<p>private</p>"),
        },
        Reply::Done {
            text: "private".into(),
        },
        Reply::Released,
    ] {
        assert_eq!(screen.payload(reply).unwrap_err(), INVALID);
    }
    let (status, code, detail) = screen
        .payload(Reply::Failed {
            message: "private".into(),
        })
        .unwrap_err();
    assert_eq!((status, code), (StatusCode::BAD_GATEWAY, Code::BadGateway));
    assert!(!detail.contains("private"));
}

#[test]
fn screenshot_limit_applies_after_base64_decoding_including_padding() {
    let read = Read::Screen("jpeg");
    let limit = 8 * MIB;
    assert_eq!(read.payload(jpeg(limit)).unwrap().1.len(), limit);
    for size in [limit + 1, limit + 2] {
        assert_eq!(read.payload(jpeg(size)).unwrap_err(), INVALID);
    }
}

#[test]
fn tree_requires_valid_screen_and_elements_and_honors_its_byte_limit() {
    let tree = |text: String| Read::Tree.payload(Reply::Done { text });
    for value in [
        json!(null),
        json!([]),
        json!({"elements":[]}),
        json!({"screen":{"width":-1,"height":800},"elements":[]}),
        json!({"screen":{"width":300,"height":0},"elements":[]}),
        json!({"screen":{"width":300,"height":800},"elements":["invalid"]}),
    ] {
        assert_eq!(tree(value.to_string()).unwrap_err(), INVALID);
    }
    assert_eq!(tree("{".into()).unwrap_err(), INVALID);
    assert_eq!(Read::Tree.payload(jpeg(12)).unwrap_err(), INVALID);
    let valid = r#"{"screen":{"width":300,"height":800},"elements":[]}"#;
    let exact = valid.to_owned() + &" ".repeat(2 * MIB - valid.len());
    assert_eq!(tree(exact.clone()).unwrap().1.len(), 2 * MIB);
    assert_eq!(tree(exact + " ").unwrap_err(), INVALID);
}
