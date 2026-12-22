//! A person's picture: who sets it, who sees it, and that it goes with the account.

use http::StatusCode;
use serde_json::{Value, json};

use super::{accept, action, cookie, invite, setup};
use crate::support::{Answer, Fleet};

const PICTURE: &str = "/api/v1/profile/picture";
const PICTURES: &str = "/api/v1/people/pictures";

async fn put(fleet: &Fleet, cookie: &str, origin: &str, kind: &str, body: Vec<u8>) -> Answer {
    let headers = [
        ("origin", origin),
        ("cookie", cookie),
        ("content-type", kind),
    ];
    fleet.send("PUT", PICTURE, &headers, body).await
}

async fn remove(fleet: &Fleet, cookie: &str, origin: &str) -> Answer {
    let headers = [("origin", origin), ("cookie", cookie)];
    fleet.send("DELETE", PICTURE, &headers, "").await
}

async fn own(fleet: &Fleet, cookie: &str) -> Value {
    fleet.get("/api/account", cookie).await.json()["profile"].clone()
}

#[tokio::test]
async fn a_person_sets_their_own_picture_and_members_see_it() {
    let mut fleet = Fleet::start("picture").await;
    let origin = fleet.origin();
    let admin = cookie(action(&fleet, "", setup()).await);
    let viewer = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let png = include_bytes!("../../web/fleet-icon.png").to_vec();
    assert_eq!(own(&fleet, &viewer).await["picture"], Value::Null);
    assert_eq!(
        fleet.get(PICTURES, &admin).await.json()["pictures"],
        json!([])
    );

    // The role with the fewest rights sets its own.
    let set = put(&fleet, &viewer, &origin, "image/png", png.clone()).await;
    assert_eq!(set.status, StatusCode::OK, "{}", set.text());
    let path = set.json()["picture"].as_str().unwrap().to_owned();
    let person = own(&fleet, &viewer).await;
    assert_eq!(person["picture"], path.as_str());
    let shown = fleet.get(&path, &admin).await;
    assert_eq!(shown.status, StatusCode::OK);
    for (name, value) in [
        ("content-type", "image/png"),
        ("x-content-type-options", "nosniff"),
        ("cache-control", "private, max-age=86400, immutable"),
    ] {
        assert_eq!(shown.header(name).as_deref(), Some(value), "{name}");
    }
    assert!(shown.body.starts_with(b"\x89PNG\r\n\x1a\n"));
    for path in [path.as_str(), PICTURES] {
        assert_eq!(fleet.get(path, "").await.status, StatusCode::UNAUTHORIZED);
    }
    let list = fleet.get(PICTURES, &admin).await.json();
    assert_eq!(list["pictures"].as_array().unwrap().len(), 1);
    assert_eq!(list["pictures"][0]["id"], person["id"]);
    assert_eq!(list["pictures"][0]["picture"], path.as_str());

    // Nobody sets another person's, not even an administrator: theirs is a second one.
    let set = put(&fleet, &admin, &origin, "image/png", png.clone()).await;
    let admins = set.json()["picture"].as_str().unwrap().to_owned();
    assert_ne!(admins, path);
    assert_eq!(own(&fleet, &viewer).await["picture"], path.as_str());
    let raw = json!({"action":"set_picture", "png":"unverified", "version":"custom"});
    let refused = action(&fleet, &viewer, raw).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);

    // What is refused leaves the picture as it was.
    let elsewhere = "https://another.example.com";
    for (status, answer) in [
        (
            403,
            put(&fleet, &viewer, elsewhere, "image/png", png.clone()).await,
        ),
        (403, remove(&fleet, &viewer, elsewhere).await),
        (
            401,
            put(&fleet, "", &origin, "image/png", png.clone()).await,
        ),
        (401, remove(&fleet, "", &origin).await),
        (
            400,
            put(
                &fleet,
                &viewer,
                &origin,
                "image/svg+xml",
                b"<svg/>".to_vec(),
            )
            .await,
        ),
        (
            400,
            put(&fleet, &viewer, &origin, "image/jpeg", png.clone()).await,
        ),
        (
            400,
            put(&fleet, &viewer, &origin, "image/png", png[..30].to_vec()).await,
        ),
        (
            400,
            put(&fleet, &viewer, &origin, "image/png", Vec::new()).await,
        ),
        (
            413,
            put(
                &fleet,
                &viewer,
                &origin,
                "image/png",
                vec![0; 2 * 1024 * 1024 + 1],
            )
            .await,
        ),
    ] {
        assert_eq!(answer.status.as_u16(), status, "{}", answer.text());
    }
    assert_eq!(own(&fleet, &viewer).await["picture"], path.as_str());

    // It is kept over a restart. Another picture has another address, and the old one is gone.
    fleet.restart().await;
    assert_eq!(fleet.get(&path, &admin).await.status, StatusCode::OK);
    let set = put(&fleet, &viewer, &origin, "image/png", png).await;
    let next = set.json()["picture"].as_str().unwrap().to_owned();
    assert_ne!(next, path);
    assert_eq!(fleet.get(&path, &admin).await.status, StatusCode::NOT_FOUND);

    let gone = remove(&fleet, &admin, &origin).await;
    assert_eq!(gone.json(), json!({"picture": null}), "{}", gone.text());
    assert_eq!(
        fleet.get(&admins, &viewer).await.status,
        StatusCode::NOT_FOUND
    );

    // An account that is removed takes its picture along.
    let removed = action(&fleet, &admin, json!({"action":"remove","id":person["id"]})).await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.text());
    assert_eq!(fleet.get(&next, &admin).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        fleet.get(PICTURES, &admin).await.json()["pictures"],
        json!([])
    );
    let stored = std::fs::read_to_string(fleet.state_dir.join("hub.json")).unwrap();
    assert!(!stored.contains("\"png\""));
    fleet.stop().await;
}
