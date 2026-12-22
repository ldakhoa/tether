use super::super::fake::{CHALLENGE, Fake, Fault, HOST, PRIVATE, certificate, origin, write};
use super::super::provider::{RIGHTS, Record};
use super::*;
use http::Method;
use std::time::Duration;

const PROVIDERS: [&str; 2] = ["cloudflare", "vercel"];

async fn trial(fake: &Fake) -> Result<(String, Value), String> {
    let settings = Settings::default().with_option("https", "10.0.0.7");
    let (dir, file) = (fake.dir(), fake.tool("dns.json"));
    let options = AddressOptions::default();
    run(&dir, &origin(), &file, &settings, &options, &fake.reach).await
}

/// The trial's folder is gone, and so is everything in it.
fn clean(fake: &Fake) -> bool {
    fs::read_dir(&fake.reach.temporary)
        .unwrap()
        .next()
        .is_none()
}

fn leftover() -> Record {
    Record {
        id: "leftover".into(),
        kind: "TXT".into(),
        value: "challenge".into(),
        proxied: false,
        comment: String::new(),
    }
}

/// A hub that already has a selected certificate, a DNS account and an address.
fn used(fake: &Fake) {
    let dir = fake.dir();
    drop(dns::lock(&dir).unwrap());
    let storage = dns::storage(&dir).unwrap();
    write(&storage.join("account.key"), "account", 0o600);
    write(&dir.join("hub.json"), "{}", 0o600);
}

#[tokio::test]
async fn a_trial_runs_the_whole_request_and_leaves_the_state_folder_as_it_was() {
    for kind in PROVIDERS {
        for before in [false, true] {
            let fake = Fake::start(kind).await;
            if before {
                used(&fake);
            }
            // Someone else's challenge is not this trial's.
            fake.provider().add(CHALLENGE, "TXT", "another request");
            let state = fake.snapshot();
            let (text, value) = trial(&fake).await.unwrap();
            assert_eq!(value["trial"], true);
            assert_eq!(value["challengeRemoved"], true);
            assert_eq!(value["realRun"], "issue");
            assert_eq!(value["address"], Value::Null);
            assert!(text.contains("without --staging"));
            assert!(fake.snapshot() == state && clean(&fake));
            assert_eq!(fake.provider().changes(), 0);

            let asked = fs::read_to_string(fake.tool("asked")).unwrap();
            let words: Vec<_> = asked.split_whitespace().collect();
            assert_eq!(
                words[2],
                "https://acme-staging-v02.api.letsencrypt.org/directory"
            );
            assert!(words[9].contains(FOLDER), "its own account folder");
            assert_eq!(words[10], "--no-random-sleep");
        }
    }
}

#[tokio::test]
async fn a_trial_says_what_would_be_published_and_publishes_nothing() {
    let fake = Fake::start("cloudflare").await;
    fake.configure(&[("publishAddress", json!(true))]);
    let (text, value) = trial(&fake).await.unwrap();
    assert_eq!(value["address"]["result"], "created");
    assert!(text.contains("Would create the A record lab.example.test → 10.0.0.7"));
    fake.provider().add(HOST, "A", "10.0.0.9");
    let (_, value) = trial(&fake).await.unwrap();
    assert!(value["address"]["problem"].is_string());
    assert_eq!(fake.provider().changes(), 0);
    assert!(fake.snapshot().is_empty());
}

#[tokio::test]
async fn a_failed_or_untidy_trial_is_reported_and_deleted() {
    for kind in PROVIDERS {
        let fake = Fake::start(kind).await;
        fake.provider().leftover = Some(leftover());
        let problem = trial(&fake).await.unwrap_err();
        assert!(
            problem.contains(CHALLENGE) && problem.contains("still at"),
            "{problem}"
        );
        assert!(clean(&fake));

        fake.provider().records.clear();
        fake.provider().leftover = Some(leftover());
        fs::write(fake.tool("fail-run"), "").unwrap();
        let problem = trial(&fake).await.unwrap_err();
        assert!(problem.contains("issuance failed") && problem.contains("still at"));
        assert!(!problem.contains(PRIVATE));
        fs::remove_file(fake.tool("fail-run")).unwrap();

        // Another name, and a key of another certificate.
        fake.provider().records.clear();
        let (leaf, key) = certificate("other.example.test", "(STAGING) Test Authority");
        write(&fake.tool("leaf.crt"), leaf, 0o600);
        write(&fake.tool("leaf.key"), key, 0o600);
        assert!(trial(&fake).await.unwrap_err().starts_with(CHECK));
        let (leaf, _) = certificate(HOST, "(STAGING) Test Authority");
        write(&fake.tool("leaf.crt"), leaf, 0o600);
        assert!(trial(&fake).await.unwrap_err().starts_with(PAIR));

        fake.fail(Method::GET, Fault::Status(403));
        assert_eq!(trial(&fake).await.unwrap_err(), RIGHTS);
        assert!(clean(&fake) && fake.snapshot().is_empty());
    }
    // A challenge name that leads to another zone cannot be checked here.
    let fake = Fake::start("cloudflare").await;
    fake.provider()
        .add(CHALLENGE, "CNAME", "acme.elsewhere.test");
    let (text, value) = trial(&fake).await.unwrap();
    assert_eq!(value["challengeRemoved"], Value::Null);
    assert!(text.contains("Could not see"));
}

#[tokio::test]
async fn a_trial_that_ends_at_any_point_leaves_nothing_behind() {
    let fake = Fake::start("cloudflare").await;
    used(&fake);
    let state = fake.snapshot();
    for step in ["hang-version", "hang-run"] {
        fs::write(fake.tool(step), "").unwrap();
        let started = async {
            while !fs::read_to_string(fake.tool("started")).is_ok_and(|t| t.ends_with('\n')) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::select! {
            result = trial(&fake) => panic!("{step}: {result:?}"),
            () = started => {}
        }
        fs::remove_file(fake.tool("started")).unwrap();
        fs::remove_file(fake.tool(step)).unwrap();
        assert!(clean(&fake), "{step}");
    }
    fake.fail(Method::GET, Fault::LostAfter);
    fake.kill_when_lost(trial(&fake)).await;
    fake.recover();
    assert!(clean(&fake) && fake.snapshot() == state);
    // After the certificate came, while the challenge is looked up again.
    fake.provider().lose_after_look = true;
    fake.kill_when_lost(trial(&fake)).await;
    fake.provider().lose_after_look = false;
    fake.recover();
    assert!(fake.tool("asked").exists());
    assert!(clean(&fake) && fake.snapshot() == state);
    assert!(trial(&fake).await.is_ok());

    let held = dns::lock(&fake.dir()).unwrap();
    assert!(
        trial(&fake)
            .await
            .unwrap_err()
            .contains("Another DNS request")
    );
    drop(held);
}

#[tokio::test]
async fn a_trial_and_a_real_request_refuse_each_others_authority() {
    let fake = Fake::start("cloudflare").await;
    for directory in [
        "https://acme-v02.api.letsencrypt.org/directory",
        "https://ACME-V02.api.letsencrypt.org./directory",
        "https://dv.acme-v02.api.pki.goog/directory",
    ] {
        fake.configure(&[("directory", json!(directory))]);
        assert!(trial(&fake).await.unwrap_err().contains("production"));
    }
    for directory in [
        "http://localhost:14000/dir",
        "localhost",
        "https://a@b.test/",
        "",
    ] {
        fake.configure(&[("directory", json!(directory))]);
        assert!(
            trial(&fake)
                .await
                .unwrap_err()
                .contains("DNS settings file")
        );
    }
    let test = "https://localhost:14000/dir";
    let file = fake.configure(&[("directory", json!(test))]);
    let real = dns::run(&fake.dir(), origin(), &file, false, true).await;
    assert!(real.err().unwrap().contains("--staging"));
    assert!(!fake.tool("asked").exists() && fake.snapshot().is_empty());
    trial(&fake).await.unwrap();
    assert!(
        fs::read_to_string(fake.tool("asked"))
            .unwrap()
            .contains(test)
    );

    fake.configure(&[("accept_terms", json!(false))]);
    assert!(trial(&fake).await.unwrap_err().contains("terms"));
}

#[test]
fn a_certificate_of_a_trial_is_recognised_by_its_issuer_and_its_folder() {
    let folder = tempfile::tempdir().unwrap();
    let (staging, _) = certificate(HOST, "(STAGING) Test Authority");
    let (real, _) = certificate(HOST, "Test Authority");
    let path = folder.path().join("chain.pem");
    write(&path, staging, 0o600);
    assert!(made(&path));
    write(&path, &real, 0o600);
    assert!(!made(&path));
    let inside = tempfile::Builder::new().prefix(FOLDER).tempdir().unwrap();
    let path = inside.path().join("chain.pem");
    write(&path, &real, 0o600);
    assert!(made(&path));
}
