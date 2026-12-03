//! The page a device sees when it opens the proxy's address directly: how to install and trust
//! Tether's root certificate, and the certificate itself. None of it is recorded.

use http::header::{self, HeaderValue};
use http::{Method, Response, StatusCode};

use crate::proxy::Conn;
use crate::proxy::body::{ProxyBody, empty, full};

const PAGE: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Tether certificate</title>
<style>
  :root { color-scheme: light dark; }
  body { font: 17px/1.45 -apple-system, system-ui, sans-serif; margin: 0 auto; max-width: 34rem; padding: 24px 16px; }
  h1 { font-size: 1.5rem; margin: 0 0 .5rem; }
  a.button { display: block; text-align: center; padding: 14px; border-radius: 12px; background: #0a84ff; color: #fff; text-decoration: none; font-weight: 600; margin: 1.25rem 0; }
  ol { padding-left: 1.25rem; }
  li { margin: .4rem 0; }
  small { opacity: .7; }
</style>
</head>
<body>
<h1>Tether network capture</h1>
<p>This device sends its traffic through Tether on your Mac. To let Tether read HTTPS, install and trust Tether's certificate.</p>
<a class="button" href="/tether-ca.cer">Download certificate</a>
<ol>
  <li>Tap <b>Allow</b> to download the profile.</li>
  <li>Open <b>Settings → General → VPN &amp; Device Management</b>, choose <b>Tether CA</b> and install it.</li>
  <li>Open <b>Settings → General → About → Certificate Trust Settings</b> and turn on full trust for <b>Tether CA</b>.</li>
</ol>
<p><small>The certificate stays on this device until you remove it. <a href="/tether-ca.pem">PEM version</a></small></p>
</body>
</html>
"#;

/// Answers an origin-form request (`GET /`) made straight to the proxy port.
pub(crate) fn serve(
    conn: &Conn,
    req: &http::Request<hyper::body::Incoming>,
) -> Response<ProxyBody> {
    let head = req.method() == Method::HEAD;
    if req.method() != Method::GET && !head {
        return plain(
            StatusCode::METHOD_NOT_ALLOWED,
            "Only GET is served here.",
            head,
        );
    }
    let (content_type, disposition, body): (&str, Option<&str>, Vec<u8>) = match req.uri().path() {
        "/" | "/index.html" => ("text/html; charset=utf-8", None, PAGE.as_bytes().to_vec()),
        "/tether-ca.cer" | "/tether-ca.pem" => {
            let authority = match conn.inner.authority() {
                Ok(authority) => authority,
                Err(e) => return plain(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string(), head),
            };
            if !head {
                conn.device.downloaded_certificate();
            }
            if req.uri().path() == "/tether-ca.cer" {
                (
                    "application/x-x509-ca-cert",
                    Some("attachment; filename=\"tether-ca.cer\""),
                    authority.cert_der().to_vec(),
                )
            } else {
                (
                    "application/x-pem-file",
                    Some("attachment; filename=\"tether-ca.pem\""),
                    authority.cert_pem().as_bytes().to_vec(),
                )
            }
        }
        _ => {
            return plain(
                StatusCode::NOT_FOUND,
                "Not found. Open / for the certificate.",
                head,
            );
        }
    };
    let length = body.len();
    let mut response = Response::new(if head { empty() } else { full(body) });
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some(disposition) = disposition {
        headers.insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_static(disposition),
        );
    }
    response
}

fn plain(status: StatusCode, text: &str, head: bool) -> Response<ProxyBody> {
    let body = format!("{text}\n");
    let length = body.len();
    let mut response = Response::new(if head { empty() } else { full(body) });
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    response
}
