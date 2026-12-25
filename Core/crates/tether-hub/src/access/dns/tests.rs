use super::*;
use crate::access::fake::{Fake, Fault, certificate, write_program};
use crate::access::{self, DAY, MANIFEST};
use crate::fleet::now;
use rcgen::{CertificateParams, KeyPair, date_time_ymd};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

const HOST: &str = "lab.example.test";
fn origin() -> Origin {
    Origin::parse("https://lab.example.test:8443").unwrap()
}
fn write(dir: &Path, name: &str, bytes: impl AsRef<[u8]>, mode: u32) -> PathBuf {
    let file = dir.join(name);
    fs::write(&file, bytes).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
    file
}

fn fixture(dir: &Path, provider: &str, accept: bool) -> PathBuf {
    let command = dir.join("fixture.sh");
    write_program(
        &command,
        r#"#!/bin/sh
set -eu
root=$(dirname "$0")
if [ "$1" = "--version" ]; then
    test -z "${CF_DNS_API_TOKEN_FILE:-}${VERCEL_API_TOKEN_FILE:-}${LEGO_EMAIL:-}"
    echo 'lego version 5.10.3 test'
    exit 0
fi
test "$#" = 10 || test "$#:${11}" = '11:--no-random-sleep'
test "$1 $2 $3 $4 $6 $7 $8 $9" = 'run --server letsencrypt --dns --domains lab.example.test --accept-tos --path'
test "${10}" = "$root/acme"
test "$LEGO_EMAIL" = 'team@example.test'
test -z "${CF_DNS_API_TOKEN:-}${VERCEL_API_TOKEN:-}${LEGO_SERVER:-}"
case "$5" in
    cloudflare)
        test "$CF_DNS_API_TOKEN_FILE" = "$root/token"
        test "$CF_ZONE_API_TOKEN_FILE" = "$root/zone"
        test -z "${VERCEL_API_TOKEN_FILE:-}"
        ;;
    vercel)
        test "$VERCEL_API_TOKEN_FILE" = "$root/token"
        test "$VERCEL_TEAM_ID" = 'team_fixture'
        test -z "${CF_DNS_API_TOKEN_FILE:-}"
        ;;
    *) exit 2 ;;
esac
echo "$5${11:+ attended}" >> "$root/attempts"
echo 'private diagnostic fixture' >&2
exit 1
"#,
        0o700,
    );
    let token = write(dir, "token", "sample-token", 0o600);
    let mut row = json!({"lego":command,"email":"team@example.test","provider":provider,"token_file":token,"accept_terms":accept});
    if provider == "cloudflare" {
        row["zone_token_file"] = json!(write(dir, "zone", "sample-zone", 0o600));
    } else {
        row["team_id"] = json!("team_fixture");
    }
    write(
        dir,
        "settings.json",
        serde_json::to_vec(&row).unwrap(),
        0o600,
    )
}

/// One request, once the lock of the one before is free. A child process that another test starts
/// has a copy of every open file for a moment, and with it the lock.
async fn settled(dir: &Path, config: &Path, attended: bool) -> Result<(), String> {
    for _ in 0..100 {
        match run(dir, origin(), config, false, attended).await {
            Err(error) if error == BUSY => {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            result => return result.map(|_| ()),
        }
    }
    Err(BUSY.into())
}

#[tokio::test]
async fn config_checks_are_offline_and_issuer_failures_do_not_publish_or_retry() {
    for provider in ["cloudflare", "vercel"] {
        let root = tempfile::tempdir().unwrap();
        // Match the canonical state path used by the public command.
        // On macOS the temporary directory can be reached through /var.
        let dir = &root.path().canonicalize().unwrap();
        let config = fixture(dir, provider, false);
        assert_eq!(check(dir, &origin(), &config).await.unwrap(), provider);
        assert!(matches!(run(dir,origin(),&config,false,false).await,Err(e) if e==TERMS));
        assert!(!dir.join("attempts").exists());
        let config = fixture(dir, provider, true);
        let held = lock(dir).unwrap();
        assert!(matches!(run(dir,origin(),&config,false,false).await,Err(e) if e==BUSY));
        drop(held);
        assert!(run(dir, origin(), &config, true, false).await.is_err());
        assert!(!dir.join("attempts").exists());
        let result = settled(dir, &config, false).await;
        assert!(
            matches!(result,Err(e) if e.starts_with("DNS issuance failed.") && !e.contains("diagnostic"))
        );
        assert_eq!(
            fs::read_to_string(dir.join("attempts")).unwrap().trim(),
            provider
        );
        // Someone at a terminal does not wait out the client's random delay.
        let result = settled(dir, &config, true).await;
        assert_eq!(
            fs::read_to_string(dir.join("attempts")).unwrap(),
            format!("{provider}\n{provider} attended\n"),
            "{result:?}"
        );
        assert!(!dir.join(MANIFEST).exists());
        fs::set_permissions(dir.join("token"), fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(check(dir, &origin(), &config).await.unwrap_err(), PROVIDER);
    }
}

#[tokio::test]
async fn rejects_ambiguous_profiles_inline_secrets_and_non_dns_origins() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let config = fixture(dir, "cloudflare", true);
    for address in [
        "https://127.0.0.1",
        "https://[::1]",
        "https://localhost",
        "http://lab.example.test",
    ] {
        let input = Origin::parse(address).unwrap();
        assert_eq!(check(dir, &input, &config).await.unwrap_err(), DIRECT);
    }
    let original: serde_json::Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    for (field, value) in [
        ("provider", "unknown"),
        ("token", "sample-token"),
        ("team_id", "team_wrong"),
        ("email", "invalid"),
    ] {
        let mut changed = original.clone();
        changed[field] = json!(value);
        fs::write(&config, serde_json::to_vec(&changed).unwrap()).unwrap();
        assert_eq!(check(dir, &origin(), &config).await.unwrap_err(), CONFIG);
    }
    let config = fixture(dir, "vercel", true);
    write_program(
        &dir.join("fixture.sh"),
        "#!/bin/sh\necho 'lego version 4.0.0'\n",
        0o700,
    );
    assert_eq!(check(dir, &origin(), &config).await.unwrap_err(), CLIENT);
    assert!(!dir.join("attempts").exists());
}

/// Writes a certificate where lego 5 keeps the latest one for the host. Returns
/// the authority file that trusts it.
fn issue(storage: &Path, name: &str) -> PathBuf {
    issue_until(storage, name, 3000)
}

fn issue_until(storage: &Path, name: &str, year: i32) -> PathBuf {
    let latest = storage.join("certificates");
    fs::create_dir_all(&latest).unwrap();
    let mut params = CertificateParams::new(vec![HOST.to_owned()]).unwrap();
    params.not_after = date_time_ymd(year, 1, 1);
    let key = KeyPair::generate().unwrap();
    let cert = params.self_signed(&key).unwrap().pem();
    write(&latest, &format!("{HOST}.crt"), &cert, 0o600);
    write(&latest, &format!("{HOST}.key"), key.serialize_pem(), 0o600);
    write(storage, name, &cert, 0o600)
}

/// A hub on its second DNS certificate. The first one is available for rollback.
struct Hub {
    _root: tempfile::TempDir,
    dir: PathBuf,
    folder: PathBuf,
    config: PathBuf,
    source: Source,
    first: Version,
    second: Version,
}

impl Hub {
    fn renewed() -> Self {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().canonicalize().unwrap();
        let folder = storage(&dir).unwrap();
        let config = fixture(&dir, "cloudflare", true);
        let source = Dns::read(&config, &origin()).unwrap().source();
        let trust = issue(&folder, "first.pem");
        let one = install(&dir, origin(), &folder, source.clone(), None, Some(&trust)).unwrap();
        let first = one.current.clone();
        let trust = issue(&folder, "second.pem");
        let two = install(
            &dir,
            origin(),
            &folder,
            source.clone(),
            Some(one),
            Some(&trust),
        )
        .unwrap();
        assert!(two.previous.as_ref() == Some(&first));
        Self {
            _root: root,
            dir,
            folder,
            config,
            source,
            first,
            second: two.current,
        }
    }

    fn selection(&self) -> Manifest {
        load(&self.dir).unwrap().unwrap()
    }

    /// The selection a renewal records before it asks the client.
    fn start(&self) -> Option<Manifest> {
        prior(&self.dir, &origin(), &self.source, true).unwrap()
    }

    /// Selects what the client left behind, as a renewal does when it returns.
    fn finish(&self, started: Option<Manifest>, trust: &Path) -> Result<Manifest, String> {
        install(
            &self.dir,
            origin(),
            &self.folder,
            self.source.clone(),
            started,
            Some(trust),
        )
    }

    async fn scheduled(&self) -> Result<Manifest, String> {
        run(&self.dir, origin(), &self.config, true, false).await
    }

    fn rollback(&self) -> Manifest {
        access::rollback(&self.dir, &Default::default()).unwrap()
    }

    fn asked_client(&self) -> bool {
        self.dir.join("attempts").exists()
    }

    fn generations(&self) -> usize {
        fs::read_dir(&self.folder)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(GENERATION))
            .count()
    }
}

#[test]
fn renewals_keep_separate_generations_and_only_the_keys_still_in_use() {
    let hub = Hub::renewed();
    let saved = hub.selection();
    let unchanged = hub.finish(hub.start(), &hub.folder.join("second.pem"));
    assert!(unchanged.unwrap() == saved);
    assert!(prior(&hub.dir, &origin(), &hub.source, false).is_err());
    let other = Dns::read(&fixture(&hub.dir, "vercel", true), &origin())
        .unwrap()
        .source();
    assert!(prior(&hub.dir, &origin(), &other, true).is_err());

    // A result that fails its checks changes nothing.
    let third = issue(&hub.folder, "third.pem");
    let untrusted = hub.finish(hub.start(), &hub.folder.join("second.pem"));
    assert!(untrusted.is_err());
    assert!(hub.selection() == saved);
    assert!(hub.second.recheck(&origin()).is_ok());
    assert_eq!(hub.generations(), 2);

    let renewed = hub.finish(hub.start(), &third).unwrap();
    assert!(renewed.previous.as_ref() == Some(&hub.second));
    assert!(!hub.first.key.exists());
    assert!(hub.second.recheck(&origin()).is_ok());
    assert!(renewed.current.recheck(&origin()).is_ok());
    assert_eq!(hub.generations(), 2);

    issue_until(&hub.folder, "older.pem", 2900);
    let older = hub.finish(hub.start(), &hub.folder.join("older.pem"));
    assert!(matches!(older, Err(e) if e.contains("older certificate")));
    assert!(hub.selection() == renewed);
}

#[test]
fn a_pair_that_does_not_match_names_the_folder_to_move_aside() {
    let hub = Hub::renewed();
    let saved = hub.selection();
    // A client stopped between its two writes still has the key of the last renewal.
    let latest = hub.folder.join("certificates");
    let key = fs::read(latest.join(format!("{HOST}.key"))).unwrap();
    let third = issue(&hub.folder, "third.pem");
    write(&latest, &format!("{HOST}.key"), key, 0o600);
    let mixed = hub.finish(hub.start(), &third).err().unwrap();
    assert!(mixed.contains("acme/certificates"), "{mixed}");
    assert!(hub.selection() == saved);
    assert_eq!(hub.generations(), 2);
}

#[test]
fn a_running_renewal_loses_to_every_choice_an_operator_makes() {
    // Two rollbacks end on the certificate that the renewal started from.
    let hub = Hub::renewed();
    let started = hub.start();
    hub.rollback();
    let chosen = hub.rollback();
    assert!(chosen.current == hub.second);
    let late = issue(&hub.folder, "late.pem");
    assert!(matches!(hub.finish(started, &late), Err(e) if e == RACE));
    assert!(hub.selection() == chosen);

    // Also when the client had nothing new to return.
    let hub = Hub::renewed();
    let started = hub.start();
    let restored = hub.rollback();
    let same = hub.finish(started, &hub.folder.join("second.pem"));
    assert!(matches!(same, Err(e) if e == RACE));
    assert!(hub.selection() == restored);
}

#[tokio::test]
async fn rollback_pauses_renewals_until_the_operator_resumes_them() {
    let hub = Hub::renewed();
    let started = hub.start();
    let restored = hub.rollback();
    assert!(restored.current == hub.first);
    let late = issue(&hub.folder, "late.pem");
    assert!(matches!(hub.finish(started, &late), Err(e) if e == RACE));

    // The late certificate stays in the client's folder. The next scheduled
    // renewal neither selects it nor contacts the CA.
    assert!(hub.scheduled().await.unwrap() == restored);
    assert!(!hub.asked_client());

    // The job starts to fail when the restored certificate is due.
    let mut aged = restored.clone();
    aged.current.issued = now() - 61 * DAY;
    aged.current.expires = now() + 29 * DAY;
    access::save(&hub.dir, &aged).unwrap();
    assert!(matches!(hub.scheduled().await, Err(e) if e == PAUSED));
    assert!(!hub.asked_client());
    access::save(&hub.dir, &restored).unwrap();

    let resumed = access::resume(&hub.dir).unwrap();
    assert!(!resumed.paused && resumed.current == hub.first);
    assert!(access::resume(&hub.dir).unwrap() == resumed);
    assert!(hub.scheduled().await.is_err());
    assert!(hub.asked_client());
    let next = hub.finish(hub.start(), &late).unwrap();
    assert!(next.previous.as_ref() == Some(&hub.first));
    assert!(!next.paused);
}

#[test]
fn repairing_a_damaged_certificate_keeps_the_earlier_one_for_rollback() {
    let hub = Hub::renewed();
    fs::write(&hub.second.key, "damaged").unwrap();
    assert!(hub.second.recheck(&origin()).is_err());
    let repaired = hub
        .finish(hub.start(), &hub.folder.join("second.pem"))
        .unwrap();
    assert_eq!(repaired.current.chain_hash, hub.second.chain_hash);
    assert!(repaired.current.recheck(&origin()).is_ok());
    assert!(repaired.previous.as_ref() == Some(&hub.first));
    assert!(hub.rollback().current == hub.first);
}

#[test]
fn a_certificate_is_due_when_the_client_would_renew_it() {
    let mut version = Hub::renewed().first;
    let now = 1_800_000_000;
    for (lifetime, ahead) in [(90, 30), (45, 15), (6, 3), (3650, 30)] {
        version.expires = now + ahead * DAY;
        version.issued = version.expires - lifetime * DAY;
        assert!(version.due(now), "{lifetime} days");
        assert!(!version.due(now - 1), "{lifetime} days");
    }
}

#[tokio::test]
async fn a_renewal_brings_the_address_up_to_date_and_never_depends_on_it() {
    // After a rollback the renewal succeeds without asking the authority.
    let hub = Hub::renewed();
    hub.rollback();
    fs::set_permissions(&hub.dir, fs::Permissions::from_mode(0o700)).unwrap();
    let fake = Fake::start("cloudflare").await;
    let file = fake.configure(&[("publish_address", json!(true))]);
    let renew = async |address: &str| {
        let operation = access::Operation::parse(&["renew", file.to_str().unwrap()]).unwrap();
        let settings = crate::command::Settings::for_folder(&hub.dir)
            .with_option("public-origin", origin().serialized())
            .with_option("https", address);
        let mut out = Vec::new();
        let result = access::run_with(&operation, &settings, true, &mut out, &fake.reach).await;
        let shown: serde_json::Value = serde_json::from_slice(&out).unwrap_or_default();
        (result, shown["address"].clone())
    };
    let (result, address) = renew("10.0.0.7").await;
    result.unwrap();
    assert_eq!(address["published"], "10.0.0.7");
    assert_eq!(address["problem"], serde_json::Value::Null);

    fake.fail(http::Method::PATCH, Fault::Status(503));
    let (result, address) = renew("10.0.0.8").await;
    result.unwrap();
    assert_eq!(address["published"], "10.0.0.7");
    assert!(
        address["problem"]
            .as_str()
            .unwrap()
            .contains("did not answer")
    );
    fake.recover();
    let (result, address) = renew("169.254.1.1").await;
    result.unwrap();
    assert!(address["problem"].as_str().unwrap().contains("link-local"));

    // The address follows also when the certificate's own request fails.
    access::resume(&hub.dir).unwrap();
    fs::write(fake.tool("fail-run"), "").unwrap();
    let (result, _) = renew("10.0.0.8").await;
    assert!(result.unwrap_err().starts_with("DNS issuance failed."));
    assert_eq!(fake.provider().records[0].1.value, "10.0.0.8");

    // Off unless the file asks for it, and then the options would say nothing.
    fake.configure(&[]);
    assert!(renew("10.0.0.9").await.0.is_err());
    assert_eq!(fake.provider().records[0].1.value, "10.0.0.8");
    let words = ["renew", file.to_str().unwrap(), "--public"];
    let operation = access::Operation::parse(&words).unwrap();
    let settings = crate::command::Settings::for_folder(&hub.dir)
        .with_option("public-origin", origin().serialized());
    let result = access::run_with(&operation, &settings, true, &mut Vec::new(), &fake.reach).await;
    assert!(matches!(result, Err(e) if e == NOT_PUBLISHED));
}

#[test]
fn a_real_request_does_not_select_a_certificate_of_a_test_authority() {
    let hub = Hub::renewed();
    let saved = hub.selection();
    let latest = hub.folder.join("certificates");
    let (leaf, key) = certificate(HOST, "(STAGING) Test Authority");
    let trust = write(&hub.folder, "staging.pem", &leaf, 0o600);
    write(&latest, &format!("{HOST}.crt"), &leaf, 0o600);
    write(&latest, &format!("{HOST}.key"), key, 0o600);
    let result = hub.finish(hub.start(), &trust);
    assert!(matches!(result, Err(e) if e == trial::CERTIFICATE));
    assert!(hub.selection() == saved);
}
