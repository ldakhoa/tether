//! Tether's root certificate and the per-host certificates it signs for interception.
//!
//! The root is an ECDSA P-256 CA kept in the data directory (`tether-ca.pem`, and
//! `tether-ca-key.pem` with mode 0600). Host certificates follow the rules Apple platforms
//! enforce for TLS servers: a subject alternative name, serverAuth extended key usage and a
//! validity under 398 days.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::net::IpAddr;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, SanType, SerialNumber,
};
use ring::rand::{SecureRandom, SystemRandom};
use rustls::crypto::CryptoProvider;
use rustls::sign::CertifiedKey;
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use time::OffsetDateTime;

use crate::Error;

const CERT_FILE: &str = "tether-ca.pem";
const KEY_FILE: &str = "tether-ca-key.pem";
/// Host certificates are minted again after this long, well inside their validity.
const LEAF_REFRESH: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// The root certificate and its cache of host certificates.
pub(crate) struct Authority {
    issuer: Issuer<'static, KeyPair>,
    cert_der: CertificateDer<'static>,
    cert_pem: String,
    cert_path: PathBuf,
    provider: Arc<CryptoProvider>,
    leaves: Mutex<HashMap<String, (Instant, Arc<CertifiedKey>)>>,
}

impl Authority {
    /// Loads the root from `dir`, creating it (and `dir`) when there is none or it is unusable.
    pub fn load_or_create(dir: &Path, provider: Arc<CryptoProvider>) -> Result<Self, Error> {
        fs::create_dir_all(dir).map_err(|e| Error::data_dir(dir, e))?;
        let cert_path = dir.join(CERT_FILE);
        let key_path = dir.join(KEY_FILE);
        if let Some(loaded) = Self::load(&cert_path, &key_path, &provider)? {
            return Ok(loaded);
        }
        Self::create(&cert_path, &key_path, provider)
    }

    fn load(
        cert_path: &Path,
        key_path: &Path,
        provider: &Arc<CryptoProvider>,
    ) -> Result<Option<Self>, Error> {
        let read = |path: &Path| match fs::read_to_string(path) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error::data_dir(path, e)),
        };
        let (Some(cert_pem), Some(key_pem)) = (read(cert_path)?, read(key_path)?) else {
            return Ok(None);
        };
        let Ok(key) = KeyPair::from_pem(&key_pem) else {
            return Ok(None);
        };
        let Some(cert_der) = rustls_pki_types::pem::PemObject::from_pem_slice(cert_pem.as_bytes())
            .ok()
            .map(|der: CertificateDer<'_>| der.into_owned())
        else {
            return Ok(None);
        };
        if !root_is_current(&cert_der, &key) {
            return Ok(None);
        }
        let Ok(issuer) = Issuer::from_ca_cert_der(&cert_der, key) else {
            return Ok(None);
        };
        Ok(Some(Self {
            issuer,
            cert_der,
            cert_pem,
            cert_path: cert_path.to_owned(),
            provider: Arc::clone(provider),
            leaves: Mutex::default(),
        }))
    }

    fn create(
        cert_path: &Path,
        key_path: &Path,
        provider: Arc<CryptoProvider>,
    ) -> Result<Self, Error> {
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).map_err(Error::cert)?;
        let now = OffsetDateTime::now_utc();
        let mut params = CertificateParams::default();
        let mut name = DistinguishedName::new();
        let tag = random_bytes::<2>();
        name.push(
            DnType::CommonName,
            format!(
                "Tether CA {}-{:02}-{:02} {:02X}{:02X}",
                now.year(),
                u8::from(now.month()),
                now.day(),
                tag[0],
                tag[1]
            ),
        );
        name.push(DnType::OrganizationName, "Tether");
        params.distinguished_name = name;
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::CrlSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        params.not_before = now - time::Duration::days(1);
        params.not_after = now + time::Duration::days(3650);
        params.serial_number = Some(random_serial());
        let cert = params.self_signed(&key).map_err(Error::cert)?;
        let cert_pem = cert.pem();

        write_file(key_path, key.serialize_pem().as_bytes(), 0o600)
            .map_err(|e| Error::data_dir(key_path, e))?;
        write_file(cert_path, cert_pem.as_bytes(), 0o644)
            .map_err(|e| Error::data_dir(cert_path, e))?;

        Ok(Self {
            issuer: Issuer::new(params, key),
            cert_der: cert.der().clone(),
            cert_pem,
            cert_path: cert_path.to_owned(),
            provider,
            leaves: Mutex::default(),
        })
    }

    /// The root certificate as a PEM file.
    pub fn cert_path(&self) -> &Path {
        &self.cert_path
    }

    pub fn cert_der(&self) -> &CertificateDer<'static> {
        &self.cert_der
    }

    pub fn cert_pem(&self) -> &str {
        &self.cert_pem
    }

    /// A certificate for `host` (a DNS name or an IP address) signed by the root, from the cache
    /// when there is a recent one.
    pub fn leaf(&self, host: &str) -> Result<Arc<CertifiedKey>, Error> {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let mut leaves = self.leaves.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((made, key)) = leaves.get(&host)
            && made.elapsed() < LEAF_REFRESH
        {
            return Ok(Arc::clone(key));
        }
        let key = Arc::new(self.mint(&host)?);
        leaves.insert(host, (Instant::now(), Arc::clone(&key)));
        Ok(key)
    }

    fn mint(&self, host: &str) -> Result<CertifiedKey, Error> {
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).map_err(Error::cert)?;
        let now = OffsetDateTime::now_utc();
        let mut params = CertificateParams::default();
        let san = match host.parse::<IpAddr>() {
            Ok(ip) => SanType::IpAddress(ip),
            Err(_) => SanType::DnsName(
                host.try_into()
                    .map_err(|_| Error::Certificate(format!("\"{host}\" is not a host name.")))?,
            ),
        };
        params.subject_alt_names = vec![san];
        let mut name = DistinguishedName::new();
        name.push(DnType::CommonName, host);
        name.push(DnType::OrganizationName, "Tether");
        params.distinguished_name = name;
        params.is_ca = IsCa::ExplicitNoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.not_before = now - time::Duration::days(1);
        params.not_after = now + time::Duration::days(365);
        params.serial_number = Some(random_serial());
        params.use_authority_key_identifier_extension = true;
        let cert = params.signed_by(&key, &self.issuer).map_err(Error::cert)?;
        let private = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let signing = self
            .provider
            .key_provider
            .load_private_key(private)
            .map_err(|e| Error::Certificate(e.to_string()))?;
        Ok(CertifiedKey::new(vec![cert.der().clone()], signing))
    }
}

/// True when the stored root matches its key and is valid for at least another month.
fn root_is_current(cert_der: &CertificateDer<'_>, key: &KeyPair) -> bool {
    let Ok((_, cert)) = x509_parser::parse_x509_certificate(cert_der) else {
        return false;
    };
    let in_a_month = OffsetDateTime::now_utc() + time::Duration::days(30);
    let not_after = cert.validity().not_after.to_datetime();
    let matches_key = cert.public_key().subject_public_key.data.as_ref() == key.public_key_raw();
    let is_ca = cert
        .basic_constraints()
        .ok()
        .flatten()
        .is_some_and(|bc| bc.value.ca);
    matches_key && is_ca && not_after > in_a_month
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    // The system generator does not fail on macOS; zeros would still give a usable serial.
    let _ = SystemRandom::new().fill(&mut bytes);
    bytes
}

/// A positive 128-bit serial number.
fn random_serial() -> SerialNumber {
    let mut bytes = random_bytes::<16>();
    bytes[0] &= 0x7f;
    bytes[0] |= 0x01;
    SerialNumber::from_slice(&bytes)
}

/// Writes a file whole with the given mode, replacing any old one.
fn write_file(path: &Path, contents: &[u8], mode: u32) -> io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)?;
        file.write_all(contents)?;
        file.sync_all()?;
    }
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use x509_parser::extensions::{GeneralName, ParsedExtension};

    fn provider() -> Arc<CryptoProvider> {
        Arc::new(rustls::crypto::ring::default_provider())
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tether-net-ca-{name}-{}-{}",
            std::process::id(),
            u32::from_be_bytes(random_bytes::<4>())
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn root_is_created_once_and_reloaded() {
        let dir = temp_dir("reload");
        let first = Authority::load_or_create(&dir, provider()).unwrap();
        let mode = fs::metadata(dir.join(KEY_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let second = Authority::load_or_create(&dir, provider()).unwrap();
        assert_eq!(first.cert_der(), second.cert_der());

        let (_, root) = x509_parser::parse_x509_certificate(first.cert_der()).unwrap();
        assert!(root.basic_constraints().unwrap().unwrap().value.ca);
        assert_eq!(
            root.public_key().algorithm.algorithm,
            x509_parser::oid_registry::OID_KEY_TYPE_EC_PUBLIC_KEY
        );
        // Leaves from the reloaded root chain to the same certificate.
        let leaf = second.leaf("example.com").unwrap();
        let (_, leaf) = x509_parser::parse_x509_certificate(&leaf.cert[0]).unwrap();
        leaf.verify_signature(Some(root.public_key())).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn leaves_meet_apple_rules() {
        let dir = temp_dir("leaf");
        let ca = Authority::load_or_create(&dir, provider()).unwrap();
        let (_, root) = x509_parser::parse_x509_certificate(ca.cert_der()).unwrap();
        for host in ["api.example.com", "192.168.1.20", "::1"] {
            let key = ca.leaf(host).unwrap();
            let (_, cert) = x509_parser::parse_x509_certificate(&key.cert[0]).unwrap();
            cert.verify_signature(Some(root.public_key())).unwrap();
            let validity = cert.validity();
            let span = validity.not_after.timestamp() - validity.not_before.timestamp();
            assert!(span < 398 * 86_400, "validity {span}s");
            let now = OffsetDateTime::now_utc().unix_timestamp();
            assert!(validity.not_before.timestamp() <= now - 86_000);
            assert!(!cert.basic_constraints().unwrap().unwrap().value.ca);
            assert!(
                cert.extended_key_usage()
                    .unwrap()
                    .unwrap()
                    .value
                    .server_auth
            );
            assert!(cert.raw_serial().len() >= 16);
            let sans: Vec<String> = cert
                .extensions()
                .iter()
                .filter_map(|ext| match ext.parsed_extension() {
                    ParsedExtension::SubjectAlternativeName(san) => Some(san),
                    _ => None,
                })
                .flat_map(|san| san.general_names.iter())
                .map(|name| match name {
                    GeneralName::DNSName(dns) => dns.to_string(),
                    GeneralName::IPAddress(bytes) => match bytes.len() {
                        4 => IpAddr::from(<[u8; 4]>::try_from(*bytes).unwrap()).to_string(),
                        _ => IpAddr::from(<[u8; 16]>::try_from(*bytes).unwrap()).to_string(),
                    },
                    other => format!("{other:?}"),
                })
                .collect();
            assert_eq!(sans, vec![host.to_owned()]);
        }
        // Cached: the same host gives the same certificate.
        assert_eq!(
            ca.leaf("api.example.com").unwrap().cert[0],
            ca.leaf("API.example.com.").unwrap().cert[0]
        );
        assert_ne!(
            ca.leaf("a.example.com").unwrap().cert[0],
            ca.leaf("b.example.com").unwrap().cert[0]
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
