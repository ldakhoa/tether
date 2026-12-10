//! Web views on a simulator, for the `list_webviews`, `inspect_webview_element`,
//! `get_webview_html`, `get_webview_console` and `evaluate_webview_js` tools.
//!
//! The host (Swift's `TetherWebInspector`) talks to the simulator's web inspector service: it
//! lists Safari tabs and inspectable app web views, attaches to one, reads or evaluates, and
//! closes the session again. It also finds where the web view is on the screen, so an element's
//! rectangle in the page becomes a point to tap. This module holds what the tools need from it,
//! in plain data; the tools in `tools::webview` decide what to ask and word what comes back.

use std::fmt;

use async_trait::async_trait;

/// One inspectable page: a Safari tab or an app's web view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebPage {
    /// What to pass as `page`: `<application id>/<page id>`, such as `PID:812/1`.
    pub id: String,
    /// `page` for a Safari tab or an app's `WKWebView`; `web` for the older page type.
    pub kind: String,
    pub title: String,
    pub url: String,
    pub app_name: Option<String>,
    pub bundle_id: Option<String>,
    /// Another inspector is attached to it.
    pub in_use: bool,
}

impl WebPage {
    /// "Safari", "Fixture (dev.example.Fixture)" or the bundle id: whichever the page's app has.
    pub fn app_display(&self) -> Option<String> {
        match (&self.app_name, &self.bundle_id) {
            (Some(name), Some(id)) if name != id => Some(format!("{name} ({id})")),
            (_, Some(id)) => Some(id.clone()),
            (Some(name), None) => Some(name.clone()),
            (None, None) => None,
        }
    }
}

/// An app connected to the web inspector service, with its web views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebApp {
    pub name: Option<String>,
    pub bundle_id: Option<String>,
    /// Frontmost.
    pub foreground: bool,
    pub pages: Vec<WebPage>,
    /// The app did not list its pages in time.
    pub listing_timed_out: bool,
}

/// Why a listing has no web views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebEmpty {
    /// No app is active: neither Safari nor an app with a web view is running.
    NoApplications,
    /// These apps are connected but list no pages: their web views are not inspectable, or
    /// nothing has loaded yet.
    NoInspectablePages { apps: Vec<String> },
}

/// Every inspectable web view on a device, by app.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WebListing {
    pub apps: Vec<WebApp>,
    /// Set when there are no web views at all.
    pub empty: Option<WebEmpty>,
}

impl WebListing {
    pub fn pages(&self) -> impl Iterator<Item = &WebPage> {
        self.apps.iter().flat_map(|app| app.pages.iter())
    }
}

/// A rectangle, in CSS pixels of the page or points of the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WebRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WebPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebAttribute {
    pub name: String,
    pub value: String,
}

/// The page's visible area, in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WebViewport {
    pub width: f64,
    pub height: f64,
    pub scroll_x: f64,
    pub scroll_y: f64,
}

/// The first element a selector matches.
#[derive(Debug, Clone, PartialEq)]
pub struct WebElement {
    pub page: WebPage,
    /// Upper case for HTML elements, as the page names them (`BUTTON`).
    pub tag: String,
    pub attributes: Vec<WebAttribute>,
    /// The visible text, trimmed and cut by the host.
    pub text: String,
    /// The border box in CSS pixels relative to the viewport's top left.
    pub rect: WebRect,
    pub viewport: WebViewport,
    /// How many elements the selector matches.
    pub matches: u32,
    /// Whether any part of the element is inside the viewport.
    pub in_view: bool,
    /// The web view on the screen, in points, when the accessibility tree showed it.
    pub web_view_frame: Option<WebRect>,
    /// The element on the screen, in points, when the web view's frame is known.
    pub screen_rect: Option<WebRect>,
    /// Where to tap the element, in points: the centre of its visible part.
    pub tap_point: Option<WebPoint>,
    /// A CSS selector that finds the element again, when it was asked for by a point.
    pub selector: Option<String>,
}

/// The outer HTML of an element or the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebHtml {
    pub page: WebPage,
    pub html: String,
    /// With a selector: how many elements it matches. Zero without one.
    pub matches: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebConsoleMessage {
    /// `log`, `info`, `warning`, `error`, `debug`.
    pub level: String,
    /// `console-api`, `javascript`, `network`, `security`…
    pub source: String,
    pub text: String,
    pub url: Option<String>,
    pub line: Option<u32>,
    pub repeat_count: u32,
}

/// The console messages a page logged, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebConsole {
    pub page: WebPage,
    pub messages: Vec<WebConsoleMessage>,
}

/// What evaluating a script gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebEvaluation {
    pub page: WebPage,
    /// `undefined`, `object`, `string`, `number`, `boolean`, `function`…
    pub js_type: String,
    /// `null`, `array`, `node`, `error`… for objects.
    pub subtype: Option<String>,
    /// The result as JSON text, when it could be returned by value.
    pub value_json: Option<String>,
    /// A text rendering: the exception when `thrown`, a class name for objects.
    pub description: Option<String>,
    pub thrown: bool,
}

/// Why a web view could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebError {
    /// Not a simulator, or not a device the host can reach.
    Unsupported(String),
    /// The simulator is not booted, or has no web inspector service.
    ServiceUnavailable(String),
    /// The device has no inspectable web view at all.
    NoWebViews(WebEmpty),
    /// `page` was not given and the device has more than one web view.
    PageNeeded(Vec<WebPage>),
    /// `page` names none of the device's pages.
    PageNotFound {
        query: String,
        pages: Vec<WebPage>,
    },
    ElementNotFound(String),
    /// The point asked about is outside the web view, or no element is there.
    NothingAtPoint,
    /// Where the web view is on the screen is not known, so a point cannot be placed in the page.
    FrameNotFound,
    TimedOut(String),
    /// The page took the command and never answered: its web content process crashed, hung or
    /// was suspended.
    PageNotAnswering,
    /// The page went away while attached.
    PageClosed,
    /// The connection to the service closed.
    Disconnected,
    /// The page answered a command with an error, as the host words it.
    Inspector(String),
    /// Anything else, as the host words it for the agent.
    Failed(String),
    Cancelled,
}

impl fmt::Display for WebError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(message)
            | Self::ServiceUnavailable(message)
            | Self::Inspector(message)
            | Self::Failed(message) => f.write_str(message),
            Self::NoWebViews(_) => f.write_str("There are no inspectable web views."),
            Self::PageNeeded(pages) => {
                write!(f, "{} inspectable pages; pass one as page.", pages.len())
            }
            Self::PageNotFound { query, .. } => write!(f, "No inspectable page matches {query}."),
            Self::ElementNotFound(selector) => write!(f, "No element matches {selector}."),
            Self::NothingAtPoint => f.write_str("No element of the web view is at that point."),
            Self::FrameNotFound => f.write_str("The web view was not found on the screen."),
            Self::TimedOut(what) => write!(f, "Timed out waiting for {what}."),
            Self::PageNotAnswering => f.write_str("The page did not answer."),
            Self::PageClosed => f.write_str("The page closed while attached."),
            Self::Disconnected => f.write_str("The connection to the web inspector closed."),
            Self::Cancelled => f.write_str("Cancelled."),
        }
    }
}

impl std::error::Error for WebError {}

pub type WebResult<T> = Result<T, WebError>;

/// Reads web views on a simulator. Every call attaches to a page, does its work and detaches.
///
/// `page` is what an agent passed: an id from the listing, a page number, an app's bundle id,
/// or part of a page's URL or title. `None` means the device's only web view; the host answers
/// `NoWebViews` or `PageNeeded` when that does not pick one.
#[async_trait]
pub trait WebInspectorHost: Send + Sync {
    async fn listing(&self, device_id: &str) -> WebResult<WebListing>;

    /// The first element matching `selector`, with how many match and where to tap it.
    async fn element(
        &self,
        device_id: &str,
        page: Option<&str>,
        selector: &str,
    ) -> WebResult<WebElement>;

    /// The element drawn at `x`, `y` of the screen (in the device's points), with a selector
    /// that finds it again.
    async fn element_at(
        &self,
        device_id: &str,
        page: Option<&str>,
        x: f64,
        y: f64,
    ) -> WebResult<WebElement>;

    /// The outer HTML of the first match of `selector`, or of the document.
    async fn html(
        &self,
        device_id: &str,
        page: Option<&str>,
        selector: Option<&str>,
    ) -> WebResult<WebHtml>;

    /// The messages the page logged, oldest first.
    async fn console(&self, device_id: &str, page: Option<&str>) -> WebResult<WebConsole>;

    /// Evaluates `expression` in the page's main frame and returns the result by value.
    async fn evaluate(
        &self,
        device_id: &str,
        page: Option<&str>,
        expression: &str,
    ) -> WebResult<WebEvaluation>;
}

#[cfg(any(test, feature = "testing"))]
// A test double: its helpers return the same errors the trait does, and the size does not matter.
#[allow(clippy::result_large_err)]
pub mod fake {
    //! A scripted [`WebInspectorHost`].

    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    /// One call that reached the host.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Call {
        pub device_id: String,
        pub operation: &'static str,
        pub page: Option<String>,
        /// The selector or expression, when the operation has one.
        pub argument: Option<String>,
    }

    #[derive(Default)]
    struct State {
        listings: HashMap<String, WebListing>,
        elements: HashMap<String, WebElement>,
        html: HashMap<String, (String, u32)>,
        console: HashMap<String, Vec<WebConsoleMessage>>,
        evaluations: HashMap<String, WebEvaluation>,
        failure: Option<WebError>,
        calls: Vec<Call>,
    }

    #[derive(Default)]
    pub struct FakeWebInspectorHost {
        state: Mutex<State>,
    }

    impl FakeWebInspectorHost {
        fn state(&self) -> std::sync::MutexGuard<'_, State> {
            self.state.lock().unwrap_or_else(|p| p.into_inner())
        }

        /// What `device_id` lists.
        pub fn list(&self, device_id: &str, listing: WebListing) {
            self.state().listings.insert(device_id.into(), listing);
        }

        /// The element the selector finds on any page. For `element_at`, the point as "x,y".
        pub fn element_for(&self, selector: &str, element: WebElement) {
            self.state().elements.insert(selector.into(), element);
        }

        /// The HTML the selector (`""` for the document) gives, with its match count.
        pub fn html_for(&self, selector: &str, html: &str, matches: u32) {
            self.state()
                .html
                .insert(selector.into(), (html.into(), matches));
        }

        pub fn console_of(&self, device_id: &str, messages: Vec<WebConsoleMessage>) {
            self.state().console.insert(device_id.into(), messages);
        }

        /// What an expression evaluates to.
        pub fn evaluation_for(&self, expression: &str, evaluation: WebEvaluation) {
            self.state()
                .evaluations
                .insert(expression.into(), evaluation);
        }

        /// Every call fails with `error` until cleared with `None`.
        pub fn fail(&self, error: Option<WebError>) {
            self.state().failure = error;
        }

        pub fn calls(&self) -> Vec<Call> {
            self.state().calls.clone()
        }

        fn begin(
            &self,
            device_id: &str,
            operation: &'static str,
            page: Option<&str>,
            argument: Option<&str>,
        ) -> WebResult<WebPage> {
            let mut state = self.state();
            state.calls.push(Call {
                device_id: device_id.into(),
                operation,
                page: page.map(Into::into),
                argument: argument.map(Into::into),
            });
            if let Some(error) = state.failure.clone() {
                return Err(error);
            }
            let listing = state.listings.get(device_id).cloned().unwrap_or_default();
            let pages: Vec<WebPage> = listing.pages().cloned().collect();
            match page {
                None => match pages.as_slice() {
                    [] => Err(WebError::NoWebViews(
                        listing.empty.unwrap_or(WebEmpty::NoApplications),
                    )),
                    [only] => Ok(only.clone()),
                    _ => Err(WebError::PageNeeded(pages)),
                },
                Some(query) => pages
                    .iter()
                    .find(|p| p.id == query || p.url.contains(query) || p.title.contains(query))
                    .cloned()
                    .ok_or_else(|| WebError::PageNotFound {
                        query: query.into(),
                        pages,
                    }),
            }
        }
    }

    #[async_trait]
    impl WebInspectorHost for FakeWebInspectorHost {
        async fn listing(&self, device_id: &str) -> WebResult<WebListing> {
            let mut state = self.state();
            state.calls.push(Call {
                device_id: device_id.into(),
                operation: "listing",
                page: None,
                argument: None,
            });
            if let Some(error) = state.failure.clone() {
                return Err(error);
            }
            Ok(state.listings.get(device_id).cloned().unwrap_or_default())
        }

        async fn element(
            &self,
            device_id: &str,
            page: Option<&str>,
            selector: &str,
        ) -> WebResult<WebElement> {
            let found = self.begin(device_id, "element", page, Some(selector))?;
            let mut element = self
                .state()
                .elements
                .get(selector)
                .cloned()
                .ok_or_else(|| WebError::ElementNotFound(selector.into()))?;
            element.page = found;
            Ok(element)
        }

        async fn element_at(
            &self,
            device_id: &str,
            page: Option<&str>,
            x: f64,
            y: f64,
        ) -> WebResult<WebElement> {
            let point = format!("{x},{y}");
            let found = self.begin(device_id, "element_at", page, Some(&point))?;
            let mut element = self
                .state()
                .elements
                .get(&point)
                .cloned()
                .ok_or(WebError::NothingAtPoint)?;
            element.page = found;
            Ok(element)
        }

        async fn html(
            &self,
            device_id: &str,
            page: Option<&str>,
            selector: Option<&str>,
        ) -> WebResult<WebHtml> {
            let found = self.begin(device_id, "html", page, selector)?;
            let (html, matches) = self
                .state()
                .html
                .get(selector.unwrap_or(""))
                .cloned()
                .ok_or_else(|| WebError::ElementNotFound(selector.unwrap_or("").into()))?;
            Ok(WebHtml {
                page: found,
                html,
                matches,
            })
        }

        async fn console(&self, device_id: &str, page: Option<&str>) -> WebResult<WebConsole> {
            let found = self.begin(device_id, "console", page, None)?;
            let messages = self
                .state()
                .console
                .get(device_id)
                .cloned()
                .unwrap_or_default();
            Ok(WebConsole {
                page: found,
                messages,
            })
        }

        async fn evaluate(
            &self,
            device_id: &str,
            page: Option<&str>,
            expression: &str,
        ) -> WebResult<WebEvaluation> {
            let found = self.begin(device_id, "evaluate", page, Some(expression))?;
            let mut evaluation = self
                .state()
                .evaluations
                .get(expression)
                .cloned()
                .unwrap_or_else(|| WebEvaluation {
                    page: found.clone(),
                    js_type: "undefined".into(),
                    subtype: None,
                    value_json: None,
                    description: None,
                    thrown: false,
                });
            evaluation.page = found;
            Ok(evaluation)
        }
    }
}
