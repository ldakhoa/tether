//! Operator-managed HTTPS for a running hub. The hub still listens on
//! loopback. Both command-line entry points share the same private manifest.
use std::io::{IsTerminal, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::command::Settings;
use crate::origin::Origin;
use crate::secrets::operator_file;
use crate::store::{Lock, write_json};

mod address;
mod dns;
#[cfg(test)]
pub(crate) mod fake;
pub(crate) mod listener;
mod provider;
mod trial;
pub(crate) mod tunnel;

pub use address::AddressOptions;
use provider::Reach;

const MANIFEST: &str = "access.json";
const CONFIG: &str = "Check access.json and the permissions on your private hub state folder.";
const MISSING: &str = "No certificate is configured. Use access import first.";
const ORIGIN: &str = "Set --public-origin to the HTTPS address people open.";
const CHANGED: &str =
    "The certificate chain or CA changed. Verify it and use access replace with versioned files.";
const TRUST: &str = "Cannot verify the certificate. Check its name, dates, chain and trusted CA.";
const PAIR: &str = "Use the matching, unencrypted PEM private key in a private file.";
const RACE: &str = "The certificate selection changed during renewal. Check access status.";
const MAX_CHAIN: u64 = 256 * 1024;
const DAY: i64 = 86400;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    CheckDns(PathBuf),
    /// `tunnel-check`: the SSH tunnel's settings, checked offline.
    CheckTunnel(PathBuf),
    Issue(PathBuf, AddressOptions),
    /// `issue --staging`: a complete request to a test authority that selects nothing.
    Trial(PathBuf, AddressOptions),
    Renew(PathBuf, AddressOptions),
    PublishAddress {
        file: PathBuf,
        options: AddressOptions,
        remove: bool,
        dry_run: bool,
        yes: bool,
    },
    Import {
        chain: PathBuf,
        key: PathBuf,
        ca: Option<PathBuf>,
        replace: bool,
    },
    Status,
    Rollback,
    Resume,
}

/// The options that belong to `access`, and whether each takes a value. Both command lines pass
/// them on behind the words, so that they are read in one place.
pub const OPTIONS: &[(&str, bool)] = &[
    ("staging", false),
    ("config", true),
    ("address", true),
    ("allow-shared-range", false),
    ("public", false),
    ("dry-run", false),
    ("remove", false),
    ("yes", false),
];

/// What follows `issue`, `renew` and `publish-address`: the DNS file, also as `--config`.
#[derive(Default)]
struct DnsWords {
    file: Option<PathBuf>,
    address: AddressOptions,
    staging: bool,
    dry_run: bool,
    remove: bool,
    yes: bool,
}

impl DnsWords {
    fn read(words: &[&str]) -> Option<Self> {
        let mut read = Self::default();
        let mut words = words.iter();
        while let Some(word) = words.next() {
            match *word {
                "--staging" => read.staging = true,
                "--allow-shared-range" => read.address.shared = true,
                "--public" => read.address.public = true,
                "--dry-run" => read.dry_run = true,
                "--remove" => read.remove = true,
                "--yes" => read.yes = true,
                "--address" => read.address.address = Some((*words.next()?).to_owned()),
                word => {
                    let file = if word == "--config" {
                        words.next()?
                    } else if word.starts_with("--") {
                        return None;
                    } else {
                        word
                    };
                    if read.file.replace(file.into()).is_some() {
                        return None;
                    }
                }
            }
        }
        Some(read)
    }

    fn operation(self, word: &str) -> Option<Operation> {
        let file = self.file?;
        let changes = self.dry_run || self.remove || self.yes;
        Some(match word {
            "issue" if self.staging && !changes => Operation::Trial(file, self.address),
            "issue" if !self.staging && !changes => Operation::Issue(file, self.address),
            "renew" if !self.staging && !changes => Operation::Renew(file, self.address),
            "publish-address"
                if !self.staging && (!self.remove || self.address == AddressOptions::default()) =>
            {
                Operation::PublishAddress {
                    file,
                    options: self.address,
                    remove: self.remove,
                    dry_run: self.dry_run,
                    yes: self.yes,
                }
            }
            _ => return None,
        })
    }
}

impl Operation {
    pub(crate) fn parse(words: &[&str]) -> Option<Self> {
        Some(match words {
            ["status"] => Self::Status,
            ["rollback"] => Self::Rollback,
            ["resume"] => Self::Resume,
            ["dns-check", file] => Self::CheckDns(file.into()),
            ["tunnel-check", file] => Self::CheckTunnel(file.into()),
            [word @ ("issue" | "renew" | "publish-address"), rest @ ..] => {
                return DnsWords::read(rest)?.operation(word);
            }
            [_, rest @ ..] if rest.iter().any(|word| word.starts_with("--")) => return None,
            [op @ ("import" | "replace"), chain, key, rest @ ..] if rest.len() <= 1 => {
                Self::Import {
                    chain: PathBuf::from(chain),
                    key: PathBuf::from(key),
                    ca: rest.first().map(PathBuf::from),
                    replace: *op == "replace",
                }
            }
            _ => return None,
        })
    }
}

#[derive(Deserialize, Serialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Version {
    chain: PathBuf,
    key: PathBuf,
    ca: Option<PathBuf>,
    fingerprint: String,
    chain_hash: String,
    ca_hash: Option<String>,
    issued: i64,
    expires: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    managed: Option<dns::Source>,
}

#[derive(Deserialize, Serialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    origin: String,
    current: Version,
    previous: Option<Version>,
    /// An operator put an earlier certificate back. Renewals leave it selected
    /// until the operator resumes them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    paused: bool,
}

fn checksum(data: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(64);
    for b in ring::digest::digest(&ring::digest::SHA256, data).as_ref() {
        write!(out, "{b:02x}").expect("writing a string");
    }
    out
}

fn certs(pem: &[u8]) -> Result<Vec<CertificateDer<'static>>, &'static str> {
    let values = CertificateDer::pem_slice_iter(pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| TRUST)?;
    if values.is_empty() || values.len() > 32 || pem.windows(11).any(|s| s == b"PRIVATE KEY") {
        return Err(TRUST);
    }
    Ok(values)
}

fn verifier(authority: Option<&[u8]>) -> Result<Arc<dyn ServerCertVerifier>, &'static str> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    match authority {
        Some(authority) => {
            let mut roots = rustls::RootCertStore::empty();
            for cert in certs(authority)? {
                roots.add(cert).map_err(|_| TRUST)?;
            }
            Ok(rustls::client::WebPkiServerVerifier::builder_with_provider(
                Arc::new(roots),
                provider,
            )
            .build()
            .map_err(|_| TRUST)?)
        }
        None => Ok(Arc::new(
            rustls_platform_verifier::Verifier::new(provider).map_err(|_| TRUST)?,
        )),
    }
}

fn name(origin: &Origin) -> Result<ServerName<'static>, &'static str> {
    ServerName::try_from(origin.host.trim_matches(['[', ']']).to_owned()).map_err(|_| ORIGIN)
}

impl Version {
    fn check(
        chain: &Path,
        key: &Path,
        ca: Option<&Path>,
        origin: &Origin,
    ) -> Result<(Self, rustls::sign::CertifiedKey), &'static str> {
        let pem = operator_file(chain, false, MAX_CHAIN).ok_or(
            "Cannot read the PEM certificate chain. Use an absolute path to a regular file.",
        )?;
        let private = operator_file(key, true, 64 * 1024).ok_or(PAIR)?;
        let ca_data = ca
            .map(|path| {
                operator_file(path, false, MAX_CHAIN)
                    .ok_or("Cannot read the supplied CA certificate.")
            })
            .transpose()?;
        let certificates = certs(&pem)?;
        let first = &certificates[0];
        let (_, leaf) = x509_parser::parse_x509_certificate(first.as_ref()).map_err(|_| TRUST)?;
        let issued = leaf.validity().not_before.timestamp();
        let expires = leaf.validity().not_after.timestamp();
        verifier(ca_data.as_deref())?
            .verify_server_cert(
                first,
                &certificates[1..],
                &name(origin)?,
                &[],
                UnixTime::now(),
            )
            .map_err(|_| TRUST)?;
        let fingerprint = checksum(first.as_ref());
        let key_der = PrivateKeyDer::from_pem_slice(&private).map_err(|_| PAIR)?;
        let pair = rustls::sign::CertifiedKey::from_der(
            certificates,
            key_der,
            &rustls::crypto::ring::default_provider(),
        )
        .map_err(|_| PAIR)?;
        pair.keys_match().map_err(|_| PAIR)?;
        Ok((
            Self {
                chain: chain.to_owned(),
                key: key.to_owned(),
                ca: ca.map(Path::to_owned),
                fingerprint,
                chain_hash: checksum(&pem),
                ca_hash: ca_data.as_deref().map(checksum),
                issued,
                expires,
                managed: None,
            },
            pair,
        ))
    }

    fn recheck(&self, origin: &Origin) -> Result<rustls::sign::CertifiedKey, &'static str> {
        let (mut checked, pair) = Self::check(&self.chain, &self.key, self.ca.as_deref(), origin)?;
        checked.managed.clone_from(&self.managed);
        if checked != *self {
            return Err(CHANGED);
        }
        Ok(pair)
    }

    /// Whether to renew now. Follows lego's default, a third of the lifetime or
    /// half of a short-lived one, and at most 30 days for a long-lived certificate.
    fn due(&self, now: i64) -> bool {
        let lifetime = self.expires - self.issued;
        let share = if lifetime <= 10 * DAY { 2 } else { 3 };
        self.expires - now <= (lifetime / share).min(30 * DAY)
    }
}

fn public(settings: &Settings) -> Result<Origin, &'static str> {
    settings
        .get("public-origin")
        .and_then(Origin::parse)
        .filter(|o| o.secure)
        .ok_or(ORIGIN)
}

fn state(settings: &Settings) -> Result<PathBuf, &'static str> {
    let dir = settings.state_dir.as_ref().ok_or(CONFIG)?;
    let meta = dir
        .symlink_metadata()
        .map_err(|_| "Choose an existing hub state folder with --state-dir.")?;
    // SAFETY: geteuid has no preconditions.
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(CONFIG);
    }
    dir.canonicalize().map_err(|_| CONFIG)
}

/// Whether a certificate was imported into this state folder.
pub(crate) fn has_certificate(folder: &Path) -> bool {
    folder
        .canonicalize()
        .is_ok_and(|dir| matches!(load(&dir), Ok(Some(_))))
}

/// What an administrator may see of the certificate from afar: its names and dates and how it is
/// renewed. Null without one. Keys, files and the DNS provider stay out of it.
pub(crate) fn overview(folder: &Path) -> serde_json::Value {
    let record = match folder
        .canonicalize()
        .map_err(|_| CONFIG)
        .and_then(|dir| load(&dir))
    {
        Ok(Some(record)) => record,
        Ok(None) => return serde_json::Value::Null,
        Err(problem) => return json!({"problem": problem}),
    };
    let current = &record.current;
    let names = operator_file(&current.chain, false, MAX_CHAIN)
        .and_then(|pem| names(&pem))
        .unwrap_or_default();
    json!({
        "origin": record.origin,
        "names": names,
        // The certificate in use was made at the last renewal that worked.
        "issued": current.issued,
        "expires": current.expires,
        "renewal": match (record.paused, &current.managed) {
            (true, _) => "paused",
            (false, Some(_)) => "automatic",
            (false, None) => "by_hand",
        },
        "renew_soon": current.due(crate::fleet::now()),
        "problem": null,
    })
}

/// The names and addresses the first certificate of `pem` is for.
fn names(pem: &[u8]) -> Option<Vec<String>> {
    use x509_parser::extensions::GeneralName;
    let certificates = certs(pem).ok()?;
    let (_, leaf) = x509_parser::parse_x509_certificate(certificates.first()?.as_ref()).ok()?;
    let listed = leaf.subject_alternative_name().ok()??;
    Some(
        (listed.value.general_names.iter())
            .filter_map(|name| match name {
                GeneralName::DNSName(name) => Some((*name).to_owned()),
                GeneralName::IPAddress(bytes) => match bytes.len() {
                    4 => <[u8; 4]>::try_from(*bytes)
                        .ok()
                        .map(|bytes| std::net::IpAddr::from(bytes).to_string()),
                    _ => <[u8; 16]>::try_from(*bytes)
                        .ok()
                        .map(|bytes| std::net::IpAddr::from(bytes).to_string()),
                },
                _ => None,
            })
            .collect(),
    )
}

fn load(dir: &Path) -> Result<Option<Manifest>, &'static str> {
    let path = dir.join(MANIFEST);
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(meta) if meta.is_file() => {}
        _ => return Err(CONFIG),
    }
    let bytes = operator_file(&path, true, 64 * 1024).ok_or(CONFIG)?;
    let record: Manifest = serde_json::from_slice(&bytes).map_err(|_| CONFIG)?;
    if record.version != 1
        || !Origin::parse(&record.origin)
            .is_some_and(|o| o.secure && o.serialized() == record.origin)
    {
        return Err(CONFIG);
    }
    Ok(Some(record))
}

fn save(dir: &Path, record: &Manifest) -> Result<(), String> {
    write_json(&dir.join(MANIFEST), record).map_err(|e| e.to_string())
}

enum Change<'a> {
    Initial,
    Replace,
    /// Carries the whole selection that the renewal started from.
    Renew(&'a Manifest),
}

fn replace(
    dir: &Path,
    origin: Origin,
    cert: Version,
    change: Change<'_>,
) -> Result<Manifest, String> {
    let _lock = Lock::take(&dir.join(".access.lock")).map_err(|_| CONFIG)?;
    let prior = load(dir)?;
    let replace = !matches!(change, Change::Initial);
    if prior.is_some() != replace {
        return Err(if replace {
            MISSING
        } else {
            "A certificate is already configured. Use access replace to change it."
        }
        .into());
    }
    if let Some(previous) = &prior {
        if let Change::Renew(expected) = change
            && previous != expected
        {
            return Err(RACE.into());
        }
        if previous.origin != origin.serialized() {
            return Err("Use the same HTTPS public origin for replacement.".into());
        }
        if previous.current == cert {
            return Err("This certificate is already configured.".into());
        }
    }
    cert.recheck(&origin)?;
    // Selecting the same chain again repairs its files. Keep the certificate
    // before it available for rollback.
    let previous = prior.and_then(|record| {
        if record.current.chain_hash == cert.chain_hash {
            record.previous
        } else {
            Some(record.current)
        }
    });
    let record = Manifest {
        version: 1,
        origin: origin.serialized(),
        current: cert,
        previous,
        paused: false,
    };
    save(dir, &record)?;
    Ok(record)
}

fn rollback(dir: &Path, settings: &Settings) -> Result<Manifest, String> {
    let _lock = Lock::take(&dir.join(".access.lock")).map_err(|_| CONFIG)?;
    let mut record = load(dir)?.ok_or(MISSING)?;
    let origin = Origin::parse(&record.origin).ok_or(ORIGIN)?;
    if settings.get("public-origin").is_some() && origin != public(settings)? {
        return Err("Use the configured public origin for rollback.".into());
    }
    let older = record
        .previous
        .as_mut()
        .ok_or("No earlier certificate is available.")?;
    older.recheck(&origin)?;
    std::mem::swap(&mut record.current, older);
    // The DNS client keeps the newest certificate it received. Without a pause
    // the next scheduled renewal would select it again.
    record.paused = record.current.managed.is_some() || older.managed.is_some();
    save(dir, &record)?;
    Ok(record)
}

fn resume(dir: &Path) -> Result<Manifest, String> {
    let _lock = Lock::take(&dir.join(".access.lock")).map_err(|_| CONFIG)?;
    let mut record = load(dir)?.ok_or(MISSING)?;
    if record.paused {
        record.paused = false;
        save(dir, &record)?;
    }
    Ok(record)
}

/// Asks before the first record is written. A script passes `--yes`.
fn consent(yes: bool) -> Result<(), String> {
    if yes {
        return Ok(());
    }
    let input = std::io::stdin();
    if !input.is_terminal() || !std::io::stderr().is_terminal() {
        return Err(format!("{} Add --yes to publish it.", address::VISIBLE));
    }
    eprint!("{} Publish it? [y/N] ", address::VISIBLE);
    let mut answer = String::new();
    input.read_line(&mut answer).map_err(|e| e.to_string())?;
    if matches!(answer.trim(), "y" | "Y" | "yes") {
        Ok(())
    } else {
        Err("Nothing was published.".into())
    }
}

const INTERRUPTED: &str = "Interrupted. Run the command again to see what the DNS provider has.";

async fn publish_address(
    dir: &Path,
    settings: &Settings,
    operation: &Operation,
    reach: &Reach,
    json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let Operation::PublishAddress {
        file,
        options,
        remove,
        dry_run,
        yes,
    } = operation
    else {
        unreachable!("called for publish-address")
    };
    let origin = public(settings)?;
    let dns = dns::Dns::read(file, &origin)?;
    let wanted = if *remove {
        None
    } else {
        let wanted = address::choose(settings, options)?;
        if !dry_run {
            consent(*yes)?;
        }
        Some(wanted)
    };
    let guard = if *dry_run {
        dns::lock_existing(dir)?
    } else {
        Some(dns::lock(dir)?)
    };
    let mut stop = crate::command::StopSignals::new().map_err(|e| e.to_string())?;
    let work = async {
        match wanted {
            Some(wanted) => address::publish(dir, &origin, &dns, reach, wanted, *dry_run).await,
            None => address::remove(dir, &origin, &dns, reach, *dry_run).await,
        }
    };
    let result = tokio::select! {
        result = work => result,
        () = stop.recv() => Err(INTERRUPTED),
    };
    if !dry_run && !remove {
        address::note(dir, &origin, &dns, result.as_ref().err().copied())?;
    }
    drop(guard);
    let outcome = result?;
    if json {
        writeln!(
            out,
            "{}",
            json!({"name":origin.host,"address":wanted,"dnsProvider":dns.provider.name(),
                "result":outcome.name(),"dryRun":dry_run})
        )
    } else {
        writeln!(
            out,
            "{}",
            address::sentence(outcome, &origin.host, wanted, *dry_run)
        )
    }
    .map_err(|e| e.to_string())
}

/// `publish_address` in the DNS file: the record is brought up to date after the certificate's
/// own work, whatever came of that. A problem is kept for `access status` and returned.
async fn publish_after(
    dir: &Path,
    origin: &Origin,
    file: &Path,
    settings: &Settings,
    options: &AddressOptions,
    reach: &Reach,
) -> Option<&'static str> {
    let dns = dns::Dns::read(file, origin).ok()?;
    if !dns.publish_address {
        return None;
    }
    let work = async {
        let _guard = dns::lock(dir)?;
        let mut stop = crate::command::StopSignals::new().map_err(|_| INTERRUPTED)?;
        let result = match address::choose(settings, options) {
            Ok(wanted) => tokio::select! {
                result = address::publish(dir, origin, &dns, reach, wanted, false) => result,
                () = stop.recv() => Err(INTERRUPTED),
            },
            Err(problem) => Err(problem),
        };
        address::note(dir, origin, &dns, result.as_ref().err().copied())?;
        result
    };
    work.await.err()
}

pub(crate) async fn run(
    operation: &Operation,
    settings: &Settings,
    json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    run_with(operation, settings, json, out, &Reach::live()).await
}

async fn run_with(
    operation: &Operation,
    settings: &Settings,
    json: bool,
    out: &mut impl Write,
    reach: &Reach,
) -> Result<(), String> {
    if let Operation::CheckTunnel(file) = operation {
        return tunnel::check(file, settings, json, out).await;
    }
    let dir = state(settings)?;
    let record = match operation {
        Operation::CheckDns(file) => {
            let provider = dns::check(&dir, &public(settings)?, file).await?;
            if json {
                writeln!(
                    out,
                    "{}",
                    json!({"provider":provider,"ready":true,"offline":true})
                )
            } else {
                writeln!(
                    out,
                    "Local settings are ready for {provider}. No DNS or CA request was sent."
                )
            }
            .map_err(|e| e.to_string())?;
            return Ok(());
        }
        Operation::Trial(file, options) => {
            let origin = public(settings)?;
            dns::Dns::read(file, &origin)?.allows(options)?;
            let (text, value) = trial::run(&dir, &origin, file, settings, options, reach).await?;
            if json {
                writeln!(out, "{value}")
            } else {
                writeln!(out, "{text}")
            }
            .map_err(|e| e.to_string())?;
            return Ok(());
        }
        Operation::PublishAddress { .. } => {
            return publish_address(&dir, settings, operation, reach, json, out).await;
        }
        Operation::Issue(file, options) | Operation::Renew(file, options) => {
            let origin = public(settings)?;
            dns::Dns::read(file, &origin)?.allows(options)?;
            let result = dns::run(
                &dir,
                origin.clone(),
                file,
                matches!(operation, Operation::Renew(..)),
                std::io::stdout().is_terminal(),
            )
            .await;
            // Someone who stopped the request does not wait for another one.
            let stopped = matches!(&result, Err(problem) if problem == dns::STOPPED);
            if !stopped
                && let Some(problem) =
                    publish_after(&dir, &origin, file, settings, options, reach).await
            {
                eprintln!("The address was not published: {problem}");
            }
            result?
        }
        Operation::Import {
            chain,
            key,
            ca,
            replace: allow,
        } => {
            let origin = public(settings)?;
            if trial::made(chain) {
                return Err(trial::CERTIFICATE.into());
            }
            let (cert, _) = Version::check(chain, key, ca.as_deref(), &origin)?;
            replace(
                &dir,
                origin,
                cert,
                if *allow {
                    Change::Replace
                } else {
                    Change::Initial
                },
            )?
        }
        Operation::Status => match load(&dir)? {
            Some(record) => record,
            None => {
                if let Some(published) = address::view(&dir) {
                    if json {
                        writeln!(
                            out,
                            "{}",
                            json!({"valid":false,"problem":MISSING,"address":published})
                        )
                    } else {
                        write!(out, "{}", address::lines(&published))
                    }
                    .map_err(|e| e.to_string())?;
                }
                return Err(MISSING.into());
            }
        },
        Operation::CheckTunnel(_) => unreachable!("checked above"),
        Operation::Rollback => rollback(&dir, settings)?,
        Operation::Resume => resume(&dir)?,
    };
    let published = address::view(&dir);
    let origin = Origin::parse(&record.origin).ok_or(ORIGIN)?;
    let valid = if settings.get("public-origin").is_some() && public(settings)? != origin {
        Err("The selected certificate belongs to another public origin.")
    } else {
        record.current.recheck(&origin).map(drop)
    };
    let previous = record
        .previous
        .as_ref()
        .is_some_and(|item| item.recheck(&origin).is_ok());
    if json {
        let value = json!({
            "origin": record.origin,
            "sha256": record.current.fingerprint,
            "dnsProvider": record.current.managed.as_ref().map(dns::Source::name),
            "expires": record.current.expires,
            "renewSoon": record.current.due(crate::fleet::now()),
            "renewalsPaused": record.paused,
            "valid": valid.is_ok(),
            "canRollback": previous,
            "problem": valid.as_ref().err(),
            "address": published,
        });
        writeln!(out, "{value}").map_err(|e| e.to_string())?;
    } else {
        let until = chrono::DateTime::from_timestamp(record.current.expires, 0).ok_or(CONFIG)?;
        writeln!(
            out,
            "{}  expires {}  rollback {}\nSHA-256 {}",
            record.origin,
            until.format("%Y-%m-%dT%H:%M:%SZ"),
            if previous { "available" } else { "unavailable" },
            record.current.fingerprint
        )
        .map_err(|e| e.to_string())?;
        if record.paused {
            writeln!(
                out,
                "Renewals are paused. Use access resume to let them replace this certificate."
            )
            .map_err(|e| e.to_string())?;
        }
        if let Some(published) = &published {
            write!(out, "{}", address::lines(published)).map_err(|e| e.to_string())?;
        }
    }
    valid.map_err(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_administrator_sees_of_the_certificate_says_nothing_of_its_files() {
        let folder = tempfile::tempdir().unwrap();
        assert!(overview(folder.path()).is_null(), "there is none yet");

        let (chain, _) = fake::certificate("fleet.example.com", "Test issuer");
        assert_eq!(names(chain.as_bytes()).unwrap(), ["fleet.example.com"]);
        let (address, _) = fake::certificate("192.0.2.4", "Test issuer");
        assert_eq!(names(address.as_bytes()).unwrap(), ["192.0.2.4"]);
        let chain = fake::write(&folder.path().join("chain.pem"), &chain, 0o600);
        let now = crate::fleet::now();
        let mut record = Manifest {
            version: 1,
            origin: "https://fleet.example.com".into(),
            current: Version {
                chain,
                key: folder.path().join("key.pem"),
                ca: None,
                fingerprint: "a fingerprint".into(),
                chain_hash: "a checksum".into(),
                ca_hash: None,
                issued: now - 80 * DAY,
                expires: now + 10 * DAY,
                managed: None,
            },
            previous: None,
            paused: false,
        };
        save(folder.path(), &record).unwrap();
        let seen = overview(folder.path());
        assert_eq!(
            seen,
            json!({
                "origin": "https://fleet.example.com", "names": ["fleet.example.com"],
                "issued": now - 80 * DAY, "expires": now + 10 * DAY,
                "renewal": "by_hand", "renew_soon": true, "problem": null,
            })
        );
        record.paused = true;
        record.current.expires = now + 60 * DAY;
        save(folder.path(), &record).unwrap();
        let seen = overview(folder.path());
        assert_eq!(seen["renewal"], "paused");
        assert_eq!(seen["renew_soon"], false);

        // A file that is not in order is said to be so, without its place.
        fake::write(&folder.path().join(MANIFEST), "{", 0o600);
        assert_eq!(overview(folder.path()), json!({"problem": CONFIG}));
    }
}
