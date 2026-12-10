//! A simulator's web views: the foreign trait Swift's `WebInspectorAdapter` implements, its
//! records, and the adapter that makes it a `tether-core` `WebInspectorHost`.
//!
//! Listing, attaching and reading live in Swift (`TetherWebInspector`); Rust gets plain records
//! and decides what the web view tools do with them.

use std::sync::Arc;

use async_trait::async_trait;
use tether_core::webinspector::*;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWebPage {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub url: String,
    pub app_name: Option<String>,
    pub bundle_id: Option<String>,
    pub in_use: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWebApp {
    pub name: Option<String>,
    pub bundle_id: Option<String>,
    pub foreground: bool,
    pub pages: Vec<FfiWebPage>,
    pub listing_timed_out: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiWebEmpty {
    NoApplications,
    NoInspectablePages { apps: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWebListing {
    pub apps: Vec<FfiWebApp>,
    pub empty: Option<FfiWebEmpty>,
}

#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FfiWebRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FfiWebPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWebAttribute {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FfiWebViewport {
    pub width: f64,
    pub height: f64,
    pub scroll_x: f64,
    pub scroll_y: f64,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiWebElement {
    pub page: FfiWebPage,
    pub tag: String,
    pub attributes: Vec<FfiWebAttribute>,
    pub text: String,
    pub rect: FfiWebRect,
    pub viewport: FfiWebViewport,
    pub matches: u32,
    pub in_view: bool,
    pub web_view_frame: Option<FfiWebRect>,
    pub screen_rect: Option<FfiWebRect>,
    pub tap_point: Option<FfiWebPoint>,
    /// A selector for the element, when it was asked for by a point.
    pub selector: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWebHtml {
    pub page: FfiWebPage,
    pub html: String,
    pub matches: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWebConsoleMessage {
    pub level: String,
    pub source: String,
    pub text: String,
    pub url: Option<String>,
    pub line: Option<u32>,
    pub repeat_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWebConsole {
    pub page: FfiWebPage,
    pub messages: Vec<FfiWebConsoleMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWebEvaluation {
    pub page: FfiWebPage,
    pub js_type: String,
    pub subtype: Option<String>,
    pub value_json: Option<String>,
    pub description: Option<String>,
    pub thrown: bool,
}

/// Mirrors `tether-core`'s `WebError`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiWebError {
    #[error("{message}")]
    Unsupported { message: String },
    #[error("{message}")]
    ServiceUnavailable { message: String },
    #[error("There are no inspectable web views.")]
    NoWebViews { empty: FfiWebEmpty },
    #[error("More than one inspectable page; pass one as page.")]
    PageNeeded { pages: Vec<FfiWebPage> },
    #[error("No inspectable page matches {query}.")]
    PageNotFound {
        query: String,
        pages: Vec<FfiWebPage>,
    },
    #[error("No element matches {selector}.")]
    ElementNotFound { selector: String },
    #[error("No element of the web view is at that point.")]
    NothingAtPoint,
    #[error("The web view was not found on the screen.")]
    FrameNotFound,
    #[error("Timed out waiting for {what}.")]
    TimedOut { what: String },
    #[error("The page did not answer.")]
    PageNotAnswering,
    #[error("The page closed while attached.")]
    PageClosed,
    #[error("The connection to the web inspector closed.")]
    Disconnected,
    #[error("{message}")]
    Inspector { message: String },
    #[error("{message}")]
    Failed { message: String },
    #[error("Cancelled.")]
    Cancelled,
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiWebError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed {
            message: format!(
                "The web inspector host failed unexpectedly: {}",
                error.reason
            ),
        }
    }
}

/// Lists and reads web views, implemented in Swift over `TetherWebInspector`'s client. `page` is
/// what the agent passed; `None` means the device's only web view.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiWebInspectorHost: Send + Sync {
    async fn listing(&self, device_id: String) -> Result<FfiWebListing, FfiWebError>;
    async fn element(
        &self,
        device_id: String,
        page: Option<String>,
        selector: String,
    ) -> Result<FfiWebElement, FfiWebError>;
    async fn element_at(
        &self,
        device_id: String,
        page: Option<String>,
        x: f64,
        y: f64,
    ) -> Result<FfiWebElement, FfiWebError>;
    async fn html(
        &self,
        device_id: String,
        page: Option<String>,
        selector: Option<String>,
    ) -> Result<FfiWebHtml, FfiWebError>;
    async fn console(
        &self,
        device_id: String,
        page: Option<String>,
    ) -> Result<FfiWebConsole, FfiWebError>;
    async fn evaluate(
        &self,
        device_id: String,
        page: Option<String>,
        expression: String,
    ) -> Result<FfiWebEvaluation, FfiWebError>;
}

// MARK: Conversions

impl From<FfiWebPage> for WebPage {
    fn from(p: FfiWebPage) -> Self {
        Self {
            id: p.id,
            kind: p.kind,
            title: p.title,
            url: p.url,
            app_name: p.app_name,
            bundle_id: p.bundle_id,
            in_use: p.in_use,
        }
    }
}

impl From<FfiWebEmpty> for WebEmpty {
    fn from(e: FfiWebEmpty) -> Self {
        match e {
            FfiWebEmpty::NoApplications => Self::NoApplications,
            FfiWebEmpty::NoInspectablePages { apps } => Self::NoInspectablePages { apps },
        }
    }
}

impl From<FfiWebApp> for WebApp {
    fn from(a: FfiWebApp) -> Self {
        Self {
            name: a.name,
            bundle_id: a.bundle_id,
            foreground: a.foreground,
            pages: a.pages.into_iter().map(Into::into).collect(),
            listing_timed_out: a.listing_timed_out,
        }
    }
}

impl From<FfiWebListing> for WebListing {
    fn from(l: FfiWebListing) -> Self {
        Self {
            apps: l.apps.into_iter().map(Into::into).collect(),
            empty: l.empty.map(Into::into),
        }
    }
}

impl From<FfiWebRect> for WebRect {
    fn from(r: FfiWebRect) -> Self {
        Self {
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
        }
    }
}

impl From<FfiWebPoint> for WebPoint {
    fn from(p: FfiWebPoint) -> Self {
        Self { x: p.x, y: p.y }
    }
}

impl From<FfiWebElement> for WebElement {
    fn from(e: FfiWebElement) -> Self {
        Self {
            page: e.page.into(),
            tag: e.tag,
            attributes: e
                .attributes
                .into_iter()
                .map(|a| WebAttribute {
                    name: a.name,
                    value: a.value,
                })
                .collect(),
            text: e.text,
            rect: e.rect.into(),
            viewport: WebViewport {
                width: e.viewport.width,
                height: e.viewport.height,
                scroll_x: e.viewport.scroll_x,
                scroll_y: e.viewport.scroll_y,
            },
            matches: e.matches,
            in_view: e.in_view,
            web_view_frame: e.web_view_frame.map(Into::into),
            screen_rect: e.screen_rect.map(Into::into),
            tap_point: e.tap_point.map(Into::into),
            selector: e.selector,
        }
    }
}

impl From<FfiWebHtml> for WebHtml {
    fn from(h: FfiWebHtml) -> Self {
        Self {
            page: h.page.into(),
            html: h.html,
            matches: h.matches,
        }
    }
}

impl From<FfiWebConsole> for WebConsole {
    fn from(c: FfiWebConsole) -> Self {
        Self {
            page: c.page.into(),
            messages: c
                .messages
                .into_iter()
                .map(|m| WebConsoleMessage {
                    level: m.level,
                    source: m.source,
                    text: m.text,
                    url: m.url,
                    line: m.line,
                    repeat_count: m.repeat_count,
                })
                .collect(),
        }
    }
}

impl From<FfiWebEvaluation> for WebEvaluation {
    fn from(e: FfiWebEvaluation) -> Self {
        Self {
            page: e.page.into(),
            js_type: e.js_type,
            subtype: e.subtype,
            value_json: e.value_json,
            description: e.description,
            thrown: e.thrown,
        }
    }
}

impl From<FfiWebError> for WebError {
    fn from(e: FfiWebError) -> Self {
        match e {
            FfiWebError::Unsupported { message } => Self::Unsupported(message),
            FfiWebError::ServiceUnavailable { message } => Self::ServiceUnavailable(message),
            FfiWebError::NoWebViews { empty } => Self::NoWebViews(empty.into()),
            FfiWebError::PageNeeded { pages } => {
                Self::PageNeeded(pages.into_iter().map(Into::into).collect())
            }
            FfiWebError::PageNotFound { query, pages } => Self::PageNotFound {
                query,
                pages: pages.into_iter().map(Into::into).collect(),
            },
            FfiWebError::ElementNotFound { selector } => Self::ElementNotFound(selector),
            FfiWebError::NothingAtPoint => Self::NothingAtPoint,
            FfiWebError::FrameNotFound => Self::FrameNotFound,
            FfiWebError::TimedOut { what } => Self::TimedOut(what),
            FfiWebError::PageNotAnswering => Self::PageNotAnswering,
            FfiWebError::PageClosed => Self::PageClosed,
            FfiWebError::Disconnected => Self::Disconnected,
            FfiWebError::Inspector { message } => Self::Inspector(message),
            FfiWebError::Failed { message } => Self::Failed(message),
            FfiWebError::Cancelled => Self::Cancelled,
        }
    }
}

/// The Swift host as a `tether-core` `WebInspectorHost`.
pub struct WebInspectorHostAdapter(pub Arc<dyn FfiWebInspectorHost>);

#[async_trait]
impl WebInspectorHost for WebInspectorHostAdapter {
    async fn listing(&self, device_id: &str) -> WebResult<WebListing> {
        Ok(self.0.listing(device_id.into()).await?.into())
    }

    async fn element(
        &self,
        device_id: &str,
        page: Option<&str>,
        selector: &str,
    ) -> WebResult<WebElement> {
        Ok(self
            .0
            .element(device_id.into(), page.map(Into::into), selector.into())
            .await?
            .into())
    }

    async fn element_at(
        &self,
        device_id: &str,
        page: Option<&str>,
        x: f64,
        y: f64,
    ) -> WebResult<WebElement> {
        Ok(self
            .0
            .element_at(device_id.into(), page.map(Into::into), x, y)
            .await?
            .into())
    }

    async fn html(
        &self,
        device_id: &str,
        page: Option<&str>,
        selector: Option<&str>,
    ) -> WebResult<WebHtml> {
        Ok(self
            .0
            .html(
                device_id.into(),
                page.map(Into::into),
                selector.map(Into::into),
            )
            .await?
            .into())
    }

    async fn console(&self, device_id: &str, page: Option<&str>) -> WebResult<WebConsole> {
        Ok(self
            .0
            .console(device_id.into(), page.map(Into::into))
            .await?
            .into())
    }

    async fn evaluate(
        &self,
        device_id: &str,
        page: Option<&str>,
        expression: &str,
    ) -> WebResult<WebEvaluation> {
        Ok(self
            .0
            .evaluate(device_id.into(), page.map(Into::into), expression.into())
            .await?
            .into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> FfiWebPage {
        FfiWebPage {
            id: "PID:1/1".into(),
            kind: "page".into(),
            title: "Fixture".into(),
            url: "http://127.0.0.1/".into(),
            app_name: Some("Fixture".into()),
            bundle_id: Some("dev.example.Fixture".into()),
            in_use: true,
        }
    }

    fn element() -> FfiWebElement {
        FfiWebElement {
            page: page(),
            tag: "BUTTON".into(),
            attributes: vec![FfiWebAttribute {
                name: "id".into(),
                value: "go".into(),
            }],
            text: "Go".into(),
            rect: FfiWebRect {
                x: 1.0,
                y: 2.0,
                width: 3.0,
                height: 4.0,
            },
            viewport: FfiWebViewport {
                width: 393.0,
                height: 700.0,
                scroll_x: 5.0,
                scroll_y: 6.0,
            },
            matches: 3,
            in_view: true,
            web_view_frame: Some(FfiWebRect {
                x: 0.0,
                y: 100.0,
                width: 393.0,
                height: 700.0,
            }),
            screen_rect: None,
            tap_point: Some(FfiWebPoint { x: 10.0, y: 20.0 }),
            selector: Some("#go".into()),
        }
    }

    #[test]
    fn an_element_keeps_every_field() {
        let core: WebElement = element().into();
        assert_eq!(core.page.id, "PID:1/1");
        assert!(core.page.in_use);
        assert_eq!(core.tag, "BUTTON");
        assert_eq!(core.attributes[0].name, "id");
        assert_eq!(core.rect.height, 4.0);
        assert_eq!((core.viewport.scroll_x, core.viewport.scroll_y), (5.0, 6.0));
        assert_eq!(core.matches, 3);
        assert!(core.in_view);
        assert_eq!(core.web_view_frame.unwrap().y, 100.0);
        assert!(core.screen_rect.is_none());
        assert_eq!(core.tap_point.unwrap(), WebPoint { x: 10.0, y: 20.0 });
        assert_eq!(core.selector.as_deref(), Some("#go"));
    }

    #[test]
    fn a_listing_keeps_apps_pages_and_the_reason_it_is_empty() {
        let listing: WebListing = FfiWebListing {
            apps: vec![FfiWebApp {
                name: Some("Fixture".into()),
                bundle_id: None,
                foreground: true,
                pages: vec![page()],
                listing_timed_out: true,
            }],
            empty: Some(FfiWebEmpty::NoInspectablePages {
                apps: vec!["Fixture".into()],
            }),
        }
        .into();
        assert_eq!(listing.apps[0].pages[0].url, "http://127.0.0.1/");
        assert!(listing.apps[0].foreground && listing.apps[0].listing_timed_out);
        assert_eq!(
            listing.empty,
            Some(WebEmpty::NoInspectablePages {
                apps: vec!["Fixture".into()]
            })
        );
    }

    #[test]
    fn html_console_and_evaluations_keep_their_fields() {
        let html: WebHtml = FfiWebHtml {
            page: page(),
            html: "<p/>".into(),
            matches: 2,
        }
        .into();
        assert_eq!((html.html.as_str(), html.matches), ("<p/>", 2));
        let console: WebConsole = FfiWebConsole {
            page: page(),
            messages: vec![FfiWebConsoleMessage {
                level: "error".into(),
                source: "javascript".into(),
                text: "boom".into(),
                url: Some("http://x/a.js".into()),
                line: Some(9),
                repeat_count: 2,
            }],
        }
        .into();
        assert_eq!(console.messages[0].line, Some(9));
        assert_eq!(console.messages[0].repeat_count, 2);
        let evaluation: WebEvaluation = FfiWebEvaluation {
            page: page(),
            js_type: "string".into(),
            subtype: None,
            value_json: Some("\"a\"".into()),
            description: None,
            thrown: false,
        }
        .into();
        assert_eq!(evaluation.value_json.as_deref(), Some("\"a\""));
    }

    #[test]
    fn errors_keep_their_cases() {
        let cases: Vec<(FfiWebError, WebError)> = vec![
            (
                FfiWebError::Unsupported {
                    message: "no".into(),
                },
                WebError::Unsupported("no".into()),
            ),
            (
                FfiWebError::ServiceUnavailable {
                    message: "off".into(),
                },
                WebError::ServiceUnavailable("off".into()),
            ),
            (
                FfiWebError::NoWebViews {
                    empty: FfiWebEmpty::NoApplications,
                },
                WebError::NoWebViews(WebEmpty::NoApplications),
            ),
            (
                FfiWebError::PageNeeded {
                    pages: vec![page()],
                },
                WebError::PageNeeded(vec![page().into()]),
            ),
            (
                FfiWebError::PageNotFound {
                    query: "x".into(),
                    pages: vec![],
                },
                WebError::PageNotFound {
                    query: "x".into(),
                    pages: vec![],
                },
            ),
            (
                FfiWebError::ElementNotFound {
                    selector: "#a".into(),
                },
                WebError::ElementNotFound("#a".into()),
            ),
            (
                FfiWebError::TimedOut { what: "w".into() },
                WebError::TimedOut("w".into()),
            ),
            (FfiWebError::PageNotAnswering, WebError::PageNotAnswering),
            (FfiWebError::PageClosed, WebError::PageClosed),
            (FfiWebError::Disconnected, WebError::Disconnected),
            (
                FfiWebError::Inspector {
                    message: "bad".into(),
                },
                WebError::Inspector("bad".into()),
            ),
            (
                FfiWebError::Failed {
                    message: "worse".into(),
                },
                WebError::Failed("worse".into()),
            ),
            (FfiWebError::Cancelled, WebError::Cancelled),
        ];
        for (ffi, core) in cases {
            assert_eq!(WebError::from(ffi), core);
        }
    }
}
