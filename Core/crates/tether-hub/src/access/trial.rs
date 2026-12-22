//! `access issue --staging`: a whole DNS-01 request against an authority's test server. All of it
//! happens in a private temporary folder that is deleted at the end. Nothing here writes in the
//! hub's state folder or can select a certificate.
use std::collections::HashSet;
use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use x509_parser::pem::Pem;

use super::address::{self, AddressOptions, Outcome};
use super::dns::{self, Dns};
use super::provider::{Client, Reach, Zone};
use super::{MAX_CHAIN, Origin, PAIR, Settings, Version, load};
use crate::command::StopSignals;
use crate::secrets::operator_file;

#[cfg(test)]
mod tests;

/// Prefix of the folder a trial works in.
const FOLDER: &str = "tether-hub-trial-";
/// What the authority puts in the issuer names of its staging certificates.
const MARK: &str = "(STAGING)";

pub(super) const CERTIFICATE: &str = "This certificate comes from a trial (access issue --staging). No browser trusts it, so the hub does not use it.";
const FOLDER_PROBLEM: &str =
    "Cannot use a private folder in the system's temporary folder. Check TMPDIR and disk space.";
const STOPPED: &str = "The trial was interrupted.";
const CHECK: &str = "The trial's certificate does not match the host name or its dates.";
const LEFT: &str = "The trial's folder could not be deleted. Delete the tether-hub-trial- folder in the system's temporary folder.";

/// Whether a trial made this certificate, from its issuer or the folder it lies in.
pub(super) fn made(chain: &Path) -> bool {
    let inside = |path: &Path| {
        path.components()
            .any(|part| part.as_os_str().to_string_lossy().starts_with(FOLDER))
    };
    if inside(chain) || chain.canonicalize().is_ok_and(|path| inside(&path)) {
        return true;
    }
    let Some(bytes) = operator_file(chain, false, MAX_CHAIN) else {
        return false;
    };
    super::certs(&bytes).is_ok_and(|certificates| {
        x509_parser::parse_x509_certificate(certificates[0].as_ref())
            .is_ok_and(|(_, leaf)| leaf.issuer().to_string().contains(MARK))
    })
}

struct Trial {
    client: Client,
    zone: Zone,
    /// The name of the challenge's TXT record.
    challenge: String,
    before: HashSet<String>,
    /// The challenge name is a CNAME, so its record is written elsewhere.
    delegated: bool,
}

impl Trial {
    async fn open(dns: &Dns, origin: &Origin, reach: &Reach) -> Result<Self, &'static str> {
        let client = dns.client(reach)?;
        let zone = client.zone(&origin.host).await?;
        let challenge = format!("_acme-challenge.{}", origin.host);
        let rows = client.records(&zone, &challenge).await?;
        Ok(Self {
            client,
            zone,
            challenge,
            delegated: rows.iter().any(|row| row.kind == "CNAME"),
            before: rows.into_iter().map(|row| row.id).collect(),
        })
    }

    /// Whether the challenge's record is gone again. None when that cannot be seen.
    async fn removed(&self) -> Option<bool> {
        if self.delegated {
            return None;
        }
        let rows = self.client.records(&self.zone, &self.challenge).await;
        rows.ok().map(|rows| {
            rows.iter()
                .all(|row| row.kind != "TXT" || self.before.contains(&row.id))
        })
    }

    fn note(&self, removed: Option<bool>) -> String {
        match removed {
            Some(true) => "The challenge's DNS record is gone again.".into(),
            Some(false) => format!(
                "A TXT record {} from this time is still at the DNS provider. Delete it there, unless another certificate request is running.",
                self.challenge
            ),
            None => format!(
                "Could not see whether the TXT record {} is gone again. Check it at the DNS provider.",
                self.challenge
            ),
        }
    }
}

/// Checks what the client left: host name, dates, key, and that the chain signed the leaf. A test
/// authority is in no trust store, so the last certificate of the chain stands for it.
fn examine(work: &Path, storage: &Path, origin: &Origin) -> Result<Version, &'static str> {
    let latest = storage.join("certificates");
    let chain = latest.join(format!("{}.crt", origin.host));
    let bytes = operator_file(&chain, false, MAX_CHAIN).ok_or(dns::OUTPUT)?;
    let last = Pem::iter_from_buffer(&bytes)
        .filter_map(Result::ok)
        .last()
        .ok_or(dns::OUTPUT)?;
    let authority = work.join("authority.pem");
    fs::write(&authority, encode(&last.contents)).map_err(|_| FOLDER_PROBLEM)?;
    let key = latest.join(format!("{}.key", origin.host));
    Version::check(&chain, &key, Some(&authority), origin)
        .map(|(version, _)| version)
        .map_err(|problem| if problem == PAIR { PAIR } else { CHECK })
}

fn encode(der: &[u8]) -> String {
    use base64::Engine;
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for start in (0..body.len()).step_by(64) {
        out.push_str(&body[start..body.len().min(start + 64)]);
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out
}

/// Runs the trial. Returns the lines for a person and the same as JSON.
pub(super) async fn run(
    dir: &Path,
    origin: &Origin,
    path: &Path,
    settings: &Settings,
    options: &AddressOptions,
    reach: &Reach,
) -> Result<(String, Value), String> {
    let dns = Dns::read(path, origin)?;
    let directory = dns.staging()?;
    dns.accepted()?;
    let selected = load(dir)?.is_some();
    // Held only if it exists: a trial creates nothing in the state folder.
    let _guard = dns::lock_existing(dir)?;
    let mut stop = StopSignals::new().map_err(|_| FOLDER_PROBLEM)?;

    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::Builder::new()
        .prefix(FOLDER)
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(&reach.temporary)
        .map_err(|_| FOLDER_PROBLEM)?;
    let work = folder.path().canonicalize().map_err(|_| FOLDER_PROBLEM)?;

    let start = async {
        dns.version(&work).await?;
        Trial::open(&dns, origin, reach).await
    };
    let trial = tokio::select! {
        result = start => result?,
        () = stop.recv() => return Err(STOPPED.into()),
    };

    let storage = dns::storage(&work)?;
    let result = dns
        .enroll(&work, &storage, origin, &directory, true)
        .await
        .and_then(|()| examine(&work, &storage, origin));
    // The signal that ended the client is still waiting in `stop`. A new one listens from here on,
    // so that an interrupted trial still looks for the record it may have left.
    let mut stop = StopSignals::new().map_err(|_| FOLDER_PROBLEM)?;
    let removed = tokio::select! {
        result = trial.removed() => result,
        () = stop.recv() => None,
    };
    let note = trial.note(removed);
    let closed = folder.close();
    let version = result.map_err(|problem| format!("{problem}\n{note}"))?;
    if removed != Some(true) && !trial.delegated {
        return Err(note);
    }
    closed.map_err(|_| LEFT)?;

    let plan = if dns.publish_address {
        let planned = match address::choose(settings, options) {
            Ok(wanted) => address::publish(dir, origin, &dns, reach, wanted, true)
                .await
                .map(|outcome| (outcome, wanted)),
            Err(problem) => Err(problem),
        };
        Some(planned)
    } else {
        None
    };
    Ok(report(
        origin, &dns, &version, selected, &note, removed, plan,
    ))
}

type Plan = Result<(Outcome, std::net::IpAddr), &'static str>;

fn report(
    origin: &Origin,
    dns: &Dns,
    version: &Version,
    selected: bool,
    note: &str,
    removed: Option<bool>,
    plan: Option<Plan>,
) -> (String, Value) {
    let provider = dns.provider.name();
    let next = if selected {
        "A certificate is already selected on this hub, so a real run is access renew. It asks the production authority through the same provider and changes the certificate only when it is due."
    } else {
        "A real run is the same command without --staging. It orders a certificate from the production authority, keeps it in the state folder and selects it for --https."
    };
    let mut text = format!(
        "The trial for {} succeeded through {provider}. Name, key and dates of its certificate are right.\n{note}\nThe certificate was deleted. Nothing in the hub's state changed.\n{next}",
        origin.host
    );
    let planned = plan.as_ref().map(|plan| match plan {
        Ok((outcome, wanted)) => address::sentence(*outcome, &origin.host, Some(*wanted), true),
        Err(problem) => format!("The address could not be published: {problem}"),
    });
    if let Some(planned) = &planned {
        text.push_str("\nAddress: ");
        text.push_str(planned);
    }
    let value = json!({
        "trial": true,
        "name": origin.host,
        "dnsProvider": provider,
        "issued": version.issued,
        "expires": version.expires,
        "challengeRemoved": removed,
        "realRun": if selected { "renew" } else { "issue" },
        "address": plan.map(|plan| match plan {
            Ok((outcome, wanted)) => json!({"value":wanted,"result":outcome.name(),"problem":null}),
            Err(problem) => json!({"value":null,"result":null,"problem":problem}),
        }),
    });
    (text, value)
}
