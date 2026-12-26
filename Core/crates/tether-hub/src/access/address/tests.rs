use super::super::fake::{Fake, Fault, HOST, PRIVATE, ZONE, origin};
use super::super::provider::{LIMITED, RIGHTS, UNREACHABLE, UNREADABLE, ZONE as NO_ZONE};
use super::super::{Operation, run_with};
use super::*;
use http::Method;
use std::time::Duration;

const PROVIDERS: [&str; 2] = ["cloudflare", "vercel"];

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

async fn put(fake: &Fake, address: &str) -> Result<Outcome, &'static str> {
    let (dir, dns) = (fake.dir(), fake.dns());
    publish(&dir, &origin(), &dns, &fake.reach, ip(address), false).await
}

async fn take_away(fake: &Fake) -> Result<Outcome, &'static str> {
    remove(&fake.dir(), &origin(), &fake.dns(), &fake.reach, false).await
}

fn values(fake: &Fake) -> Vec<String> {
    let rows = fake.provider().at(HOST);
    rows.into_iter().map(|row| row.value).collect()
}

#[test]
fn only_an_address_that_other_machines_can_use_is_chosen() {
    let choose = |https: Option<&str>, address: Option<&str>, shared, public| {
        let mut settings = Settings::default();
        if let Some(https) = https {
            settings.set_option("https", https.into());
        }
        let options = AddressOptions {
            address: address.map(str::to_owned),
            shared,
            public,
        };
        super::choose(&settings, &options)
    };
    let given = |address| choose(None, Some(address), false, false);
    for address in ["10.0.0.7", "172.16.4.1", "192.168.1.20", "fd12::1"] {
        assert_eq!(given(address), Ok(ip(address)));
        assert_eq!(choose(Some(address), None, false, false), Ok(ip(address)));
    }
    for address in [
        "127.0.0.1",
        "::1",
        "0.0.0.0",
        "::",
        "169.254.3.4",
        "fe80::1",
        "224.0.0.1",
        "192.0.2.4",
        "255.255.255.255",
        "::ffff:192.168.1.20",
        "2001:db8::1",
        "lab.example.test",
        "",
    ] {
        assert_eq!(
            choose(None, Some(address), true, true),
            Err(NEVER),
            "{address}"
        );
    }
    assert_eq!(given("100.100.1.2"), Err(SHARED));
    assert_eq!(choose(None, Some("100.100.1.2"), false, true), Err(SHARED));
    assert!(choose(None, Some("100.100.1.2"), true, false).is_ok());
    assert_eq!(given("8.8.4.4"), Err(PUBLIC));
    assert_eq!(choose(None, Some("8.8.4.4"), true, false), Err(PUBLIC));
    assert!(choose(None, Some("8.8.4.4"), false, true).is_ok());

    assert_eq!(choose(None, None, true, true), Err(NONE));
    assert_eq!(choose(Some("127.0.0.1"), None, false, false), Err(NONE));
    // Behind something else on this machine, the given address is the one people reach.
    let behind = choose(Some("127.0.0.1"), Some("10.0.0.7"), false, false);
    assert_eq!(behind, Ok(ip("10.0.0.7")));
    let two = choose(Some("10.0.0.8"), Some("10.0.0.7"), false, false);
    assert_eq!(two, Err(DIFFERENT));
}

#[tokio::test]
async fn creates_changes_and_removes_only_its_own_record() {
    for kind in PROVIDERS {
        let fake = Fake::start(kind).await;
        // Other names and types in the zone, over several pages, are nobody's business here.
        for name in ["example.test", "other.example.test", "a.lab.example.test"] {
            fake.provider().add(name, "A", "192.168.9.9");
        }
        fake.provider().add(HOST, "TXT", "note");
        let (dir, dns) = (fake.dir(), fake.dns());
        let dry = publish(&dir, &origin(), &dns, &fake.reach, ip("10.0.0.7"), true).await;
        assert_eq!(dry, Ok(Outcome::Created));
        assert_eq!(fake.provider().changes(), 0);
        assert!(fake.snapshot().is_empty());

        assert_eq!(put(&fake, "10.0.0.7").await, Ok(Outcome::Created));
        let row = fake.provider().at(HOST).pop().unwrap();
        assert_eq!((row.kind.as_str(), row.value.as_str()), ("A", "10.0.0.7"));
        assert!(!row.proxied);
        assert!((60..=300).contains(&fake.provider().ttl[&row.id]));
        assert_eq!(put(&fake, "10.0.0.7").await, Ok(Outcome::Unchanged));
        assert_eq!(fake.provider().changes(), 1);

        assert_eq!(put(&fake, "10.0.0.8").await, Ok(Outcome::Changed));
        let changed = fake.provider().at(HOST).pop().unwrap();
        assert_eq!((changed.id, changed.value.as_str()), (row.id, "10.0.0.8"));
        assert_eq!(put(&fake, "fd12::1").await, Err(FAMILY));
        assert_eq!(view(&fake.dir()).unwrap()["published"], "10.0.0.8");

        assert_eq!(take_away(&fake).await, Ok(Outcome::Removed));
        assert_eq!(values(&fake), ["note"]);
        assert_eq!(fake.provider().records.len(), 4);
        assert!(view(&fake.dir()).is_none());
        assert_eq!(take_away(&fake).await, Ok(Outcome::Nothing));
        assert_eq!(put(&fake, "fd12::1").await, Ok(Outcome::Created));
        assert_eq!(fake.provider().at(HOST).pop().unwrap().kind, "AAAA");
    }
}

#[tokio::test]
async fn a_record_of_someone_else_is_never_changed_or_adopted() {
    for kind in PROVIDERS {
        for (rows, wanted) in [
            (&[("A", "10.0.0.7")][..], Ok(Outcome::Present)),
            (&[("A", "10.0.0.9")][..], Err(OTHER)),
            (&[("AAAA", "fd12::1")][..], Err(OTHER)),
            (&[("CNAME", "other.example.test")][..], Err(ALIAS)),
            (&[("NS", "ns.example.test")][..], Err(ALIAS)),
            (&[("A", "10.0.0.7"), ("A", "10.0.0.9")][..], Err(SEVERAL)),
        ] {
            let fake = Fake::start(kind).await;
            for (kind, value) in rows {
                fake.provider().add(HOST, kind, value);
            }
            assert_eq!(put(&fake, "10.0.0.7").await, wanted, "{kind} {rows:?}");
            assert_eq!(take_away(&fake).await, Ok(Outcome::Nothing));
            assert_eq!(fake.provider().changes(), 0);
        }
    }
    let fake = Fake::start("cloudflare").await;
    fake.provider().add(HOST, "A", "10.0.0.7");
    fake.provider().records[0].1.proxied = true;
    assert_eq!(put(&fake, "10.0.0.7").await, Err(PROXIED));
}

#[tokio::test]
async fn its_own_record_is_left_alone_once_somebody_changed_it() {
    for kind in PROVIDERS {
        let fake = Fake::start(kind).await;
        put(&fake, "10.0.0.7").await.unwrap();
        fake.provider().records[0].1.value = "10.0.0.50".into();
        // Also when the changed value is the one the hub wants next.
        for address in ["10.0.0.7", "10.0.0.8", "10.0.0.50"] {
            assert_eq!(put(&fake, address).await, Err(EDITED));
        }
        assert_eq!(take_away(&fake).await, Err(EDITED));
        assert_eq!(values(&fake), ["10.0.0.50"]);
        assert_eq!(fake.provider().changes(), 1);

        // The operator deleted it there: nothing is left to protect.
        fake.provider().records.clear();
        assert_eq!(put(&fake, "10.0.0.8").await, Ok(Outcome::Created));
        fake.provider().records.clear();
        assert_eq!(take_away(&fake).await, Ok(Outcome::Nothing));
        assert!(view(&fake.dir()).is_none());
    }
    let fake = Fake::start("cloudflare").await;
    put(&fake, "10.0.0.7").await.unwrap();
    fake.provider().records[0].1.proxied = true;
    assert_eq!(put(&fake, "10.0.0.7").await, Err(EDITED));
}

#[tokio::test]
async fn two_hubs_with_one_name_do_not_take_each_others_record() {
    for kind in PROVIDERS {
        let fake = Fake::start(kind).await;
        put(&fake, "10.0.0.7").await.unwrap();
        let second = tempfile::tempdir().unwrap();
        let (dir, dns, wanted) = (second.path(), fake.dns(), ip("10.0.0.8"));
        let other = publish(dir, &origin(), &dns, &fake.reach, wanted, false).await;
        assert_eq!(other, Err(OTHER));
        let other = remove(dir, &origin(), &dns, &fake.reach, false).await;
        assert_eq!(other, Ok(Outcome::Nothing));
        assert_eq!(values(&fake), ["10.0.0.7"]);

        // Both created one at the same moment: the hub says so and can still take back its own.
        let fake = Fake::start(kind).await;
        let rival = Record {
            id: "rival".into(),
            kind: "A".into(),
            value: "10.0.0.8".into(),
            proxied: false,
            comment: "Tether Fleet hub address of another hub".into(),
        };
        fake.provider().rival = Some(rival.clone());
        assert_eq!(put(&fake, "10.0.0.7").await, Err(BESIDE));
        assert_eq!(put(&fake, "10.0.0.7").await, Err(SEVERAL));
        assert_eq!(take_away(&fake).await, Ok(Outcome::Removed));
        assert_eq!(fake.provider().at(HOST), [rival]);
    }
}

#[tokio::test]
async fn a_run_that_ends_at_any_point_leaves_one_record_the_next_run_knows() {
    for kind in PROVIDERS {
        for fault in [Fault::LostBefore, Fault::LostAfter] {
            // While it only reads, nothing exists yet.
            let fake = Fake::start(kind).await;
            fake.fail(Method::GET, fault.clone());
            fake.kill_when_lost(put(&fake, "10.0.0.7")).await;
            assert!(fake.snapshot().is_empty());

            fake.fail(Method::POST, fault.clone());
            fake.kill_when_lost(put(&fake, "10.0.0.7")).await;
            fake.recover();
            assert!(put(&fake, "10.0.0.7").await.is_ok());
            assert_eq!(values(&fake), ["10.0.0.7"]);

            // The address may change again before the next run, and that one may end early too.
            fake.fail(Method::PATCH, fault.clone());
            fake.kill_when_lost(put(&fake, "10.0.0.8")).await;
            fake.fail(Method::PATCH, Fault::LostBefore);
            fake.kill_when_lost(put(&fake, "10.0.0.9")).await;
            fake.recover();
            assert_eq!(put(&fake, "10.0.0.9").await, Ok(Outcome::Changed));
            assert_eq!(values(&fake), ["10.0.0.9"]);

            fake.fail(Method::DELETE, fault.clone());
            fake.kill_when_lost(take_away(&fake)).await;
            fake.recover();
            assert!(take_away(&fake).await.is_ok());
            assert!(fake.provider().records.is_empty());
            assert!(view(&fake.dir()).is_none());

            // Between a create and the next run the address changed.
            fake.fail(Method::POST, fault.clone());
            fake.kill_when_lost(put(&fake, "10.0.0.7")).await;
            fake.recover();
            assert!(put(&fake, "10.0.0.8").await.is_ok());
            assert_eq!(values(&fake), ["10.0.0.8"]);
        }
    }
}

#[tokio::test]
async fn a_change_whose_answer_got_lost_is_looked_up_and_never_made_twice() {
    for kind in PROVIDERS {
        let mut fake = Fake::start(kind).await;
        fake.reach.limit = Duration::from_millis(500);
        fake.fail(Method::POST, Fault::LostAfter);
        assert_eq!(put(&fake, "10.0.0.7").await, Ok(Outcome::Created));
        fake.fail(Method::PATCH, Fault::Garbled);
        assert_eq!(put(&fake, "10.0.0.8").await, Ok(Outcome::Changed));
        fake.fail(Method::DELETE, Fault::LostAfter);
        assert_eq!(take_away(&fake).await, Ok(Outcome::Removed));

        fake.fail(Method::POST, Fault::LostBefore);
        assert_eq!(put(&fake, "10.0.0.7").await, Err(UNREACHABLE));
        assert!(fake.provider().records.is_empty());
        fake.recover();
        assert_eq!(put(&fake, "10.0.0.7").await, Ok(Outcome::Created));
        fake.fail(Method::DELETE, Fault::Status(500));
        assert_eq!(take_away(&fake).await, Err(UNREACHABLE));
        assert_eq!(values(&fake), ["10.0.0.7"]);

        // A provider that drops the comment: no second record, and no claim on this one.
        let fake = Fake::start(kind).await;
        fake.provider().drops_comments = true;
        fake.fail(Method::POST, Fault::LostAfter);
        fake.kill_when_lost(put(&fake, "10.0.0.7")).await;
        fake.recover();
        assert_eq!(put(&fake, "10.0.0.7").await, Ok(Outcome::Present));
        assert_eq!(put(&fake, "10.0.0.8").await, Err(OTHER));
        assert_eq!(values(&fake), ["10.0.0.7"]);
    }
}

#[tokio::test]
async fn refusals_of_the_provider_become_fixed_sentences() {
    for kind in PROVIDERS {
        for (fault, sentence) in [
            (Fault::Status(401), RIGHTS),
            (Fault::Status(403), RIGHTS),
            (Fault::Status(429), LIMITED),
            (Fault::Status(503), UNREACHABLE),
            (Fault::Garbled, UNREADABLE),
        ] {
            let fake = Fake::start(kind).await;
            fake.fail(Method::GET, fault.clone());
            assert_eq!(put(&fake, "10.0.0.7").await, Err(sentence), "{kind}");
            assert!(!sentence.contains(PRIVATE));
            assert!(fake.snapshot().is_empty());
            // A token that may read and not write.
            if fault != Fault::Garbled {
                fake.fail(Method::POST, fault);
                assert_eq!(put(&fake, "10.0.0.7").await, Err(sentence));
                assert!(fake.provider().records.is_empty());
            }
        }
        let fake = Fake::start(kind).await;
        fake.provider().zones = vec!["elsewhere.test".into()];
        assert_eq!(put(&fake, "10.0.0.7").await, Err(NO_ZONE));
        // The closest zone wins over its parent.
        fake.provider().zones = vec![ZONE.into(), HOST.into()];
        let client = fake.dns().client(&fake.reach).unwrap();
        assert!(client.zone(HOST).await.unwrap().is_apex(HOST));
    }
}

#[tokio::test]
async fn another_name_or_provider_needs_the_old_record_removed_first() {
    let mut fake = Fake::start("cloudflare").await;
    put(&fake, "10.0.0.7").await.unwrap();
    let other = Origin::parse("https://new.example.test").unwrap();
    let (dir, dns) = (fake.dir(), fake.dns());
    let moved = publish(&dir, &other, &dns, &fake.reach, ip("10.0.0.7"), false);
    assert_eq!(moved.await, Err(ELSEWHERE));
    let moved = remove(&dir, &other, &dns, &fake.reach, false);
    assert_eq!(moved.await, Err(ELSEWHERE));
    fake.kind = "vercel";
    std::fs::remove_file(fake.tool("dns.json")).unwrap();
    fake.configure(&[]);
    assert_eq!(put(&fake, "10.0.0.7").await, Err(ELSEWHERE));

    std::fs::write(dir.join(FILE), "{}").unwrap();
    assert_eq!(put(&fake, "10.0.0.7").await, Err(STATE));
    assert_eq!(view(&dir).unwrap()["problem"], STATE);
    assert_eq!(values(&fake), ["10.0.0.7"]);
}

#[tokio::test]
async fn nothing_is_sent_before_the_intent_is_saved() {
    let fake = Fake::start("cloudflare").await;
    let full = crate::store::fail_writes(libc::ENOSPC);
    let result = put(&fake, "10.0.0.7").await;
    drop(full);
    assert_eq!(result, Err(STATE));
    assert_eq!(fake.provider().changes(), 0);
}

#[tokio::test]
async fn the_command_asks_first_and_keeps_the_last_problem_for_status() {
    let fake = Fake::start("cloudflare").await;
    let settings = Settings::for_folder(fake.dir())
        .with_option("public-origin", "https://lab.example.test:8443")
        .with_option("https", "10.0.0.7");
    let file = fake.tool("dns.json");
    let run = async |words: &[&str]| {
        let mut all = vec!["publish-address", "--config", file.to_str().unwrap()];
        all.extend(words);
        let operation = Operation::parse(&all).unwrap();
        let mut out = Vec::new();
        let result = run_with(&operation, &settings, true, &mut out, &fake.reach).await;
        let out = String::from_utf8(out).unwrap();
        for private in [PRIVATE, "sample-", fake.dir().to_str().unwrap()] {
            assert!(!out.contains(private) && !format!("{result:?}").contains(private));
        }
        result.map(|()| serde_json::from_str::<Value>(&out).unwrap())
    };
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() {
        let refused = run(&[]).await.unwrap_err();
        assert!(refused.contains("public DNS") && refused.contains("--yes"));
    }
    let dry = run(&["--dry-run"]).await.unwrap();
    assert_eq!(
        (&dry["result"], &dry["dryRun"]),
        (&json!("created"), &json!(true))
    );
    assert!(fake.snapshot().is_empty());
    assert_eq!(fake.provider().changes(), 0);

    fake.fail(Method::POST, Fault::Status(403));
    assert_eq!(run(&["--yes"]).await.unwrap_err(), RIGHTS);
    assert_eq!(view(&fake.dir()).unwrap()["problem"], RIGHTS);
    fake.recover();
    let done = run(&["--yes"]).await.unwrap();
    assert_eq!(
        (&done["result"], &done["address"]),
        (&json!("created"), &json!("10.0.0.7"))
    );
    let shown = view(&fake.dir()).unwrap();
    assert_eq!(
        (&shown["published"], &shown["problem"]),
        (&json!("10.0.0.7"), &Value::Null)
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(fake.dir().join(FILE))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(run(&["--remove"]).await.unwrap()["result"], "removed");
    assert!(fake.provider().records.is_empty());
}
