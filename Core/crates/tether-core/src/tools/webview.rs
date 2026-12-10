//! The web view tools: `list_webviews`, `inspect_webview_element`, `get_webview_html`,
//! `get_webview_console`, `evaluate_webview_js` and `open_web_inspector`.
//!
//! The host attaches to a page of a simulator's web inspector service for the length of one call;
//! this module parses the arguments, asks it, and words what comes back, including what to do
//! next when a page is not found, not answering or not inspectable. Running a script is the one
//! call that asks the user first: script in a page runs as whoever is signed in there.
//!
//! `open_web_inspector` reads nothing: it asks Tether's window to show the person the Web
//! Inspector for a page, so it needs the window host as well, and says so when Tether runs
//! headless.
//!
//! Only simulators for now. A real device or an Android device gets an error that says so.

use serde_json::{Map, Value, json};

use super::args::Args;
use super::catalog::Tool;
use super::{ToolFailure, ToolHost, ToolOutput};
use crate::device::current_cancellation;
use crate::model::{DeviceDescriptor, DeviceKind};
use crate::webinspector::*;
use crate::window::WindowAction;

/// How many characters of HTML `get_webview_html` returns without `max_length`.
pub const DEFAULT_HTML_LENGTH: usize = 20_000;
const MAXIMUM_HTML_LENGTH: i64 = 1_000_000;
pub const DEFAULT_CONSOLE_LIMIT: usize = 100;
const MAXIMUM_CONSOLE_LIMIT: i64 = 1_000;
/// How many characters of a script's result `evaluate_webview_js` returns.
const RESULT_LENGTH: usize = 20_000;
/// How much of a script the approval question and the activity line show.
const SHOWN_EXPRESSION: usize = 200;

/// Which element `inspect_webview_element` looks at.
#[derive(Debug, Clone, PartialEq)]
pub enum ElementTarget {
    /// The first match of a CSS selector.
    Selector(String),
    /// What is drawn at a point of the screen, in the device's points.
    Point { x: f64, y: f64 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum WebCall {
    /// `list_webviews`.
    List,
    /// `inspect_webview_element`.
    Element {
        page: Option<String>,
        target: ElementTarget,
    },
    /// `get_webview_html`.
    Html {
        page: Option<String>,
        selector: Option<String>,
        max_length: usize,
    },
    /// `get_webview_console`.
    Console { page: Option<String>, limit: usize },
    /// `evaluate_webview_js`.
    Evaluate {
        page: Option<String>,
        expression: String,
    },
    /// `open_web_inspector`.
    Open { page: Option<String> },
}

impl WebCall {
    pub fn tool(&self) -> Tool {
        match self {
            Self::List => Tool::ListWebviews,
            Self::Element { .. } => Tool::InspectWebviewElement,
            Self::Html { .. } => Tool::GetWebviewHtml,
            Self::Console { .. } => Tool::GetWebviewConsole,
            Self::Evaluate { .. } => Tool::EvaluateWebviewJs,
            Self::Open { .. } => Tool::OpenWebInspector,
        }
    }

    /// The question to ask the user before the call runs, as (title, detail, what), when there
    /// is one: only a script is asked about.
    pub fn approval(&self, client: &str, device: &str) -> Option<(String, String, String)> {
        let Self::Evaluate { page, expression } = self else {
            return None;
        };
        let target = match page {
            Some(page) => format!("the web page \"{page}\""),
            None => "the web page".to_owned(),
        };
        Some((
            format!("Run JavaScript in a web page on {device}?"),
            format!(
                "{client} wants to run this in {target}: {} Script in a page runs as whoever is signed in there and can read its cookies and storage or submit its forms.",
                shorten(expression, SHOWN_EXPRESSION)
            ),
            "run JavaScript in a web page".to_owned(),
        ))
    }
}

// MARK: Catalog entries

impl Tool {
    /// The web view tools, offered only when the host can inspect web views.
    pub fn is_webview(self) -> bool {
        matches!(
            self,
            Self::ListWebviews
                | Self::InspectWebviewElement
                | Self::GetWebviewHtml
                | Self::GetWebviewConsole
                | Self::EvaluateWebviewJs
                | Self::OpenWebInspector
        )
    }
}

/// Whether the web view tools can work on `device`: simulators only for now.
pub fn supports(device: &DeviceDescriptor) -> bool {
    device.kind == DeviceKind::Simulator
}

pub fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::ListWebviews => "list_webviews",
        Tool::InspectWebviewElement => "inspect_webview_element",
        Tool::GetWebviewHtml => "get_webview_html",
        Tool::GetWebviewConsole => "get_webview_console",
        Tool::EvaluateWebviewJs => "evaluate_webview_js",
        Tool::OpenWebInspector => "open_web_inspector",
        other => unreachable!("{other:?} is not a web view tool"),
    }
}

pub fn title(tool: Tool) -> &'static str {
    match tool {
        Tool::ListWebviews => "List web views",
        Tool::InspectWebviewElement => "Inspect web view element",
        Tool::GetWebviewHtml => "Get web view HTML",
        Tool::GetWebviewConsole => "Get web view console",
        Tool::EvaluateWebviewJs => "Evaluate web view JavaScript",
        Tool::OpenWebInspector => "Open Web Inspector",
        other => unreachable!("{other:?} is not a web view tool"),
    }
}

pub fn description(tool: Tool) -> &'static str {
    match tool {
        Tool::ListWebviews => {
            "List the web content a simulator can inspect: Safari tabs and the web views inside apps (hybrid apps, in-app browsers, login and payment pages), grouped by app, each with the id to pass as page to the other web tools, its kind, title and URL. Use it first when the screen shows web content, because the accessibility tree is thin inside a web view. When nothing is listed it says why: nothing is open in Safari, or an app's web view is not inspectable (the app must set isInspectable = true on the WKWebView, which debug builds usually do). Works on iOS-family simulators, not on real devices or Android yet."
        }
        Tool::InspectWebviewElement => {
            "Find the first element a CSS selector matches in a web view (or, with x and y instead of selector, the element drawn at that point of the screen, with a selector that finds it again) and report its tag, attributes, visible text, its rectangle in the page, how many elements match, and the screen point to tap in the device's points, worked out from where the web view is on screen. Use it on web content instead of guessing coordinates from a screenshot: call this, then tap at the returned point. An element outside the visible part of the page has no tap point; the result says which way to scroll. When the web view's frame cannot be found in the accessibility tree the result gives the rectangle in the page and says no tap point could be worked out. page is an id from list_webviews (or a bundle id, or part of the page's URL or title) and may be left out when the simulator has exactly one web view. Attaches for the call and detaches. Works on iOS-family simulators, not on real devices or Android yet."
        }
        Tool::GetWebviewHtml => {
            "Read the outer HTML of the first element a CSS selector matches in a web view, or of the whole document when selector is left out, cut to max_length characters (20000 by default, with a note when cut). Use it to see what a page really contains: forms, link targets, data attributes, text the accessibility tree leaves out. Prefer a selector on a big page. page is an id from list_webviews (or a bundle id, or part of the page's URL or title) and may be left out when the simulator has exactly one web view. Works on iOS-family simulators, not on real devices or Android yet."
        }
        Tool::GetWebviewConsole => {
            "Read the messages a web view's page logged to its console (level, text, source and line when known), oldest first, at most limit of the newest (100 by default). Use it to find JavaScript errors, failed loads and the page's own logging after an action. The page replays what it logged before Tether attached, up to its own limit. page is an id from list_webviews (or a bundle id, or part of the page's URL or title) and may be left out when the simulator has exactly one web view. Works on iOS-family simulators, not on real devices or Android yet."
        }
        Tool::EvaluateWebviewJs => {
            "Run a JavaScript expression in a web view's page and return the result by value (its type and its value as JSON, or its description when it cannot be returned by value), or the error it threw. Use it for what the other web tools cannot show: computed styles, storage, a form's state, scrolling an element into view (element.scrollIntoView()), or checking that a tap reached the page. The script runs as whoever is signed in in that page, can read its cookies and storage and can submit its forms or change its data, so the user is asked each time unless they chose not to be asked again for this agent: do not batch many scripts expecting one approval. page is an id from list_webviews (or a bundle id, or part of the page's URL or title) and may be left out when the simulator has exactly one web view. Works on iOS-family simulators, not on real devices or Android yet."
        }
        Tool::OpenWebInspector => {
            "Show the person a web view in the Web Inspector (Elements, Console, Network, Sources and the rest) in a window of Tether's own next to the mirror, or bring that window forward when it is open, and return its title. It is for showing the person the page: to measure or read a page yourself use inspect_webview_element, get_webview_html and get_webview_console. It asks no one, since it only opens a window. page is an id from list_webviews (or a bundle id, or part of the page's URL or title) and may be left out when the simulator has exactly one web view. Needs Tether's window, so not when Tether runs headless. Works on iOS-family simulators, not on real devices or Android yet."
        }
        other => unreachable!("{other:?} is not a web view tool"),
    }
}

pub fn input_schema(tool: Tool) -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert(
        "device".into(),
        json!({"type": "string", "description": "Device id or name from list_devices. Optional when exactly one device is booted."}),
    );
    if tool != Tool::ListWebviews {
        properties.insert(
            "page".into(),
            json!({"type": "string", "description": "The web view: an id from list_webviews (such as \"PID:812/1\"), an app's bundle id, or part of the page's URL or title. Optional when the simulator has exactly one web view."}),
        );
    }
    let mut required: Vec<&str> = Vec::new();
    match tool {
        Tool::InspectWebviewElement => {
            properties.insert(
                "selector".into(),
                json!({"type": "string", "description": "A CSS selector, such as \"#checkout\" or \"button[type=submit]\". The first match is inspected. Give this, or x and y."}),
            );
            properties.insert(
                "x".into(),
                json!({"type": "number", "description": "With y, instead of selector: a point on the screen in the device's points. The element of the web view drawn there is inspected."}),
            );
            properties.insert(
                "y".into(),
                json!({"type": "number", "description": "See x."}),
            );
        }
        Tool::GetWebviewHtml => {
            properties.insert(
                "selector".into(),
                json!({"type": "string", "description": "A CSS selector; the first match's outer HTML is returned. Omit it for the whole document."}),
            );
            properties.insert(
                "max_length".into(),
                json!({"type": "integer", "minimum": 1, "maximum": MAXIMUM_HTML_LENGTH, "description": format!("Most characters to return (default {DEFAULT_HTML_LENGTH}); a note says when the HTML was cut.")}),
            );
        }
        Tool::GetWebviewConsole => {
            properties.insert(
                "limit".into(),
                json!({"type": "integer", "minimum": 1, "maximum": MAXIMUM_CONSOLE_LIMIT, "description": format!("Most messages to return, the newest (default {DEFAULT_CONSOLE_LIMIT}).")}),
            );
        }
        Tool::EvaluateWebviewJs => {
            required.push("expression");
            properties.insert(
                "expression".into(),
                json!({"type": "string", "description": "JavaScript to evaluate in the page's main frame, such as \"document.title\" or \"JSON.stringify(localStorage)\". The value of the last expression is returned; wrap several statements in an immediately invoked function."}),
            );
        }
        _ => {}
    }
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    if !required.is_empty() {
        schema.insert("required".into(), json!(required));
    }
    schema
}

// MARK: Arguments

pub fn parse(tool: Tool, args: &Args) -> Result<WebCall, ToolFailure> {
    let page = args
        .string("page")?
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty());
    match tool {
        Tool::ListWebviews => Ok(WebCall::List),
        Tool::InspectWebviewElement => {
            let target = match (
                args.non_empty("selector")?,
                args.number("x")?,
                args.number("y")?,
            ) {
                (Some(selector), None, None) => ElementTarget::Selector(selector),
                (None, Some(x), Some(y)) => ElementTarget::Point { x, y },
                (None, None, None) => return Err(args.required_error("selector")),
                (None, None, Some(_)) => return Err(args.required_error("x")),
                (None, Some(_), None) => return Err(args.required_error("y")),
                (Some(_), _, _) => {
                    return Err(args.invalid("selector", "left out when x and y are given"));
                }
            };
            Ok(WebCall::Element { page, target })
        }
        Tool::GetWebviewHtml => Ok(WebCall::Html {
            page,
            selector: args.non_empty("selector")?,
            max_length: args
                .int("max_length", 1, MAXIMUM_HTML_LENGTH)?
                .map_or(DEFAULT_HTML_LENGTH, |n| n as usize),
        }),
        Tool::GetWebviewConsole => Ok(WebCall::Console {
            page,
            limit: args
                .int("limit", 1, MAXIMUM_CONSOLE_LIMIT)?
                .map_or(DEFAULT_CONSOLE_LIMIT, |n| n as usize),
        }),
        Tool::EvaluateWebviewJs => {
            let expression = args.required_string("expression")?;
            if expression.trim().is_empty() {
                return Err(args.required_error("expression"));
            }
            Ok(WebCall::Evaluate { page, expression })
        }
        Tool::OpenWebInspector => Ok(WebCall::Open { page }),
        other => unreachable!("{other:?} is not a web view tool"),
    }
}

/// The activity line while the call runs.
pub fn summary(call: &WebCall) -> String {
    match call {
        WebCall::List => "List web views".into(),
        WebCall::Element {
            target: ElementTarget::Selector(selector),
            ..
        } => format!("Inspect “{}” in a web view", shorten(selector, 80)),
        WebCall::Element {
            target: ElementTarget::Point { x, y },
            ..
        } => format!(
            "Inspect the element at {}, {} in a web view",
            number(*x),
            number(*y)
        ),
        WebCall::Html {
            selector: Some(selector),
            ..
        } => format!("Read the HTML of “{}” in a web view", shorten(selector, 80)),
        WebCall::Html { selector: None, .. } => "Read the HTML of a web view".into(),
        WebCall::Console { .. } => "Read a web view's console".into(),
        WebCall::Evaluate { expression, .. } => {
            format!("Run JavaScript in a web view: {}", shorten(expression, 80))
        }
        WebCall::Open { .. } => "Open the Web Inspector".into(),
    }
}

// MARK: Wording

/// One line, whitespace collapsed, cut to `limit` characters with an ellipsis.
fn shorten(text: &str, limit: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= limit {
        return flat;
    }
    let cut: String = flat.chars().take(limit).collect();
    format!("{}…", cut.trim_end())
}

/// The first `limit` characters of `text`, and whether anything was cut.
fn cut_to(text: &str, limit: usize) -> (&str, bool) {
    match text.char_indices().nth(limit) {
        Some((index, _)) => (&text[..index], true),
        None => (text, false),
    }
}

/// A number without a trailing ".0", at most one decimal.
fn number(value: f64) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    if rounded == rounded.trunc() {
        format!("{}", rounded as i64)
    } else {
        format!("{rounded:.1}")
    }
}

fn rect_text(rect: &WebRect) -> String {
    format!(
        "x {}, y {}, width {}, height {}",
        number(rect.x),
        number(rect.y),
        number(rect.width),
        number(rect.height)
    )
}

/// `"Title" at https://…` for the page, with its app.
fn page_text(page: &WebPage) -> String {
    let mut text = format!("{} ", page.id);
    let mut parts = Vec::new();
    if let Some(app) = page.app_display() {
        parts.push(app);
    }
    if !page.title.is_empty() {
        parts.push(format!("\"{}\"", page.title));
    }
    if !page.url.is_empty() {
        parts.push(page.url.clone());
    }
    if parts.is_empty() {
        text.truncate(text.trim_end().len());
    } else {
        text.push_str(&format!("({})", parts.join(", ")));
    }
    text
}

fn page_line(page: &WebPage) -> String {
    let mut line = format!("- {}: {}", page.id, page.kind);
    if !page.title.is_empty() {
        line.push_str(&format!(" \"{}\"", page.title));
    }
    if !page.url.is_empty() {
        line.push_str(&format!(" {}", page.url));
    }
    if page.in_use {
        line.push_str(" (another inspector is attached)");
    }
    line
}

fn empty_text(empty: &WebEmpty) -> String {
    match empty {
        WebEmpty::NoApplications => "Nothing on this device has inspectable web content: open a page in Safari, or launch an app that shows a web view, then list the web views again.".into(),
        WebEmpty::NoInspectablePages { apps } => format!(
            "{} {} running but list no web views. An app's web view is inspectable only when the app sets isInspectable = true on it (required since iOS 16.4; debug builds usually do), and a page must have loaded in it. Ask for isInspectable to be set, wait for the page to load, or open the page in Safari instead.",
            apps.join(", "),
            if apps.len() == 1 { "is" } else { "are" }
        ),
    }
}

/// The listing as `list_webviews` shows it.
pub fn format_listing(listing: &WebListing, device: &str) -> String {
    if let Some(empty) = &listing.empty {
        let mut text = format!(
            "No inspectable web views on {device}. {}",
            empty_text(empty)
        );
        let silent: Vec<String> = listing
            .apps
            .iter()
            .filter(|app| app.listing_timed_out)
            .map(|app| {
                app.name
                    .clone()
                    .or(app.bundle_id.clone())
                    .unwrap_or_default()
            })
            .collect();
        if !silent.is_empty() {
            text.push_str(&format!(
                " {} did not answer in time; they may still have web views, so list again.",
                silent.join(", ")
            ));
        }
        return text;
    }
    let count = listing.pages().count();
    let mut lines = vec![format!(
        "{count} inspectable web view{} on {device}. Pass an id as page to the other web tools.",
        if count == 1 { "" } else { "s" }
    )];
    for app in &listing.apps {
        if app.pages.is_empty() && !app.listing_timed_out {
            continue;
        }
        lines.push(String::new());
        let name = match (&app.name, &app.bundle_id) {
            (Some(name), Some(id)) if name != id => format!("{name} ({id})"),
            (_, Some(id)) => id.clone(),
            (Some(name), None) => name.clone(),
            (None, None) => "An app".into(),
        };
        let state = if app.foreground { ", frontmost" } else { "" };
        lines.push(format!("{name}{state}:"));
        if app.listing_timed_out {
            lines.push("- did not list its pages in time; list again".into());
        }
        lines.extend(app.pages.iter().map(page_line));
    }
    lines.join("\n")
}

fn viewport_side(element: &WebElement) -> &'static str {
    let rect = &element.rect;
    let viewport = &element.viewport;
    if rect.y >= viewport.height {
        "below"
    } else if rect.y + rect.height <= 0.0 {
        "above"
    } else if rect.x >= viewport.width {
        "to the right of"
    } else {
        "to the left of"
    }
}

/// The element as `inspect_webview_element` shows it.
pub fn format_element(element: &WebElement, target: &ElementTarget, device: &str) -> String {
    let found = match target {
        ElementTarget::Selector(selector) => format!("the first match for \"{selector}\""),
        ElementTarget::Point { x, y } => {
            format!("the element at x {}, y {}", number(*x), number(*y))
        }
    };
    let mut lines = vec![format!(
        "<{}> on {} on {device}, {found}.",
        element.tag.to_lowercase(),
        page_text(&element.page)
    )];
    if let Some(selector) = &element.selector {
        lines.push(format!("selector: {selector}"));
    }
    if element.matches > 1 {
        lines.push(format!(
            "matches: {} elements match; this is the first. Make the selector more specific if it is not the one you mean.",
            element.matches
        ));
    } else {
        lines.push("matches: 1".into());
    }
    if element.attributes.is_empty() {
        lines.push("attributes: none".into());
    } else {
        let attributes: Vec<String> = element
            .attributes
            .iter()
            .map(|a| format!("{}=\"{}\"", a.name, shorten(&a.value, 120)))
            .collect();
        lines.push(format!("attributes: {}", attributes.join(" ")));
    }
    if element.text.is_empty() {
        lines.push("text: none".into());
    } else {
        lines.push(format!("text: {}", shorten(&element.text, 200)));
    }
    lines.push(format!(
        "rect in the page (CSS pixels): {}",
        rect_text(&element.rect)
    ));
    let viewport = &element.viewport;
    lines.push(format!(
        "viewport (CSS pixels): {} x {}, scrolled to ({}, {})",
        number(viewport.width),
        number(viewport.height),
        number(viewport.scroll_x),
        number(viewport.scroll_y)
    ));
    if !element.in_view {
        lines.push(format!(
            "in view: no. The element is {} the visible part of the page, so there is no point to tap. Scroll it into view with scroll (or evaluate_webview_js with scrollIntoView) and inspect it again.",
            viewport_side(element)
        ));
        return lines.join("\n");
    }
    lines.push("in view: yes".into());
    match (&element.web_view_frame, &element.tap_point) {
        (Some(frame), Some(point)) => {
            lines.push(format!("web view on the screen (points): {}", rect_text(frame)));
            if let Some(rect) = &element.screen_rect {
                lines.push(format!("element on the screen (points): {}", rect_text(rect)));
            }
            lines.push(format!(
                "tap_point: x {}, y {} (in the device's points). Tap it with tap at this point.",
                number(point.x),
                number(point.y)
            ));
        }
        (Some(frame), None) => {
            lines.push(format!("web view on the screen (points): {}", rect_text(frame)));
            lines.push(
                "tap_point: none. The visible part of the element is covered or cut off by the screen, so no point could be worked out. Scroll it fully into view and inspect it again.".into(),
            );
        }
        (None, _) => lines.push(
            "tap_point: none. No tap point could be worked out because the web view's frame was not found in the accessibility tree (describe_ui shows what is on screen). The rectangle above is in the page's own CSS pixels, not the device's points.".into(),
        ),
    }
    lines.join("\n")
}

/// The HTML as `get_webview_html` shows it, cut to `max_length` characters.
pub fn format_html(
    html: &WebHtml,
    selector: Option<&str>,
    max_length: usize,
    device: &str,
) -> String {
    let (shown, cut) = cut_to(&html.html, max_length);
    let total = html.html.chars().count();
    let mut head = match selector {
        Some(selector) => format!(
            "Outer HTML of the first match for \"{selector}\" on {} on {device}",
            page_text(&html.page)
        ),
        None => format!(
            "HTML of the document of {} on {device}",
            page_text(&html.page)
        ),
    };
    if html.matches > 1 {
        head.push_str(&format!(
            " ({} elements match; this is the first)",
            html.matches
        ));
    }
    head.push(':');
    let mut text = format!("{head}\n{shown}");
    if cut {
        text.push_str(&format!(
            "\n[Cut at {max_length} of {total} characters. Pass a larger max_length, or a selector for a smaller part.]"
        ));
    }
    text
}

fn console_line(message: &WebConsoleMessage) -> String {
    let mut line = format!("[{}] {}", message.level, message.text);
    if message.repeat_count > 1 {
        line.push_str(&format!(" (repeated {} times)", message.repeat_count));
    }
    let mut origin = Vec::new();
    if !message.source.is_empty() {
        origin.push(message.source.clone());
    }
    match (&message.url, message.line) {
        (Some(url), Some(line)) => origin.push(format!("{url}:{line}")),
        (Some(url), None) => origin.push(url.clone()),
        (None, Some(line)) => origin.push(format!("line {line}")),
        (None, None) => {}
    }
    if !origin.is_empty() {
        line.push_str(&format!(" ({})", origin.join(", ")));
    }
    line
}

/// The console as `get_webview_console` shows it: the newest `limit`, oldest first.
pub fn format_console(console: &WebConsole, limit: usize, device: &str) -> String {
    let total = console.messages.len();
    let page = page_text(&console.page);
    if total == 0 {
        return format!(
            "{page} on {device} has logged nothing to its console that Tether could see. A page replays only a limited number of earlier messages when Tether attaches, so use evaluate_webview_js to trigger the behaviour again, then read the console."
        );
    }
    let skipped = total.saturating_sub(limit);
    let mut lines = vec![if skipped == 0 {
        format!(
            "{total} console message{} of {page} on {device}, oldest first:",
            if total == 1 { "" } else { "s" }
        )
    } else {
        format!(
            "The newest {limit} of {total} console messages of {page} on {device}, oldest first ({skipped} older not shown; pass a larger limit):"
        )
    }];
    lines.extend(console.messages[skipped..].iter().map(console_line));
    lines.join("\n")
}

/// What a script gave: its type and value, or the description when it has no value.
fn format_evaluation(evaluation: &WebEvaluation, device: &str) -> String {
    let mut type_name = evaluation.js_type.clone();
    if let Some(subtype) = &evaluation.subtype {
        type_name = format!("{type_name} ({subtype})");
    }
    let mut lines = vec![format!(
        "Evaluated in {} on {device}.",
        page_text(&evaluation.page)
    )];
    lines.push(format!("type: {type_name}"));
    let shown = match (&evaluation.value_json, &evaluation.description) {
        (Some(value), _) => Some(("value", value.as_str())),
        (None, Some(description)) => Some(("description", description.as_str())),
        (None, None) => None,
    };
    match shown {
        Some((label, text)) => {
            let (text, cut) = cut_to(text, RESULT_LENGTH);
            lines.push(format!("{label}: {text}"));
            if cut {
                lines.push(format!(
                    "[Cut at {RESULT_LENGTH} characters. Return a smaller part of the result.]"
                ));
            }
        }
        None => lines.push("value: undefined".into()),
    }
    lines.join("\n")
}

/// The page ids and titles the agent can pick from.
fn page_choices(pages: &[WebPage]) -> String {
    pages.iter().map(page_line).collect::<Vec<_>>().join("\n")
}

fn failure(error: WebError, device: &str) -> ToolFailure {
    match error {
        WebError::Cancelled => ToolFailure::Cancelled,
        WebError::Unsupported(message)
        | WebError::Inspector(message)
        | WebError::Failed(message) => ToolFailure::Failed(message),
        WebError::ServiceUnavailable(reason) => ToolFailure::Failed(format!(
            "The web inspector service of {device} is not available: {reason} Boot the simulator and open the page or launch the app first."
        )),
        WebError::NoWebViews(empty) => ToolFailure::Failed(format!(
            "There are no inspectable web views on {device}. {}",
            empty_text(&empty)
        )),
        WebError::PageNeeded(pages) => ToolFailure::Failed(format!(
            "{device} has {} inspectable web views, so say which one with page (an id below, a bundle id, or part of its URL or title):\n{}",
            pages.len(),
            page_choices(&pages)
        )),
        WebError::PageNotFound { query, pages } => ToolFailure::Failed(if pages.is_empty() {
            format!(
                "No inspectable page on {device} matches \"{query}\": the device lists no web views now. Call list_webviews to see why."
            )
        } else {
            format!(
                "No inspectable page on {device} matches \"{query}\". Pass one of these as page (an id, a bundle id, or part of its URL or title):\n{}",
                page_choices(&pages)
            )
        }),
        WebError::ElementNotFound(selector) => ToolFailure::Failed(format!(
            "No element matches \"{selector}\" in the page. The page may still be loading or the selector may be wrong: read the markup with get_webview_html, or check with evaluate_webview_js and document.querySelectorAll."
        )),
        WebError::NothingAtPoint => ToolFailure::Failed(format!(
            "No element of the web view is at that point on {device}. The point may be outside the web view; describe_ui shows what is on screen."
        )),
        WebError::FrameNotFound => ToolFailure::Failed(format!(
            "Where the web view is on the screen of {device} could not be worked out from the accessibility tree, so a point cannot be placed in the page. Pass a selector instead."
        )),
        WebError::TimedOut(what) => ToolFailure::Failed(format!(
            "Timed out waiting for {what} on {device}. The page may be busy or loading; try again, or reload the page or relaunch the app."
        )),
        WebError::PageNotAnswering => ToolFailure::Failed(format!(
            "The page on {device} stopped answering. Its web content process has probably crashed, hung, or been suspended with its app in the background (on iOS 26.3 simulators a page can crash in JavaScriptCore). Reloading the page or relaunching the app usually brings it back; then call list_webviews, as the page's id changes."
        )),
        WebError::PageClosed => ToolFailure::Failed(format!(
            "The page on {device} closed while Tether was attached to it (a closed tab, or an app that quit). Call list_webviews to see what is open now."
        )),
        WebError::Disconnected => ToolFailure::Failed(format!(
            "The connection to the web inspector service of {device} closed. Try again; if it keeps closing, the simulator may be shutting down."
        )),
    }
}

// MARK: Running

/// Awaits a host call unless the tool call is cancelled first.
async fn guarded<T>(
    future: impl Future<Output = Result<T, WebError>>,
    device: &str,
) -> Result<T, ToolFailure> {
    let result = match current_cancellation() {
        Some(token) => tokio::select! {
            result = future => result,
            _ = token.cancelled() => return Err(ToolFailure::Cancelled),
        },
        None => future.await,
    };
    result.map_err(|error| failure(error, device))
}

pub async fn run(
    host: &ToolHost,
    device: &DeviceDescriptor,
    call: &WebCall,
) -> Result<ToolOutput, ToolFailure> {
    let Some(web) = host.webinspector.as_deref() else {
        return Err(ToolFailure::Failed(
            "Inspecting web views is not available in this build of Tether.".into(),
        ));
    };
    if matches!(call, WebCall::Open { .. }) && host.window.is_none() {
        return Err(ToolFailure::Failed(HEADLESS_OPEN.into()));
    }
    if !supports(device) {
        return Err(ToolFailure::Failed(format!(
            "{} works on simulators only for now: {} is {}. On this device read the screen with describe_ui and screenshot.",
            name(call.tool()),
            device.name,
            match device.kind {
                DeviceKind::Physical =>
                    "a real device, whose web inspector needs a tunnel Tether does not open yet",
                _ => "an Android device, which has no web inspector Tether reads yet",
            }
        )));
    }
    let shown = &device.name;
    let id = &device.id;
    match call {
        WebCall::List => {
            let listing = guarded(web.listing(id), shown).await?;
            let count = listing.pages().count();
            Ok(
                ToolOutput::text(format_listing(&listing, shown)).with_summary(match count {
                    0 => "No web views".to_owned(),
                    1 => "Listed 1 web view".to_owned(),
                    n => format!("Listed {n} web views"),
                }),
            )
        }
        WebCall::Element { page, target } => {
            let element = match target {
                ElementTarget::Selector(selector) => {
                    guarded(web.element(id, page.as_deref(), selector), shown).await?
                }
                ElementTarget::Point { x, y } => {
                    guarded(web.element_at(id, page.as_deref(), *x, *y), shown).await?
                }
            };
            let selector = match target {
                ElementTarget::Selector(selector) => selector.as_str(),
                ElementTarget::Point { .. } => element.selector.as_deref().unwrap_or(&element.tag),
            };
            let summary = match (&element.tap_point, element.in_view) {
                (Some(point), _) => format!(
                    "Inspected “{}”: tap at {}, {}",
                    shorten(selector, 60),
                    number(point.x),
                    number(point.y)
                ),
                (None, false) => format!("Inspected “{}”: out of view", shorten(selector, 60)),
                (None, true) => format!("Inspected “{}”: no tap point", shorten(selector, 60)),
            };
            Ok(ToolOutput::text(format_element(&element, target, shown)).with_summary(summary))
        }
        WebCall::Html {
            page,
            selector,
            max_length,
        } => {
            let html = guarded(web.html(id, page.as_deref(), selector.as_deref()), shown).await?;
            let length = html.html.chars().count();
            Ok(
                ToolOutput::text(format_html(&html, selector.as_deref(), *max_length, shown))
                    .with_summary(format!("Read {length} characters of HTML")),
            )
        }
        WebCall::Console { page, limit } => {
            let console = guarded(web.console(id, page.as_deref()), shown).await?;
            let count = console.messages.len().min(*limit);
            Ok(
                ToolOutput::text(format_console(&console, *limit, shown)).with_summary(format!(
                    "Read {count} console message{}",
                    if count == 1 { "" } else { "s" }
                )),
            )
        }
        WebCall::Evaluate { page, expression } => {
            let evaluation = guarded(web.evaluate(id, page.as_deref(), expression), shown).await?;
            if evaluation.thrown {
                let thrown = evaluation
                    .description
                    .clone()
                    .or(evaluation.value_json.clone())
                    .unwrap_or_else(|| "an error".into());
                return Err(ToolFailure::Failed(format!(
                    "The script threw in {} on {shown}: {thrown}",
                    page_text(&evaluation.page)
                )));
            }
            Ok(ToolOutput::text(format_evaluation(&evaluation, shown))
                .with_summary(format!("Ran JavaScript: {}", shorten(expression, 60))))
        }
        WebCall::Open { page } => {
            let Some(window) = host.window.as_ref() else {
                return Err(ToolFailure::Failed(HEADLESS_OPEN.into()));
            };
            let text = window
                .perform_on_page(WindowAction::OpenWebInspector, id, page.as_deref())
                .await
                .map_err(ToolFailure::Failed)?;
            Ok(
                ToolOutput::text(text)
                    .with_summary(format!("Opened the Web Inspector for {shown}")),
            )
        }
    }
}

/// Why `open_web_inspector` cannot work without Tether's window.
const HEADLESS_OPEN: &str = "open_web_inspector shows the person a Web Inspector window, so it needs Tether's window, and this Tether has none (it is running headless). To measure or read the page, use inspect_webview_element, get_webview_html and get_webview_console.";

#[cfg(test)]
mod tests {
    use super::*;

    fn page(id: &str) -> WebPage {
        WebPage {
            id: id.into(),
            kind: "page".into(),
            title: "Web Fixture".into(),
            url: "http://127.0.0.1:8000/index.html".into(),
            app_name: Some("Fixture".into()),
            bundle_id: Some("dev.example.Fixture".into()),
            in_use: false,
        }
    }

    fn selector(text: &str) -> ElementTarget {
        ElementTarget::Selector(text.into())
    }

    fn element() -> WebElement {
        WebElement {
            page: page("PID:1/1"),
            tag: "BUTTON".into(),
            attributes: vec![
                WebAttribute {
                    name: "id".into(),
                    value: "target".into(),
                },
                WebAttribute {
                    name: "class".into(),
                    value: "primary".into(),
                },
            ],
            text: "Tap me".into(),
            rect: WebRect {
                x: 40.0,
                y: 200.0,
                width: 120.0,
                height: 60.0,
            },
            viewport: WebViewport {
                width: 393.0,
                height: 700.0,
                scroll_x: 0.0,
                scroll_y: 0.0,
            },
            matches: 1,
            in_view: true,
            web_view_frame: Some(WebRect {
                x: 0.0,
                y: 122.0,
                width: 393.0,
                height: 700.0,
            }),
            screen_rect: Some(WebRect {
                x: 40.0,
                y: 322.0,
                width: 120.0,
                height: 60.0,
            }),
            tap_point: Some(WebPoint { x: 100.0, y: 352.0 }),
            selector: None,
        }
    }

    #[test]
    fn numbers_drop_a_trailing_zero() {
        assert_eq!(number(100.0), "100");
        assert_eq!(number(99.96), "100");
        assert_eq!(number(12.34), "12.3");
        assert_eq!(number(-0.04), "0");
    }

    #[test]
    fn shortening_collapses_whitespace_and_cuts_on_characters() {
        assert_eq!(shorten("a\n   b\t c", 20), "a b c");
        assert_eq!(shorten("héllo wörld", 5), "héllo…");
        assert_eq!(cut_to("héllo", 2), ("hé", true));
        assert_eq!(cut_to("hé", 2), ("hé", false));
    }

    #[test]
    fn an_element_with_a_tap_point_says_where_to_tap() {
        let text = format_element(&element(), &selector("#target"), "Fake iPhone");
        assert!(text.starts_with("<button> on PID:1/1 (Fixture (dev.example.Fixture), \"Web Fixture\", http://127.0.0.1:8000/index.html) on Fake iPhone, the first match for \"#target\"."), "{text}");
        assert!(
            text.contains("attributes: id=\"target\" class=\"primary\""),
            "{text}"
        );
        assert!(text.contains("text: Tap me"), "{text}");
        assert!(text.contains("rect in the page (CSS pixels): x 40, y 200, width 120, height 60"));
        assert!(
            text.contains("tap_point: x 100, y 352 (in the device's points)"),
            "{text}"
        );
        assert!(text.contains("matches: 1"), "{text}");
    }

    #[test]
    fn an_element_without_a_frame_gives_the_page_rectangle_and_says_so() {
        let mut found = element();
        found.web_view_frame = None;
        found.screen_rect = None;
        found.tap_point = None;
        let text = format_element(&found, &selector("#target"), "Fake iPhone");
        assert!(
            text.contains("rect in the page (CSS pixels): x 40"),
            "{text}"
        );
        assert!(
            text.contains("tap_point: none. No tap point could be worked out because the web view's frame was not found"),
            "{text}"
        );
    }

    #[test]
    fn an_element_out_of_view_says_which_way_to_scroll() {
        let mut found = element();
        found.in_view = false;
        found.tap_point = None;
        found.rect.y = 3000.0;
        let text = format_element(&found, &selector("#far"), "Fake iPhone");
        assert!(
            text.contains("in view: no. The element is below the visible part"),
            "{text}"
        );
        assert!(text.contains("Scroll it into view"), "{text}");
        assert!(!text.contains("tap_point: x"), "{text}");
        found.rect.y = -500.0;
        assert!(format_element(&found, &selector("#far"), "d").contains("is above the visible"));
    }

    #[test]
    fn many_matches_are_counted() {
        let mut found = element();
        found.matches = 4;
        let text = format_element(&found, &selector(".note"), "Fake iPhone");
        assert!(
            text.contains("matches: 4 elements match; this is the first."),
            "{text}"
        );
    }

    #[test]
    fn html_is_cut_with_a_note_and_whole_when_it_fits() {
        let html = WebHtml {
            page: page("PID:1/1"),
            html: "<p>héllo wörld</p>".into(),
            matches: 1,
        };
        let whole = format_html(&html, Some("p"), 100, "Fake iPhone");
        assert!(whole.ends_with("<p>héllo wörld</p>"), "{whole}");
        assert!(!whole.contains("Cut at"));
        let cut = format_html(&html, None, 6, "Fake iPhone");
        assert!(
            cut.contains("\n<p>hél\n[Cut at 6 of 18 characters."),
            "{cut}"
        );
        assert!(cut.starts_with("HTML of the document of PID:1/1"), "{cut}");
    }

    #[test]
    fn the_console_shows_the_newest_messages_oldest_first() {
        let messages: Vec<WebConsoleMessage> = (1..=5)
            .map(|n| WebConsoleMessage {
                level: if n == 5 { "error" } else { "log" }.into(),
                source: "console-api".into(),
                text: format!("message {n}"),
                url: (n == 5).then(|| "http://x/app.js".into()),
                line: (n == 5).then_some(12),
                repeat_count: if n == 4 { 3 } else { 1 },
            })
            .collect();
        let console = WebConsole {
            page: page("PID:1/1"),
            messages,
        };
        let text = format_console(&console, 3, "Fake iPhone");
        assert!(
            text.contains("The newest 3 of 5 console messages"),
            "{text}"
        );
        assert!(text.contains("(2 older not shown"), "{text}");
        let lines: Vec<&str> = text.lines().skip(1).collect();
        assert_eq!(
            lines,
            [
                "[log] message 3 (console-api)",
                "[log] message 4 (repeated 3 times) (console-api)",
                "[error] message 5 (console-api, http://x/app.js:12)",
            ]
        );
        let all = format_console(&console, 100, "Fake iPhone");
        assert!(all.starts_with("5 console messages of PID:1/1"), "{all}");
        let none = format_console(
            &WebConsole {
                page: page("PID:1/1"),
                messages: vec![],
            },
            100,
            "Fake iPhone",
        );
        assert!(none.contains("logged nothing"), "{none}");
    }

    #[test]
    fn a_listing_is_grouped_by_app_and_an_empty_one_says_why() {
        let listing = WebListing {
            apps: vec![
                WebApp {
                    name: Some("Safari".into()),
                    bundle_id: Some("com.apple.mobilesafari".into()),
                    foreground: true,
                    pages: vec![WebPage {
                        bundle_id: Some("com.apple.mobilesafari".into()),
                        app_name: Some("Safari".into()),
                        ..page("PID:9/1")
                    }],
                    listing_timed_out: false,
                },
                WebApp {
                    name: Some("Quiet".into()),
                    bundle_id: Some("dev.example.Quiet".into()),
                    foreground: false,
                    pages: vec![],
                    listing_timed_out: false,
                },
            ],
            empty: None,
        };
        let text = format_listing(&listing, "Fake iPhone");
        assert!(
            text.starts_with("1 inspectable web view on Fake iPhone. Pass an id as page"),
            "{text}"
        );
        assert!(text.contains("Safari (com.apple.mobilesafari), frontmost:\n- PID:9/1: page \"Web Fixture\" http://127.0.0.1:8000/index.html"), "{text}");
        assert!(!text.contains("Quiet"), "{text}");

        let none = WebListing {
            apps: vec![],
            empty: Some(WebEmpty::NoApplications),
        };
        assert!(format_listing(&none, "Fake iPhone").contains("open a page in Safari"));
        let hidden = WebListing {
            apps: vec![WebApp {
                name: Some("Fixture".into()),
                bundle_id: None,
                foreground: true,
                pages: vec![],
                listing_timed_out: true,
            }],
            empty: Some(WebEmpty::NoInspectablePages {
                apps: vec!["Fixture".into()],
            }),
        };
        let text = format_listing(&hidden, "Fake iPhone");
        assert!(
            text.contains("Fixture is running but list no web views"),
            "{text}"
        );
        assert!(text.contains("isInspectable = true"), "{text}");
        assert!(text.contains("Fixture did not answer in time"), "{text}");
    }

    #[test]
    fn a_page_that_stopped_answering_says_to_reload() {
        let ToolFailure::Failed(message) = failure(WebError::PageNotAnswering, "Fake iPhone")
        else {
            panic!("expected a failure");
        };
        assert!(
            message.contains("Reloading the page or relaunching the app usually brings it back"),
            "{message}"
        );
    }

    #[test]
    fn only_a_script_is_asked_about_and_the_question_shows_the_script_shortened() {
        let script = format!("fetch('/x')\n{}", "a".repeat(400));
        let call = WebCall::Evaluate {
            page: Some("PID:1/1".into()),
            expression: script,
        };
        let (title, detail, what) = call.approval("Claude", "Fake iPhone").unwrap();
        assert_eq!(title, "Run JavaScript in a web page on Fake iPhone?");
        assert!(
            detail.contains("the web page \"PID:1/1\": fetch('/x') aaa"),
            "{detail}"
        );
        assert!(detail.contains("…"), "{detail}");
        assert!(detail.contains("cookies and storage"), "{detail}");
        assert_eq!(what, "run JavaScript in a web page");
        assert!(
            WebCall::Element {
                page: None,
                target: selector("a")
            }
            .approval("c", "d")
            .is_none()
        );
    }
}
