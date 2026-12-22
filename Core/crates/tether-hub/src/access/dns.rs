//! Optional DNS-01 enrollment through an operator-installed lego 5 binary.
//! The tool gets an isolated environment, a stable private account directory
//! and paths to credentials. No key material or provider output goes to logs.
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::net::IpAddr;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::time::timeout;

use super::address::AddressOptions;
use super::provider::{Client, Reach};
use super::{
    Change, MAX_CHAIN, Manifest, Origin, PAIR, RACE, Version, checksum, load, operator_file,
    replace, trial,
};
use crate::command::StopSignals;

#[cfg(test)]
mod tests;

const CONFIG: &str = "Check the private DNS settings file. See docs/fleet-access.md.";
const PROVIDER: &str = "Use a private token file for the selected DNS provider.";
const CLIENT: &str = "Choose the absolute path to a trusted, executable lego 5 binary.";
const DIRECT: &str = "DNS enrollment requires a fully qualified host name in --public-origin.";
const STATE: &str =
    "Cannot use the private ACME folder. Check ownership, permissions and disk space.";
pub(super) const OUTPUT: &str =
    "The DNS client did not produce a usable certificate and private key.";
const MIXED: &str = "The DNS client left a certificate and key that do not match. Move acme/certificates in the state folder aside and run the command again. That orders a new certificate.";
const CHANGED: &str =
    "Use the same public origin, provider and account that issued the current certificate.";
const TERMS: &str =
    "Review the certificate authority terms before enabling accept_terms in the DNS file.";
const BUSY: &str = "Another DNS request is running. Check access status before retrying.";
const PAUSED: &str = "Renewals are paused and the restored certificate is due for renewal. Use access resume or access replace.";
pub(super) const STOPPED: &str =
    "DNS request interrupted. Check the CA and challenge record before retrying.";
const NOT_PUBLISHED: &str = "This command publishes the address only with publish_address in the DNS file. Set it there, or use access publish-address.";
const LATE: &str = "DNS request timed out. Check the CA and challenge record before retrying.";
const NOT_STAGING: &str = "The directory in the DNS file is a production one. Remove it, or name a test authority, for a trial.";
const NOT_PRODUCTION: &str = "The directory in the DNS file is not the production one. Use it with access issue --staging, or remove it for a real certificate.";
const PRODUCTION: &str = "https://acme-v02.api.letsencrypt.org/directory";
const STAGING: &str = "https://acme-staging-v02.api.letsencrypt.org/directory";
/// Hosts of public authorities whose certificates count against limits and are trusted by
/// browsers. A trial never asks them.
const PRODUCTION_HOSTS: &[&str] = &[
    "acme-v02.api.letsencrypt.org",
    "acme.zerossl.com",
    "dv.acme-v02.api.pki.goog",
    "api.buypass.com",
    "acme.ssl.com",
    "acme.digicert.com",
    "one.digicert.com",
];
/// Prefix of the folders that hold selected certificates and their keys.
const GENERATION: &str = "selected-";
const LOCK: &str = ".access-dns.lock";

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Provider {
    Cloudflare,
    Vercel,
}

impl Provider {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Cloudflare => "cloudflare",
            Self::Vercel => "vercel",
        }
    }
}

#[derive(Deserialize, Serialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Source {
    provider: Provider,
    account: String,
}

impl Source {
    pub(super) fn name(&self) -> &'static str {
        self.provider.name()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Dns {
    lego: PathBuf,
    email: String,
    pub(super) provider: Provider,
    token_file: PathBuf,
    zone_token_file: Option<PathBuf>,
    team_id: Option<String>,
    #[serde(default)]
    accept_terms: bool,
    /// The ACME directory of a test authority, for `issue --staging` only.
    directory: Option<String>,
    /// Lets `issue` and `renew` publish the hub's address too.
    #[serde(default, alias = "publishAddress")]
    pub(super) publish_address: bool,
}

/// The host of an `https://` directory address without user information or a query.
fn directory_host(text: &str) -> Option<String> {
    if text.len() > 512 {
        return None;
    }
    let uri = text.parse::<http::Uri>().ok()?;
    if uri.scheme_str() != Some("https") || uri.query().is_some() || text.contains(['@', '#']) {
        return None;
    }
    uri.host().map(str::to_ascii_lowercase)
}

fn private_token(path: &Path) -> Result<String, &'static str> {
    let value = operator_file(path, true, 8192).ok_or(PROVIDER)?;
    let data = std::str::from_utf8(&value)
        .map_err(|_| PROVIDER)?
        .trim_end_matches(['\r', '\n']);
    if data.is_empty() || !data.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(PROVIDER);
    }
    Ok(data.to_owned())
}

pub(super) fn executable(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let target = path.canonicalize().ok()?;
    let meta = target.metadata().ok()?;
    // SAFETY: geteuid takes no arguments and cannot fail.
    let owner = unsafe { libc::geteuid() };
    (meta.is_file()
        && (meta.uid() == owner || meta.uid() == 0)
        && meta.mode() & 0o022 == 0
        && meta.mode() & 0o111 != 0)
        .then_some(target)
}

impl Dns {
    pub(super) fn read(path: &Path, origin: &Origin) -> Result<Self, &'static str> {
        if !origin.secure
            || !origin.host.contains('.')
            || origin.host.starts_with('[')
            || origin.host.parse::<IpAddr>().is_ok()
            || origin
                .host
                .split('.')
                .any(|label| label.starts_with('-') || label.ends_with('-'))
            || !origin.host.bytes().any(|b| b.is_ascii_alphabetic())
        {
            return Err(DIRECT);
        }
        let mut settings: Self =
            serde_json::from_slice(&operator_file(path, true, 16384).ok_or(CONFIG)?)
                .map_err(|_| CONFIG)?;
        if settings.email.len() > 254
            || settings.email.parse::<lettre::Address>().is_err()
            || !settings.email.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(CONFIG);
        }
        if settings
            .directory
            .as_ref()
            .is_some_and(|text| directory_host(text).is_none())
        {
            return Err(CONFIG);
        }
        settings.lego = executable(&settings.lego).ok_or(CLIENT)?;
        private_token(&settings.token_file)?;
        match settings.provider {
            Provider::Cloudflare => {
                if settings.team_id.is_some() {
                    return Err(CONFIG);
                }
                if let Some(path) = &settings.zone_token_file {
                    private_token(path)?;
                }
            }
            Provider::Vercel => {
                if settings.zone_token_file.is_some()
                    || settings.team_id.as_ref().is_some_and(|id| {
                        !id.starts_with("team_")
                            || id.len() <= 5
                            || id.len() > 128
                            || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    })
                {
                    return Err(CONFIG);
                }
            }
        }
        Ok(settings)
    }

    pub(super) fn accepted(&self) -> Result<(), &'static str> {
        self.accept_terms.then_some(()).ok_or(TERMS)
    }

    /// Address options say nothing to a run that publishes no address.
    pub(super) fn allows(&self, options: &AddressOptions) -> Result<(), &'static str> {
        if self.publish_address || *options == AddressOptions::default() {
            Ok(())
        } else {
            Err(NOT_PUBLISHED)
        }
    }

    /// The authority of a real request, as lego names it.
    fn production(&self) -> Result<&'static str, &'static str> {
        match self.directory.as_deref() {
            None | Some(PRODUCTION) => Ok("letsencrypt"),
            Some(_) => Err(NOT_PRODUCTION),
        }
    }

    /// The directory of a trial's test authority.
    pub(super) fn staging(&self) -> Result<String, &'static str> {
        let Some(text) = &self.directory else {
            return Ok(STAGING.to_owned());
        };
        let host = directory_host(text).ok_or(CONFIG)?;
        if PRODUCTION_HOSTS.contains(&host.trim_end_matches('.')) {
            return Err(NOT_STAGING);
        }
        Ok(text.clone())
    }

    /// The hub's own connection to the provider, with the same tokens lego gets.
    pub(super) fn client(&self, reach: &Reach) -> Result<Client, &'static str> {
        let zone_token = self.zone_token_file.as_deref().map(private_token);
        Client::new(
            self.provider,
            private_token(&self.token_file)?,
            zone_token.transpose()?,
            self.team_id.clone(),
            reach,
        )
    }

    fn source(&self) -> Source {
        let identity = format!(
            "{}\n{}",
            self.email,
            self.team_id.as_deref().unwrap_or_default()
        );
        Source {
            provider: self.provider,
            account: checksum(identity.as_bytes()),
        }
    }

    fn command(&self, dir: &Path) -> Command {
        let mut cmd = Command::new(&self.lego);
        cmd.kill_on_drop(true)
            .env_clear()
            .current_dir(dir)
            .env("HOME", dir)
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd
    }

    pub(super) async fn version(&self, dir: &Path) -> Result<(), &'static str> {
        let mut cmd = self.command(dir);
        let result = timeout(
            Duration::from_secs(8),
            cmd.arg("--version").stdout(Stdio::piped()).output(),
        )
        .await
        .map_err(|_| CLIENT)?
        .map_err(|_| CLIENT)?;
        if !result.status.success() || !result.stdout.starts_with(b"lego version 5.") {
            return Err(CLIENT);
        }
        Ok(())
    }

    pub(super) async fn enroll(
        &self,
        work: &Path,
        storage: &Path,
        origin: &Origin,
        server: &str,
        attended: bool,
    ) -> Result<(), &'static str> {
        self.accepted()?;
        let mut cmd = self.command(work);
        cmd.args([
            "run",
            "--server",
            server,
            "--dns",
            self.provider.name(),
            "--domains",
            &origin.host,
            "--accept-tos",
            "--path",
        ])
        .arg(storage)
        .env("LEGO_EMAIL", &self.email);
        match self.provider {
            Provider::Cloudflare => {
                cmd.env("CF_DNS_API_TOKEN_FILE", &self.token_file);
                if let Some(path) = &self.zone_token_file {
                    cmd.env("CF_ZONE_API_TOKEN_FILE", path);
                }
            }
            Provider::Vercel => {
                cmd.env("VERCEL_API_TOKEN_FILE", &self.token_file);
                if let Some(team) = &self.team_id {
                    cmd.env("VERCEL_TEAM_ID", team);
                }
            }
        }
        // lego waits up to eight minutes before a renewal, so that scheduled jobs do
        // not all reach the CA at once. Skip that when someone is at the terminal.
        let mut limit = Duration::from_secs(900);
        if attended {
            cmd.arg("--no-random-sleep");
        } else {
            limit += Duration::from_secs(480);
        }
        let mut stop = StopSignals::new().map_err(|_| STATE)?;
        let mut child = cmd.spawn().map_err(|_| CLIENT)?;
        let done = tokio::select! {
            result=timeout(limit,child.wait())=>result.map_err(|_| LATE),
            _=stop.recv()=>Err(STOPPED),
        };
        match done {
            Ok(Ok(status)) if status.success() => Ok(()),
            Err(problem) => {
                let _ = child.kill().await;
                Err(problem)
            }
            _ => Err(
                "DNS issuance failed. Check the provider permissions and DNS propagation before retrying.",
            ),
        }
    }
}

/// The lock of one DNS request. Dropping it unlocks the file at once: only closing it would leave
/// the lock with any program the hub started meanwhile, until that program lets go of its copy.
#[derive(Debug)]
pub(super) struct Held(File);

impl Drop for Held {
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

pub(super) fn lock(dir: &Path) -> Result<Held, &'static str> {
    let file = lock_file()
        .create(true)
        .open(dir.join(LOCK))
        .map_err(|_| STATE)?;
    hold(file)
}

/// The same lock without making its file. Without the file no DNS request has ever run here.
pub(super) fn lock_existing(dir: &Path) -> Result<Option<Held>, &'static str> {
    match lock_file().open(dir.join(LOCK)) {
        Ok(file) => hold(file).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(STATE),
    }
}

fn lock_file() -> OpenOptions {
    let mut options = OpenOptions::new();
    options
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    options
}

fn hold(file: File) -> Result<Held, &'static str> {
    if !file.metadata().is_ok_and(|meta| meta.is_file()) {
        return Err(STATE);
    }
    flock(&file, FlockOperation::NonBlockingLockExclusive).map_err(|_| BUSY)?;
    Ok(Held(file))
}

pub(super) fn storage(dir: &Path) -> Result<PathBuf, &'static str> {
    let folder = dir.join("acme");
    match fs::DirBuilder::new().mode(0o700).create(&folder) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(STATE),
    }
    let meta = folder.symlink_metadata().map_err(|_| STATE)?;
    // SAFETY: geteuid takes no arguments and cannot fail.
    let owner = unsafe { libc::geteuid() };
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != owner {
        return Err(STATE);
    }
    Ok(folder)
}

fn private_dir(dir: &Path, prefix: &str) -> Result<tempfile::TempDir, &'static str> {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .prefix(prefix)
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(dir)
        .map_err(|_| STATE)
}

fn copy(path: &Path, destination: &Path, key: bool) -> Result<(), &'static str> {
    let limit = if key { 64 * 1024 } else { MAX_CHAIN };
    let bytes = operator_file(path, key, limit).ok_or(OUTPUT)?;
    let mut out = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(destination)
        .map_err(|_| STATE)?;
    out.write_all(&bytes)
        .and_then(|()| out.sync_all())
        .map_err(|_| STATE)
}

fn prior(
    dir: &Path,
    origin: &Origin,
    source: &Source,
    renew: bool,
) -> Result<Option<Manifest>, &'static str> {
    let previous = load(dir)?;
    match &previous {
        Some(_) if !renew => {
            return Err("A certificate is already selected. Use access renew for a managed one.");
        }
        Some(record)
            if record.origin != origin.serialized()
                || !record.paused && record.current.managed.as_ref() != Some(source) =>
        {
            return Err(CHANGED);
        }
        None if renew => return Err("Use access issue to obtain the first certificate."),
        _ => {}
    }
    Ok(previous)
}

pub(super) async fn check(
    dir: &Path,
    origin: &Origin,
    path: &Path,
) -> Result<&'static str, &'static str> {
    let settings = Dns::read(path, origin)?;
    let work = private_dir(dir, ".dns-check-")?;
    settings.version(work.path()).await?;
    Ok(settings.provider.name())
}

pub(super) async fn run(
    dir: &Path,
    origin: Origin,
    path: &Path,
    renew: bool,
    attended: bool,
) -> Result<Manifest, String> {
    let settings = Dns::read(path, &origin)?;
    let server = settings.production()?;
    settings.accepted()?;
    let _guard = lock(dir)?;
    let existing = match prior(dir, &origin, &settings.source(), renew)? {
        Some(record) if record.paused => {
            return if record.current.due(crate::fleet::now()) {
                Err(PAUSED.into())
            } else {
                Ok(record)
            };
        }
        other => other,
    };
    let work = private_dir(dir, ".dns-request-")?;
    settings.version(work.path()).await?;
    let storage = storage(dir)?;
    settings
        .enroll(work.path(), &storage, &origin, server, attended)
        .await?;
    install(dir, origin, &storage, settings.source(), existing, None)
}

// lego updates its own working files in place. Serve only a separate checked
// generation, so even a partial renewal cannot mutate either stored selection.
fn install(
    dir: &Path,
    origin: Origin,
    storage: &Path,
    source: Source,
    previous: Option<Manifest>,
    trust: Option<&Path>,
) -> Result<Manifest, String> {
    let latest = storage.join("certificates");
    if !latest.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(OUTPUT.into());
    }
    let snapshot = private_dir(storage, GENERATION)?;
    let cert = snapshot.path().join("chain.pem");
    let key = snapshot.path().join("key.pem");
    copy(&latest.join(format!("{}.crt", origin.host)), &cert, false)?;
    copy(&latest.join(format!("{}.key", origin.host)), &key, true)?;
    if trial::made(&cert) {
        return Err(trial::CERTIFICATE.into());
    }
    // A client stopped between its two writes leaves such a pair and never repairs it.
    let (mut checked, _) = Version::check(&cert, &key, trust, &origin)
        .map_err(|problem| if problem == PAIR { MIXED } else { problem })?;
    checked.managed = Some(source);
    if let Some(older) = previous.as_ref() {
        if older.current.chain_hash == checked.chain_hash && older.current.recheck(&origin).is_ok()
        {
            // The CA did not request renewal yet. Do not advance the
            // rollback pointer or silently report a concurrent replacement.
            let current = load(dir)?.ok_or(RACE)?;
            if &current != older {
                return Err(RACE.into());
            }
            return Ok(current);
        }
        if checked.expires < older.current.expires {
            return Err(
                "The DNS client returned an older certificate. The current one stays selected."
                    .into(),
            );
        }
    }
    let change = previous.as_ref().map_or(Change::Initial, Change::Renew);
    let selected = replace(dir, origin, checked, change)?;
    let _ = snapshot.keep();
    discard(storage, &selected);
    Ok(selected)
}

/// Deletes private keys that neither selection uses any more. DNS requests run
/// one at a time, so no other generation is still being prepared.
fn discard(storage: &Path, record: &Manifest) {
    let Ok(entries) = fs::read_dir(storage) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let used = std::iter::once(&record.current)
            .chain(&record.previous)
            .any(|version| version.key.parent() == Some(&path));
        if !used
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
            && entry.file_name().to_string_lossy().starts_with(GENERATION)
        {
            let _ = fs::remove_dir_all(path);
        }
    }
}
