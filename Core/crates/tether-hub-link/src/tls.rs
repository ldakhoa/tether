//! The TLS client configuration every connection to a hub uses, and one sentence for each way a
//! hub's certificate can fail verification, with what the reader can do about it.
//!
//! Certificates are checked against the operating system's trust (the keychain on macOS, the
//! system certificate store elsewhere). Nothing here relaxes that check: a hub behind a private
//! certificate authority works once that authority is trusted on the machine that connects.

use std::io;
use std::sync::Arc;

use rustls::{CertificateError, ClientConfig};
use tokio_rustls::TlsConnector;

/// A TLS connector that verifies hubs with the operating system's trust, or one sentence that says
/// why there is none and what to do.
pub fn connector() -> Result<TlsConnector, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = rustls_platform_verifier::Verifier::new(provider.clone())
        .map_err(|error| no_trust(&error))?;
    with_verifier(provider, Arc::new(verifier)).map_err(|error| no_tls(&error))
}

/// A small Linux image often has no certificate authorities at all, and the verifier refuses to be
/// made without one.
#[cfg(all(unix, not(target_vendor = "apple")))]
fn no_trust(error: &rustls::Error) -> String {
    match error {
        rustls::Error::General(_) => format!(
            "No trusted certificate authorities were found on {THIS}, so it cannot check who answers over https. Install them (on Debian and Ubuntu: the ca-certificates package), or point SSL_CERT_FILE at a PEM file that holds the hub's authority."
        ),
        _ => no_tls(error),
    }
}
#[cfg(not(all(unix, not(target_vendor = "apple"))))]
fn no_trust(error: &rustls::Error) -> String {
    no_tls(error)
}

fn no_tls(error: &rustls::Error) -> String {
    format!("Could not set up TLS on {THIS}: {error}.")
}

fn with_verifier(
    provider: Arc<rustls::crypto::CryptoProvider>,
    verifier: Arc<dyn rustls::client::danger::ServerCertVerifier>,
) -> Result<TlsConnector, rustls::Error> {
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

/// Why a server's certificate was not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertificateProblem {
    /// Signed by a certificate authority this machine does not trust, such as a private one.
    UntrustedIssuer,
    Expired,
    NotYetValid,
    /// Issued for another host name.
    WrongName,
    Revoked,
    /// Any other reason the certificate failed verification.
    Other,
}

// The codes macOS gives for trust failures that the platform verifier passes on as text
// ("…: -67818") rather than as a rustls certificate error. From Security/SecBase.h.
#[cfg(target_vendor = "apple")]
const APPLE_CODES: [(&str, CertificateProblem); 5] = [
    ("-67818", CertificateProblem::Expired), // errSecCertificateExpired
    ("-67819", CertificateProblem::NotYetValid), // errSecCertificateNotValidYet
    ("-67843", CertificateProblem::UntrustedIssuer), // errSecNotTrusted
    ("-67602", CertificateProblem::WrongName), // errSecHostNameMismatch
    ("-25318", CertificateProblem::UntrustedIssuer), // errSecCreateChainFailed
];

impl CertificateProblem {
    /// The certificate problem behind a failed TLS handshake, or `None` when the handshake failed
    /// for another reason (the connection dropped, the server is not speaking TLS, and so on).
    pub fn of(error: &io::Error) -> Option<Self> {
        let error = error.get_ref()?.downcast_ref::<rustls::Error>()?;
        Self::of_rustls(error)
    }

    fn of_rustls(error: &rustls::Error) -> Option<Self> {
        let rustls::Error::InvalidCertificate(error) = error else {
            return None;
        };
        Some(match error {
            CertificateError::UnknownIssuer => Self::UntrustedIssuer,
            CertificateError::Expired | CertificateError::ExpiredContext { .. } => Self::Expired,
            CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => {
                Self::NotYetValid
            }
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
                Self::WrongName
            }
            CertificateError::Revoked => Self::Revoked,
            #[cfg(target_vendor = "apple")]
            CertificateError::Other(other) => {
                let text = other.to_string();
                APPLE_CODES
                    .iter()
                    .find(|(code, _)| text.trim_end().ends_with(code))
                    .map_or(Self::Other, |(_, problem)| *problem)
            }
            _ => Self::Other,
        })
    }

    /// What went wrong and what to do about it, for a certificate `host` presented.
    pub fn explain(self, host: &str) -> String {
        match self {
            Self::UntrustedIssuer => format!(
                "The certificate {host} presented is signed by a certificate authority {THIS} does not trust. {TRUST_PRIVATE_CA} If it already is from a public authority, the hub or its proxy is not sending the intermediate certificates: serve the full chain."
            ),
            Self::Expired => format!(
                "The certificate {host} presented has expired, or the clock on {THIS} is wrong. Renew the certificate on the hub or the proxy in front of it, and check the date and time here."
            ),
            Self::NotYetValid => format!(
                "The certificate {host} presented is not valid yet. Check the date and time on {THIS} and on the machine that issued the certificate."
            ),
            Self::WrongName => format!(
                "The certificate {host} presented is not issued for {host}. Use the host name the certificate names in the hub address, or give the hub a certificate that covers {host}."
            ),
            Self::Revoked => format!(
                "The certificate {host} presented has been revoked. Give the hub, or the proxy in front of it, a new certificate."
            ),
            Self::Other => format!(
                "The certificate {host} presented could not be verified. Check that the hub, or the proxy in front of it, sends its full certificate chain."
            ),
        }
    }
}

/// One sentence for a failed TLS handshake with `host`: the certificate problem and its remedy
/// when there is one, otherwise the error itself.
pub fn describe_handshake_failure(error: &io::Error, host: &str) -> String {
    match CertificateProblem::of(error) {
        Some(problem) => problem.explain(host),
        None => format!("The TLS handshake with {host} failed: {error}."),
    }
}

#[cfg(target_os = "macos")]
const THIS: &str = "this Mac";
#[cfg(not(target_os = "macos"))]
const THIS: &str = "this computer";

// Only what the platform verifier really consults: the keychain's trust settings on macOS, the
// system store (or `SSL_CERT_FILE`, which replaces it) on Linux, the certificate store on Windows.
#[cfg(target_vendor = "apple")]
const TRUST_PRIVATE_CA: &str = "For a private certificate authority (such as a proxy's internal one), add its root certificate to the System keychain as trusted: sudo security add-trusted-cert -d -r trustRoot -k /Library/Keychains/System.keychain <root.crt>. Otherwise give the hub a certificate from a public authority.";
#[cfg(all(unix, not(target_vendor = "apple")))]
const TRUST_PRIVATE_CA: &str = "For a private certificate authority (such as a proxy's internal one), add its root certificate to the system's trusted certificates (on Debian and Ubuntu: copy it to /usr/local/share/ca-certificates/ with a .crt name and run sudo update-ca-certificates), or point SSL_CERT_FILE at a PEM file that holds it, which replaces the system list for this program. Otherwise give the hub a certificate from a public authority.";
#[cfg(not(unix))]
const TRUST_PRIVATE_CA: &str = "For a private certificate authority (such as a proxy's internal one), add its root certificate to the system's Trusted Root Certification Authorities. Otherwise give the hub a certificate from a public authority.";

#[cfg(test)]
mod tests {
    use super::*;

    use rcgen::{
        BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer,
        KeyPair, KeyUsagePurpose, SanType,
    };
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
    use time::{Duration, OffsetDateTime};
    use tokio::io::AsyncWriteExt;
    use tokio::net::{TcpListener, TcpStream};

    struct Pki {
        root: CertificateDer<'static>,
        leaf: CertificateDer<'static>,
        key: Vec<u8>,
    }

    /// A private root and a leaf for `fleet.example.com`, valid from `from` to `until` days from
    /// now.
    fn pki(from: i64, until: i64) -> Pki {
        let now = OffsetDateTime::now_utc();
        let root_key = KeyPair::generate().unwrap();
        let mut root = CertificateParams::default();
        root.distinguished_name
            .push(DnType::CommonName, "Tether Test Private Root");
        root.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        root.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        root.not_before = now - Duration::days(30);
        root.not_after = now + Duration::days(30);
        let root_cert = root.self_signed(&root_key).unwrap();
        let issuer = Issuer::new(root, root_key);
        let key = KeyPair::generate().unwrap();
        let mut leaf = CertificateParams::default();
        leaf.distinguished_name
            .push(DnType::CommonName, "fleet.example.com");
        leaf.subject_alt_names = vec![SanType::DnsName("fleet.example.com".try_into().unwrap())];
        leaf.is_ca = IsCa::ExplicitNoCa;
        leaf.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        leaf.not_before = now + Duration::days(from);
        leaf.not_after = now + Duration::days(until);
        let leaf = leaf.signed_by(&key, &issuer).unwrap();
        Pki {
            root: root_cert.der().clone(),
            leaf: leaf.der().clone(),
            key: key.serialize_der(),
        }
    }

    /// Connects with the platform verifier (trusting `pki`'s root too when `trust_root`) to a
    /// server presenting `pki`'s leaf, as `name`, and returns the handshake's error.
    async fn handshake(pki: &Pki, name: &str, trust_root: bool) -> io::Error {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let server = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![pki.leaf.clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pki.key.clone())),
            )
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let serving = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            if let Ok(mut stream) = acceptor.accept(stream).await {
                let _ = stream.shutdown().await;
            }
        });
        let verifier = if trust_root {
            rustls_platform_verifier::Verifier::new_with_extra_roots(
                [pki.root.clone()],
                provider.clone(),
            )
        } else {
            rustls_platform_verifier::Verifier::new(provider.clone())
        }
        .unwrap();
        let connector = with_verifier(provider, Arc::new(verifier)).unwrap();
        let stream = TcpStream::connect(address).await.unwrap();
        let error = connector
            .connect(ServerName::try_from(name.to_owned()).unwrap(), stream)
            .await
            .expect_err("the handshake must fail");
        serving.abort();
        error
    }

    #[tokio::test]
    async fn tells_an_untrusted_authority_from_an_expired_certificate_and_a_wrong_name() {
        let valid = pki(-1, 30);
        let untrusted = handshake(&valid, "fleet.example.com", false).await;
        assert_eq!(
            CertificateProblem::of(&untrusted),
            Some(CertificateProblem::UntrustedIssuer),
            "{untrusted}"
        );
        let expired = handshake(&pki(-20, -10), "fleet.example.com", true).await;
        assert_eq!(
            CertificateProblem::of(&expired),
            Some(CertificateProblem::Expired),
            "{expired}"
        );
        let wrong = handshake(&valid, "other.example.com", true).await;
        assert_eq!(
            CertificateProblem::of(&wrong),
            Some(CertificateProblem::WrongName),
            "{wrong}"
        );
    }

    #[test]
    fn each_problem_says_what_to_do_and_never_to_skip_verification() {
        let host = "fleet.example.com";
        let sentences = [
            CertificateProblem::UntrustedIssuer,
            CertificateProblem::Expired,
            CertificateProblem::NotYetValid,
            CertificateProblem::WrongName,
            CertificateProblem::Revoked,
            CertificateProblem::Other,
        ]
        .map(|problem| problem.explain(host));
        for (index, sentence) in sentences.iter().enumerate() {
            assert!(sentence.contains(host), "{sentence}");
            for (other_index, other) in sentences.iter().enumerate() {
                assert!(index == other_index || sentence != other);
            }
            let lower = sentence.to_lowercase();
            for word in ["insecure", "skip", "disable", "--no-verify", "ignore"] {
                assert!(!lower.contains(word), "{sentence}");
            }
        }
        assert!(sentences[0].contains("root certificate"));
        #[cfg(target_os = "macos")]
        assert!(sentences[0].contains("security add-trusted-cert"));
        #[cfg(all(unix, not(target_vendor = "apple")))]
        assert!(sentences[0].contains("update-ca-certificates"));
        assert!(sentences[1].contains("Renew"));
    }

    #[test]
    fn a_computer_without_certificate_authorities_is_told_how_to_get_them() {
        // What the verifier answers when it finds none.
        let sentence = no_trust(&rustls::Error::General(
            "No CA certificates were loaded from the system".into(),
        ));
        if cfg!(all(unix, not(target_vendor = "apple"))) {
            assert!(sentence.contains("ca-certificates package"), "{sentence}");
            assert!(sentence.contains("SSL_CERT_FILE"), "{sentence}");
        } else {
            assert!(
                sentence.starts_with("Could not set up TLS on this "),
                "{sentence}"
            );
        }
    }

    #[test]
    fn other_handshake_failures_keep_their_own_words() {
        let error = io::Error::new(io::ErrorKind::ConnectionReset, "connection reset by peer");
        assert_eq!(CertificateProblem::of(&error), None);
        assert_eq!(
            describe_handshake_failure(&error, "fleet.example.com"),
            "The TLS handshake with fleet.example.com failed: connection reset by peer."
        );
    }
}
