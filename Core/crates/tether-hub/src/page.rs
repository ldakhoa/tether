use std::sync::LazyLock;

use http::header::{self, HeaderValue};
use http::{Response, StatusCode};

use crate::http::{Body, full};
use crate::webpage::PageFile;

const HTML: &str = include_str!("../web/fleet.html");

pub static SCRIPT: LazyLock<PageFile> = LazyLock::new(|| script(include_str!("../web/fleet.js")));
pub static ACCOUNT_SCRIPT: LazyLock<PageFile> =
    LazyLock::new(|| script(include_str!("../web/account.js")));
pub static LIBRARY_SCRIPT: LazyLock<PageFile> = LazyLock::new(|| {
    script(concat!(
        include_str!("../web/app-archive.js"),
        "\n",
        include_str!("../web/library.js")
    ))
});
pub static RUNS_SCRIPT: LazyLock<PageFile> = LazyLock::new(|| {
    script(concat!(
        include_str!("../web/flow-video.js"),
        "\n",
        include_str!("../web/runs.js")
    ))
});
pub static WATCH_SCRIPT: LazyLock<PageFile> =
    LazyLock::new(|| script(include_str!("../web/watch.js")));
pub static STYLE: LazyLock<PageFile> = LazyLock::new(|| {
    PageFile::built_in(
        include_bytes!("../web/fleet.css"),
        "text/css; charset=utf-8",
        true,
    )
});
/// A PNG is compressed already, so it has no gzip copy.
pub static ICON: LazyLock<PageFile> = LazyLock::new(|| {
    PageFile::built_in(include_bytes!("../web/fleet-icon.png"), "image/png", false)
});

fn script(text: &'static str) -> PageFile {
    PageFile::built_in(text.as_bytes(), "text/javascript; charset=utf-8", true)
}

fn file(text: impl Into<bytes::Bytes>, content_type: &'static str) -> Response<Body> {
    let mut response = Response::new(full(text));
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response
}

pub fn html(account: bool, page: Option<&crate::webpage::WebPage>) -> Response<Body> {
    let template = if account {
        // A proxy may cache scripts longer than the hub asks it to.
        static ACCOUNT_HTML: LazyLock<String> = LazyLock::new(|| {
            let version = ACCOUNT_SCRIPT.choose(&[]).etag.trim_matches('"');
            include_str!("../web/account.html")
                .replace("/account.js", &format!("/account.js?v={version}"))
        });
        ACCOUNT_HTML.as_str()
    } else {
        HTML
    };
    dashboard(template, page)
}

pub fn watch(page: Option<&crate::webpage::WebPage>) -> Response<Body> {
    dashboard(include_str!("../web/watch.html"), page)
}

fn dashboard(template: &'static str, page: Option<&crate::webpage::WebPage>) -> Response<Body> {
    let content_type = "text/html; charset=utf-8";
    if let Some(page) = page.filter(|page| {
        page.file("dashboard/ui.js").is_some() && page.file("dashboard/ui.css").is_some()
    }) {
        let theme = if page.file("dashboard/theme.js").is_some() {
            r#"<script src="/dashboard/theme.js"></script>"#
        } else {
            ""
        };
        let assets = "<link rel=\"stylesheet\" href=\"/dashboard/ui.css\">\n\
            <script type=\"module\" src=\"/dashboard/ui.js\"></script>\n</head>";
        let html = template.replacen("</head>", &format!("{theme}{assets}"), 1);
        return file(html, content_type);
    }
    file(template, content_type)
}

/// What a Mac's page address shows a browser that is not a member: a sign-in page when the fleet
/// has accounts (the sign-in may have ended), the invite instructions when it does not. Both lead
/// to the fleet page, which is where signing in or joining happens.
pub fn not_member(has_accounts: bool) -> Response<Body> {
    let (title, text, action) = if has_accounts {
        (
            "Sign In to See This Fleet",
            "Your sign-in in this browser has ended, or you have not signed in here yet. After \
             signing in, open the device again from Devices.",
            "Sign In",
        )
    } else {
        (
            "Join This Fleet",
            "Open the invite link you were given to join this fleet, then open the Mac from \
             Devices.",
            "Go to the Fleet Page",
        )
    };
    let mut response = file(
        format!(
            "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
             <meta name=\"color-scheme\" content=\"light dark\">\n\
             <title>{title} · Tether fleet</title>\n\
             <link rel=\"icon\" type=\"image/png\" href=\"/fleet-icon.png\">\n\
             <link rel=\"stylesheet\" href=\"/fleet.css\">\n</head>\n<body>\n<main>\n\
             <h1>{title}</h1>\n<p>{text}</p>\n<p><a class=\"primary\" href=\"/\">{action}</a></p>\n\
             </main>\n</body>\n</html>\n"
        ),
        "text/html; charset=utf-8",
    );
    *response.status_mut() = StatusCode::UNAUTHORIZED;
    response
}

/// What a browser that opens an address the hub does not have is shown, in place of the JSON that
/// programs get. It says what is missing and leads back to the fleet's Devices.
pub fn missing(what: Missing) -> Response<Body> {
    let (title, text) = match what {
        Missing::Mac => (
            "No such Mac",
            "There is no Mac by that name in this fleet. The link may be old, or the Mac may \
             have been removed.",
        ),
        Missing::Page => ("Page not found", "There is nothing at this address."),
        Missing::Reserved => (
            "Reserved for automation",
            "This Mac's devices are kept for agents and CI, so they do not open in a browser. \
             The person who runs that Mac can change this in how it joins the fleet.",
        ),
        Missing::NoBrowser => (
            "Not in a browser",
            "This is not a Mac, and only a Mac's devices can be used in a browser. Agents and CI \
             use the devices of this machine; you can watch one that they share.",
        ),
    };
    let mut response = file(
        format!(
            "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
             <meta name=\"color-scheme\" content=\"light dark\">\n\
             <title>{title} · Tether fleet</title>\n\
             <link rel=\"icon\" type=\"image/png\" href=\"/fleet-icon.png\">\n\
             <link rel=\"stylesheet\" href=\"/fleet.css\">\n</head>\n<body>\n<main>\n\
             <h1>{title}</h1>\n<p>{text}</p>\n<p><a href=\"/#macs\">Back to Devices</a></p>\n\
             </main>\n</body>\n</html>\n"
        ),
        "text/html; charset=utf-8",
    );
    *response.status_mut() = what.status();
    response
}

/// Why an address has no page to open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    /// The address names a Mac that the fleet does not have.
    Mac,
    /// Any other address.
    Page,
    /// The address names a Mac whose devices only automation uses.
    Reserved,
    /// The address names a machine that is not a Mac, which has no page to open.
    NoBrowser,
}

impl Missing {
    pub fn status(self) -> StatusCode {
        match self {
            Self::Mac | Self::Page => StatusCode::NOT_FOUND,
            Self::Reserved | Self::NoBrowser => StatusCode::FORBIDDEN,
        }
    }

    /// The same for a program, in one sentence.
    pub fn sentence(self) -> &'static str {
        match self {
            Self::Mac => "There is no Mac by that name in this fleet.",
            Self::Page => "Nothing here.",
            Self::Reserved => "This Mac is reserved for automation.",
            Self::NoBrowser => {
                "This machine is reserved for automation: only a Mac's devices can be used in a browser."
            }
        }
    }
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
