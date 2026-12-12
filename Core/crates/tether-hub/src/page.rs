//! The fleet page: plain HTML, CSS and JavaScript built into the binary.

use http::header::{self, HeaderValue};
use http::{Response, StatusCode};

use crate::http::{Body, full};

const HTML: &str = include_str!("../web/fleet.html");
const SCRIPT: &str = include_str!("../web/fleet.js");
const STYLE: &str = include_str!("../web/fleet.css");

fn file(text: &'static str, content_type: &'static str) -> Response<Body> {
    let mut response = Response::new(full(text));
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response
}

pub fn html() -> Response<Body> {
    file(HTML, "text/html; charset=utf-8")
}

pub fn script() -> Response<Body> {
    file(SCRIPT, "text/javascript; charset=utf-8")
}

pub fn style() -> Response<Body> {
    file(STYLE, "text/css; charset=utf-8")
}

/// What a Mac's page address shows a browser that has not joined.
pub fn not_member() -> Response<Body> {
    let mut response = file(
        "<!doctype html><meta charset=utf-8><title>Tether fleet</title>\
         <p>Open the invite link you were given to join this fleet, then open the Mac from the \
         <a href=\"/\">fleet page</a>.</p>\n",
        "text/html; charset=utf-8",
    );
    *response.status_mut() = StatusCode::UNAUTHORIZED;
    response
}

/// What a Mac's address shows when the hub was started without the browser page.
pub fn without_page() -> Response<Body> {
    let mut response = file(
        "<!doctype html><meta charset=utf-8><title>Tether fleet</title>\
         <p>This hub was started without Tether's browser page, so it cannot open a Mac. \
         Whoever runs the hub can build the page with <code>make standalone-web</code> in a \
         checkout of Tether and start the hub with \
         <code>--web-root build/standalone/web</code>.</p>\
         <p><a href=\"/\">Back to the fleet</a></p>\n",
        "text/html; charset=utf-8",
    );
    *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
    response
}
