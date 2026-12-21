//! Outbound HTTPS for webhooks and build imports. Each connection uses only
//! the addresses we just checked, with the original DNS name for TLS.
use std::net::IpAddr;
use std::sync::Arc;

use rustls::{ClientConfig, pki_types::ServerName};
use tokio::net::{TcpStream, lookup_host};
use tokio_rustls::{TlsConnector, client::TlsStream};

pub(crate) fn domain(host: &str) -> bool {
    let Some((_, domain)) = host.rsplit_once('.') else {
        return false;
    };
    !(host.len() > 253
        || matches!(domain, "localhost" | "local" | "internal" | "arpa")
        || !domain.bytes().all(|byte| byte.is_ascii_lowercase())
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        }))
}

pub(crate) fn connector() -> Result<TlsConnector, rustls::Error> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = rustls_platform_verifier::Verifier::new(provider.clone())?;
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

pub(crate) fn public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => {
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && !matches!(
                    ip.octets(),
                    [0 | 224..=255, ..]
                        | [100, 64..=127, ..]
                        | [192, 0, 0, _]
                        | [192, 88, 99, _]
                        | [198, 18..=19, ..]
                )
        }
        IpAddr::V6(ip) => {
            matches!(ip.segments()[0], 0x2000..=0x3fff)
                && !matches!(
                    ip.segments(),
                    [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..] | [0x3fff, 0..=0xfff, ..]
                )
        }
    }
}

pub(crate) enum Failure {
    Blocked,
    Unavailable,
}

pub(crate) async fn connect(
    tls: &TlsConnector,
    host: &str,
) -> Result<TlsStream<TcpStream>, Failure> {
    if !domain(host) {
        return Err(Failure::Blocked);
    }
    let name = ServerName::try_from(host.to_owned()).map_err(|_| Failure::Blocked)?;
    let addresses: Vec<_> = lookup_host((format!("{host}.").as_str(), 443))
        .await
        .map_err(|_| Failure::Unavailable)?
        .collect();
    if addresses.iter().any(|address| !public(address.ip())) {
        return Err(Failure::Blocked);
    }
    let socket = TcpStream::connect(addresses.as_slice())
        .await
        .map_err(|_| Failure::Unavailable)?;
    tls.connect(name, socket)
        .await
        .map_err(|_| Failure::Unavailable)
}
