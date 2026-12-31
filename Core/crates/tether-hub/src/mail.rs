//! Explicit administrator delivery of a single, already committed account link.
//! No message spool, fallback to plaintext, server reply text or automatic retry.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use lettre::message::{Mailbox, header::ContentTransferEncoding};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Certificate, CertificateStore, Tls, TlsParameters};
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use serde::Deserialize;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::{accounts::Error, origin::Origin};

const INVALID: &str = "Check the hub SMTP settings. Give a server, a sender address and an HTTPS public origin. See docs/fleet-people.md.";
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    host: String,
    from: String,
    port: Option<u16>,
    secure: Option<bool>,
    user: Option<String>,
    password_file: Option<PathBuf>,
    ca_file: Option<PathBuf>,
}

fn read(path: &Path, private: bool) -> Option<Vec<u8>> {
    crate::secrets::operator_file(path, private, if private { 4096 } else { 64 * 1024 })
}

fn settings(
    mut variable: impl FnMut(&str) -> Option<String>,
) -> Result<Option<Settings>, &'static str> {
    if variable("TETHER_HUB_SMTP_PASSWORD").is_some() || variable("TETHER_HUB_SMTP_PASS").is_some()
    {
        return Err("Use TETHER_HUB_SMTP_PASSWORD_FILE instead of a password in the environment.");
    }
    let file = variable("TETHER_HUB_SMTP_CONFIG");
    let mut fields = serde_json::Map::new();
    for (name, key) in [
        ("host", "TETHER_HUB_SMTP_HOST"),
        ("from", "TETHER_HUB_SMTP_FROM"),
        ("port", "TETHER_HUB_SMTP_PORT"),
        ("secure", "TETHER_HUB_SMTP_SECURE"),
        ("user", "TETHER_HUB_SMTP_USER"),
        ("password_file", "TETHER_HUB_SMTP_PASSWORD_FILE"),
        ("ca_file", "TETHER_HUB_SMTP_CA_FILE"),
    ] {
        if let Some(value) = variable(key) {
            let value = match name {
                "port" => serde_json::Value::from(value.parse::<u16>().map_err(|_| INVALID)?),
                "secure" => serde_json::Value::from(value.parse::<bool>().map_err(|_| INVALID)?),
                _ => value.into(),
            };
            fields.insert(name.to_owned(), value);
        }
    }
    if let Some(file) = file {
        if !fields.is_empty() {
            return Err("Use either TETHER_HUB_SMTP_CONFIG or individual hub SMTP settings.");
        }
        let bytes = read(Path::new(&file), false).ok_or(
            "Cannot read the hub SMTP configuration. Check its path, owner and permissions.",
        )?;
        return serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| INVALID);
    }
    if fields.is_empty() {
        return Ok(None);
    }
    serde_json::from_value(fields.into())
        .map(Some)
        .map_err(|_| INVALID)
}

fn mailbox(text: &str) -> Option<Mailbox> {
    // Plain addresses only. No display names, quoted local parts or lists.
    if !text.is_ascii()
        || text.len() > 254
        || text
            .bytes()
            .any(|b| !b.is_ascii_graphic() || b"<>,;:()[]\\\"".contains(&b))
    {
        return None;
    }
    Some(Mailbox::new(None, text.parse::<Address>().ok()?))
}

pub(crate) struct Mailer {
    client: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
    origin: String,
    slots: Arc<Semaphore>,
}

/// One mail, with its place among those that are sent at once.
pub(crate) struct Letter {
    message: Message,
    _slot: OwnedSemaphorePermit,
}

pub(crate) struct Delivery {
    letter: Letter,
    pub(crate) hash: String,
    pub(crate) link: String,
    pub(crate) expires: i64,
}

pub(crate) fn configured(public: Option<&Origin>) -> Result<Option<Mailer>, String> {
    from_environment(public, |name| {
        std::env::var_os(name).map(|s| s.into_string().unwrap_or_default())
    })
}

/// Validate the actual relay settings, files and TLS setup. Only a send connects to the relay.
pub(crate) fn from_environment(
    public: Option<&Origin>,
    variable: impl FnMut(&str) -> Option<String>,
) -> Result<Option<Mailer>, String> {
    settings(variable)?
        .map(|config| Mailer::new(config, public).map_err(String::from))
        .transpose()
}

impl Mailer {
    fn new(config: Settings, public: Option<&Origin>) -> Result<Self, &'static str> {
        let origin = public
            .filter(|origin| origin.secure)
            .ok_or(INVALID)?
            .serialized();
        if !origin.is_ascii()
            || origin.len() > 512
            || !origin.bytes().all(|b| b.is_ascii_graphic())
            || config.port == Some(0)
            || !config.host.is_ascii()
            || rustls::pki_types::ServerName::try_from(config.host.as_str()).is_err()
        {
            return Err(INVALID);
        }
        let from = mailbox(&config.from).ok_or(INVALID)?;
        let mut params = TlsParameters::builder(config.host.clone());
        if let Some(path) = config.ca_file {
            let cert = read(&path, false)
                .ok_or("Cannot read the SMTP CA. Check its path, owner and permissions.")?;
            params = params
                .certificate_store(CertificateStore::None)
                .add_root_certificate(Certificate::from_pem(&cert).map_err(|_| INVALID)?);
        }
        let params = params
            .build()
            .map_err(|_| "Cannot set up TLS for the hub SMTP relay.")?;
        let (tls, port) = if config.secure.unwrap_or(true) {
            (Tls::Wrapper(params), 465)
        } else {
            (Tls::Required(params), 587)
        };
        let mut client = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(config.host)
            .tls(tls)
            .port(config.port.unwrap_or(port))
            .timeout(Some(TIMEOUT));
        match (config.user, config.password_file) {
            (Some(user), Some(path))
                if !user.is_empty() && user.len() <= 512 && !user.chars().any(char::is_control) =>
            {
                let bytes = read(&path, true).ok_or("Cannot read the SMTP password file. Use a private file owned by the service account.")?;
                let raw = String::from_utf8(bytes).map_err(|_| INVALID)?;
                let pass = raw
                    .strip_suffix("\r\n")
                    .or_else(|| raw.strip_suffix('\n'))
                    .unwrap_or(&raw);
                if pass.is_empty() || pass.chars().any(char::is_control) {
                    return Err(INVALID);
                }
                client = client.credentials(Credentials::new(user, pass.to_owned()));
            }
            (None, None) => {}
            _ => return Err(INVALID),
        }
        Ok(Self {
            client: client.build(),
            from,
            origin,
            slots: Arc::new(Semaphore::new(4)),
        })
    }

    /// Prepare inside the state transaction. Never replace a valid link when
    /// the recipient is invalid or no delivery slot is available.
    pub(crate) fn prepare(
        &self,
        recipient: &str,
        reset: bool,
        secret: &str,
        expires: i64,
    ) -> Result<Box<Delivery>, Error> {
        let (route, subject, instruction) = if reset {
            (
                "reset",
                "Reset your Tether Fleet password",
                "Use this link once within two hours to reset your password. If you did not expect this email, ignore it.",
            )
        } else {
            (
                "accept",
                "Your Tether Fleet invitation",
                "Use this link once within seven days to join the fleet.",
            )
        };
        let link = format!("{}/{route}#{secret}", self.origin);
        let letter = self.letter(recipient, subject, &format!("{instruction}\r\n\r\n{link}"))?;
        Ok(Box::new(Delivery {
            letter,
            hash: crate::secrets::hash(secret),
            link,
            expires,
        }))
    }

    /// The mails about a person's wish for another address: one to the address they have, which
    /// may be all its owner hears of it, and one to the new address. That one has the link, or,
    /// when the address has an account already, says so to the only one who may know: whoever
    /// reads its mail. There are two either way, and both have their place before one is sent.
    pub(crate) fn address_change(
        &self,
        old: &str,
        new: &str,
        secret: &str,
        taken: bool,
    ) -> Result<Vec<Letter>, Error> {
        let confirm = if taken {
            self.letter(
                new,
                "Your address was entered for another Tether Fleet account",
                "Someone asked to use this address for their Tether Fleet account. It already has an account of its own, so nothing was changed. You do not need to do anything.",
            )?
        } else {
            let text = format!(
                "Open this link within one hour, in a browser where you are signed in to the fleet, to use this address for your account. If you did not ask for this, ignore this email.\r\n\r\n{}/confirm-email#{secret}",
                self.origin
            );
            self.letter(new, "Confirm your new Tether Fleet address", &text)?
        };
        let mut letters = Vec::new();
        // An address no mail can reach has nobody to tell, and is a reason to change it.
        if mailbox(old).is_some() {
            letters.push(self.letter(
                old,
                "Your Tether Fleet address may change",
                "Someone signed in to your Tether Fleet account asked to use another email address for it, and gave your password. Nothing changes until the new address is confirmed. If this was not you, change your password now: that ends the request.",
            )?);
        }
        letters.push(confirm);
        Ok(letters)
    }

    fn letter(&self, recipient: &str, subject: &str, text: &str) -> Result<Letter, Error> {
        let to = mailbox(recipient)
            .ok_or(Error::Invalid("Use one plain email address for delivery."))?;
        let slot = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Busy(1))?;
        let message = Message::builder()
            .from(self.from.clone())
            .to(to)
            .subject(subject)
            .header(lettre::message::header::ContentType::TEXT_PLAIN)
            .header(ContentTransferEncoding::Base64)
            .body(format!("{text}\r\n"))
            .map_err(|_| Error::Invalid("Could not prepare the account email."))?;
        Ok(Letter {
            message,
            _slot: slot,
        })
    }

    pub(crate) async fn send(&self, delivery: &Delivery) -> bool {
        self.post(&delivery.letter).await
    }

    /// Sends one mail, once. Whether the relay took it.
    pub(crate) async fn post(&self, letter: &Letter) -> bool {
        matches!(
            tokio::time::timeout(TIMEOUT, self.client.send(letter.message.clone())).await,
            Ok(Ok(_))
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn relay() -> Settings {
        serde_json::from_str(r#"{"host":"mail.example.test","from":"hub@example.test"}"#).unwrap()
    }

    #[test]
    fn opt_in_requires_one_complete_configuration_and_a_public_https_origin() {
        assert!(settings(|_| None).unwrap().is_none());
        for (field, value) in [
            ("PASSWORD", "unexpected"),
            ("HOST", "localhost"),
            ("PORT", "-1"),
            ("SECURE", "off"),
            ("USER", "test"),
        ] {
            assert!(
                settings(
                    |key| (key == format!("TETHER_HUB_SMTP_{field}")).then(|| value.to_owned())
                )
                .is_err()
            );
        }
        assert!(settings(|_| Some("test".into())).is_err());
        assert!(
            settings(
                |key| matches!(key, "TETHER_HUB_SMTP_CONFIG" | "TETHER_HUB_SMTP_HOST")
                    .then(|| "test".into())
            )
            .is_err()
        );
        assert!(Mailer::new(relay(), None).is_err());
        assert!(Mailer::new(relay(), Origin::parse("http://localhost:2000").as_ref()).is_err());
        let public = Origin::parse("https://team.example.test");
        for bad in [
            Settings {
                port: Some(0),
                ..relay()
            },
            Settings {
                user: Some("user".into()),
                ..relay()
            },
            Settings {
                host: "mail:465".into(),
                ..relay()
            },
            Settings {
                from: "Team <hub@example.test>".into(),
                ..relay()
            },
            Settings {
                password_file: Some("relative".into()),
                ..relay()
            },
        ] {
            assert!(Mailer::new(bad, public.as_ref()).is_err());
        }
        for bad in [
            "a@a.test,b@b.test",
            "a@b.test\r\nCc: a@b.test",
            "<a@b.test>",
            "x y@b.test",
        ] {
            assert!(mailbox(bad).is_none());
        }
    }

    #[test]
    fn settings_reject_embedded_passwords_and_nonprivate_or_linked_secret_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mail.json");
        std::fs::write(
            &file,
            r#"{"host":"mail.example.test","from":"hub@example.test","password":"unexpected"}"#,
        )
        .unwrap();
        assert!(
            settings(|key| (key == "TETHER_HUB_SMTP_CONFIG").then(|| file.display().to_string()))
                .is_err()
        );
        let linked = dir.path().join("linked");
        std::fs::write(&file, b"one line").unwrap();
        std::os::unix::fs::symlink(&file, &linked).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(read(&file, true).is_none());
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(read(&linked, true).is_none());
        assert!(read(&file, true).is_some());
        std::fs::write(&file, [b'x'; 4097]).unwrap();
        assert!(read(&file, true).is_none());
    }

    #[test]
    fn an_address_change_takes_two_places_whether_or_not_the_address_is_taken() {
        let relay = Mailer::new(relay(), Origin::parse("https://team.example.test").as_ref());
        let relay = relay.unwrap();
        let mut kept = Vec::new();
        for taken in [false, true] {
            let letters = relay
                .address_change("old@example.test", "new@example.test", "secret", taken)
                .unwrap();
            assert_eq!(letters.len(), 2);
            kept.push(letters);
        }
        for taken in [false, true] {
            assert!(matches!(
                relay.address_change("old@example.test", "new@example.test", "secret", taken),
                Err(Error::Busy(_))
            ));
        }
        kept.pop();
        for bad in ["a,b@example.test", "x <y@example.test>"] {
            assert!(matches!(
                relay.address_change("old@example.test", bad, "secret", false),
                Err(Error::Invalid(_))
            ));
        }
        let one = relay.address_change("no mailbox", "new@example.test", "secret", false);
        assert_eq!(one.unwrap().len(), 1);
    }

    #[test]
    fn backpressure_releases_the_slot_even_if_the_request_disappears() {
        let relay = Mailer::new(
            relay(),
            Origin::parse("https://team.example.test:8443").as_ref(),
        )
        .unwrap();
        let prepare = || {
            relay.prepare(
                "tester@example.test",
                false,
                &crate::secrets::random_secret(),
                100,
            )
        };
        let mut pending: Vec<_> = (0..4).map(|_| prepare().unwrap()).collect();
        assert!(matches!(prepare(), Err(Error::Busy(_))));
        pending.pop();
        let next = prepare().unwrap();
        assert!(
            next.link
                .starts_with("https://team.example.test:8443/accept#")
        );
    }
}
