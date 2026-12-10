//! The web view tools against a scripted web inspector host.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::json;
use tether_core::host::{ActivityOutcome, ApprovalDecision};
use tether_core::model::{DeviceKind, DevicePlatform};
use tether_core::testing::sample_devices;
use tether_core::tools::{Tool, ToolFailure};
use tether_core::webinspector::fake::FakeWebInspectorHost;
use tether_core::webinspector::*;

const DEVICE: &str = "FAKE-IPHONE";
const WEB_TOOLS: [Tool; 5] = [
    Tool::ListWebviews,
    Tool::InspectWebviewElement,
    Tool::GetWebviewHtml,
    Tool::GetWebviewConsole,
    Tool::EvaluateWebviewJs,
];

fn page(id: &str, title: &str, url: &str) -> WebPage {
    WebPage {
        id: id.into(),
        kind: "page".into(),
        title: title.into(),
        url: url.into(),
        app_name: Some("Fixture".into()),
        bundle_id: Some("dev.example.Fixture".into()),
        in_use: false,
    }
}

fn fixture_page() -> WebPage {
    page("PID:7/1", "Web Fixture", "http://127.0.0.1:8000/index.html")
}

fn listing(pages: Vec<WebPage>) -> WebListing {
    WebListing {
        apps: vec![WebApp {
            name: Some("Fixture".into()),
            bundle_id: Some("dev.example.Fixture".into()),
            foreground: true,
            pages,
            listing_timed_out: false,
        }],
        empty: None,
    }
}

fn button(in_view: bool) -> WebElement {
    WebElement {
        page: fixture_page(),
        tag: "BUTTON".into(),
        attributes: vec![WebAttribute {
            name: "id".into(),
            value: "target".into(),
        }],
        text: "Tap me".into(),
        rect: WebRect {
            x: 40.0,
            y: if in_view { 200.0 } else { 3000.0 },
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
        in_view,
        web_view_frame: Some(WebRect {
            x: 0.0,
            y: 122.0,
            width: 393.0,
            height: 700.0,
        }),
        screen_rect: in_view.then_some(WebRect {
            x: 40.0,
            y: 322.0,
            width: 120.0,
            height: 60.0,
        }),
        tap_point: in_view.then_some(WebPoint { x: 100.0, y: 352.0 }),
        selector: None,
    }
}

fn failure(result: Result<tether_core::tools::ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

struct Setup {
    h: Harness,
    web: Arc<FakeWebInspectorHost>,
}

fn setup_with(script: Vec<Option<ApprovalDecision>>) -> Setup {
    let web = Arc::new(FakeWebInspectorHost::default());
    let host = web.clone();
    let h = Harness::with(script, move |t| t.webinspector = Some(host));
    web.list(DEVICE, listing(vec![fixture_page()]));
    Setup { h, web }
}

/// Every approval is refused unless a test says otherwise.
fn setup() -> Setup {
    setup_with(vec![Some(ApprovalDecision::Deny)])
}

#[tokio::test]
async fn the_tools_are_listed_only_with_a_web_inspector_host() {
    let s = setup();
    for tool in WEB_TOOLS {
        assert!(s.h.host.offers(tool), "{}", tool.name());
        assert!(s.h.session.offered_tools().await.contains(&tool));
    }
    let plain = Harness::new(vec![]);
    for tool in WEB_TOOLS {
        assert!(!plain.host.offers(tool), "{}", tool.name());
        assert!(!plain.session.offered_tools().await.contains(&tool));
    }
    assert_eq!(
        failure(plain.call("list_webviews", json!({})).await),
        "Inspecting web views is not available in this build of Tether."
    );
}

#[tokio::test]
async fn only_evaluating_a_script_needs_approval() {
    for tool in WEB_TOOLS {
        assert_eq!(
            tool.needs_approval(),
            tool == Tool::EvaluateWebviewJs,
            "{}",
            tool.name()
        );
    }
    let s = setup();
    s.web.element_for("#target", button(true));
    s.web.html_for("", "<html></html>", 0);
    s.web.console_of(DEVICE, vec![]);
    // Reading asks nobody: every approval in the script is a refusal, none is used.
    s.h.text("list_webviews", json!({})).await;
    s.h.text("inspect_webview_element", json!({"selector": "#target"}))
        .await;
    s.h.text("get_webview_html", json!({})).await;
    s.h.text("get_webview_console", json!({})).await;
    assert!(s.h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn a_script_is_refused_when_the_user_declines_and_never_reaches_the_host() {
    let s = setup();
    let result =
        s.h.call(
            "evaluate_webview_js",
            json!({"expression": "document.cookie"}),
        )
        .await;
    assert!(
        matches!(result, Err(ToolFailure::Denied(ref m)) if m == "The user declined to run JavaScript in a web page."),
        "{result:?}"
    );
    assert!(
        s.web.calls().iter().all(|c| c.operation != "evaluate"),
        "{:?}",
        s.web.calls()
    );
    let titles = s.h.approvals.asked_titles();
    assert_eq!(titles, ["Run JavaScript in a web page on Fake iPhone?"]);
    let asked = s.h.approvals.asked.lock().unwrap()[0].clone();
    assert!(
        asked
            .detail
            .unwrap()
            .contains("in the web page: document.cookie"),
        "the question shows the script"
    );
    assert_eq!(asked.tool, "evaluate_webview_js");
    assert_eq!(asked.device_id.as_deref(), Some(DEVICE));
    assert_eq!(
        s.h.feed.finished().last().unwrap().outcome,
        ActivityOutcome::Denied
    );
}

#[tokio::test]
async fn an_approved_script_returns_its_value() {
    let s = setup_with(vec![Some(ApprovalDecision::AllowOnce)]);
    s.web.evaluation_for(
        "document.title",
        WebEvaluation {
            page: fixture_page(),
            js_type: "string".into(),
            subtype: None,
            value_json: Some("\"Web Fixture\"".into()),
            description: Some("Web Fixture".into()),
            thrown: false,
        },
    );
    let text =
        s.h.text(
            "evaluate_webview_js",
            json!({"expression": "document.title", "page": "PID:7/1"}),
        )
        .await;
    assert_eq!(
        text,
        "Evaluated in PID:7/1 (Fixture (dev.example.Fixture), \"Web Fixture\", http://127.0.0.1:8000/index.html) on Fake iPhone.\n\
         type: string\n\
         value: \"Web Fixture\""
    );
    let calls = s.web.calls();
    let call = calls.last().unwrap();
    assert_eq!(
        (
            call.operation,
            call.page.as_deref(),
            call.argument.as_deref()
        ),
        ("evaluate", Some("PID:7/1"), Some("document.title"))
    );
    let line = s.h.feed.finished().last().unwrap().clone();
    assert_eq!(line.summary, "Ran JavaScript: document.title");
    assert_eq!(line.tool, "evaluate_webview_js");
}

#[tokio::test]
async fn a_script_is_asked_every_time_whatever_the_session_was_told() {
    let s = setup_with(vec![
        Some(ApprovalDecision::AllowForSession),
        Some(ApprovalDecision::AllowAlways),
        Some(ApprovalDecision::AllowOnce),
    ]);
    s.web.evaluation_for(
        "document.title",
        WebEvaluation {
            page: fixture_page(),
            js_type: "string".into(),
            subtype: None,
            value_json: Some("\"Web Fixture\"".into()),
            description: None,
            thrown: false,
        },
    );
    for _ in 0..3 {
        s.h.text(
            "evaluate_webview_js",
            json!({"expression": "document.title"}),
        )
        .await;
    }
    let asked = s.h.approvals.asked.lock().unwrap().clone();
    assert_eq!(
        asked.len(),
        3,
        "an answer for the session covers no later script"
    );
    for request in &asked {
        assert!(request.asked_every_time);
        assert!(request.can_stop_asking);
        assert!(!request.erases_data);
        assert_eq!(request.action_key, "evaluate_webview_js");
    }
}

#[tokio::test]
async fn a_script_without_a_value_gives_its_description_and_one_that_threw_fails() {
    // A script is asked about every time, so each of the three calls is allowed once.
    let s = setup_with(vec![Some(ApprovalDecision::AllowOnce); 3]);
    s.web.evaluation_for(
        "document.body",
        WebEvaluation {
            page: fixture_page(),
            js_type: "object".into(),
            subtype: Some("node".into()),
            value_json: None,
            description: Some("[object HTMLBodyElement]".into()),
            thrown: false,
        },
    );
    let text =
        s.h.text(
            "evaluate_webview_js",
            json!({"expression": "document.body"}),
        )
        .await;
    assert!(
        text.contains("type: object (node)\ndescription: [object HTMLBodyElement]"),
        "{text}"
    );
    let text =
        s.h.text("evaluate_webview_js", json!({"expression": "void 0"}))
            .await;
    assert!(text.contains("type: undefined\nvalue: undefined"), "{text}");

    s.web.evaluation_for(
        "nope.missing",
        WebEvaluation {
            page: fixture_page(),
            js_type: "object".into(),
            subtype: Some("error".into()),
            value_json: None,
            description: Some("ReferenceError: Can't find variable: nope".into()),
            thrown: true,
        },
    );
    let message = failure(
        s.h.call("evaluate_webview_js", json!({"expression": "nope.missing"}))
            .await,
    );
    assert!(
        message.starts_with("The script threw in PID:7/1")
            && message.ends_with("ReferenceError: Can't find variable: nope"),
        "{message}"
    );
    // Asked every time: once for each of the three scripts.
    assert_eq!(s.h.approvals.asked_titles().len(), 3);
}

#[tokio::test]
async fn list_webviews_groups_pages_by_app() {
    let s = setup();
    let text = s.h.text("list_webviews", json!({})).await;
    assert_eq!(
        text,
        "1 inspectable web view on Fake iPhone. Pass an id as page to the other web tools.\n\
         \n\
         Fixture (dev.example.Fixture), frontmost:\n\
         - PID:7/1: page \"Web Fixture\" http://127.0.0.1:8000/index.html"
    );
    let line = s.h.feed.finished().last().unwrap().clone();
    assert_eq!(line.summary, "Listed 1 web view");
    assert_eq!(line.tool, "list_webviews");
    assert_eq!(line.device_id.as_deref(), Some(DEVICE));
}

#[tokio::test]
async fn an_empty_listing_says_why_and_what_to_do() {
    let s = setup();
    s.web.list(
        DEVICE,
        WebListing {
            apps: vec![],
            empty: Some(WebEmpty::NoApplications),
        },
    );
    let output = s.h.call("list_webviews", json!({})).await.unwrap();
    assert!(!output.is_error);
    assert!(
        output.joined_text().contains("open a page in Safari"),
        "{}",
        output.joined_text()
    );
    s.web.list(
        DEVICE,
        WebListing {
            apps: vec![],
            empty: Some(WebEmpty::NoInspectablePages {
                apps: vec!["Fixture".into()],
            }),
        },
    );
    let text = s.h.text("list_webviews", json!({})).await;
    assert!(text.contains("isInspectable = true"), "{text}");
    assert_eq!(s.h.feed.finished().last().unwrap().summary, "No web views");
    // The other tools say so as an error, with the same advice.
    let message = failure(s.h.call("get_webview_html", json!({})).await);
    assert!(
        message.starts_with("There are no inspectable web views on Fake iPhone.")
            && message.contains("isInspectable = true"),
        "{message}"
    );
}

#[tokio::test]
async fn inspect_webview_element_gives_the_point_to_tap() {
    let s = setup();
    s.web.element_for("#target", button(true));
    let text =
        s.h.text("inspect_webview_element", json!({"selector": "#target"}))
            .await;
    assert!(text.contains("<button> on PID:7/1"), "{text}");
    assert!(
        text.contains("tap_point: x 100, y 352 (in the device's points)"),
        "{text}"
    );
    assert!(text.contains("attributes: id=\"target\""), "{text}");
    let calls = s.web.calls();
    let call = calls.last().unwrap();
    assert_eq!((call.operation, call.page.as_deref()), ("element", None));
    let line = s.h.feed.finished().last().unwrap().clone();
    assert_eq!(line.summary, "Inspected “#target”: tap at 100, 352");
}

#[tokio::test]
async fn inspect_webview_element_finds_what_is_at_a_point() {
    let s = setup();
    let mut found = button(true);
    found.selector = Some("#target".into());
    s.web.element_for("100,352", found);
    let text =
        s.h.text("inspect_webview_element", json!({"x": 100, "y": 352}))
            .await;
    assert!(text.contains("the element at x 100, y 352."), "{text}");
    assert!(text.contains("\nselector: #target\n"), "{text}");
    let calls = s.web.calls();
    let call = calls.last().unwrap();
    assert_eq!(
        (call.operation, call.argument.as_deref()),
        ("element_at", Some("100,352"))
    );
    let line = s.h.feed.finished().last().unwrap().clone();
    assert_eq!(line.summary, "Inspected “#target”: tap at 100, 352");
    // Reading what is at a point asks nobody.
    assert!(s.h.approvals.asked_titles().is_empty());

    let message = failure(
        s.h.call("inspect_webview_element", json!({"x": 1, "y": 1}))
            .await,
    );
    assert!(
        message.starts_with("No element of the web view is at that point on Fake iPhone."),
        "{message}"
    );
}

#[tokio::test]
async fn an_element_below_the_fold_says_to_scroll_and_one_without_a_frame_says_why() {
    let s = setup();
    s.web.element_for("#far", button(false));
    let text =
        s.h.text("inspect_webview_element", json!({"selector": "#far"}))
            .await;
    assert!(text.contains("is below the visible part"), "{text}");
    assert!(!text.contains("tap_point: x"), "{text}");
    assert!(
        s.h.feed
            .finished()
            .last()
            .unwrap()
            .summary
            .ends_with("out of view")
    );

    let mut unframed = button(true);
    unframed.web_view_frame = None;
    unframed.screen_rect = None;
    unframed.tap_point = None;
    s.web.element_for("#unframed", unframed);
    let text =
        s.h.text("inspect_webview_element", json!({"selector": "#unframed"}))
            .await;
    assert!(
        text.contains("rect in the page (CSS pixels): x 40, y 200"),
        "{text}"
    );
    assert!(text.contains("No tap point could be worked out"), "{text}");
    assert!(
        s.h.feed
            .finished()
            .last()
            .unwrap()
            .summary
            .ends_with("no tap point")
    );
}

#[tokio::test]
async fn get_webview_html_cuts_to_max_length_and_says_so() {
    let s = setup();
    let html = format!("<p>{}</p>", "x".repeat(50_000));
    s.web.html_for("", &html, 0);
    s.web.html_for("p", "<p>short</p>", 2);
    let default = s.h.text("get_webview_html", json!({})).await;
    assert!(
        default.contains("[Cut at 20000 of 50007 characters."),
        "{}",
        &default[default.len() - 140..]
    );
    let small =
        s.h.text("get_webview_html", json!({"max_length": 10}))
            .await;
    assert!(
        small.contains("\n<p>xxxxxxx\n[Cut at 10 of 50007 characters."),
        "{small}"
    );
    let selected =
        s.h.text(
            "get_webview_html",
            json!({"selector": "p", "page": "Fixture"}),
        )
        .await;
    assert!(
        selected.contains("(2 elements match; this is the first):\n<p>short</p>"),
        "{selected}"
    );
    assert!(!selected.contains("Cut at"));
    assert_eq!(
        s.web.calls().last().unwrap().page.as_deref(),
        Some("Fixture")
    );
    assert_eq!(
        s.h.feed.finished().last().unwrap().summary,
        "Read 12 characters of HTML"
    );
}

#[tokio::test]
async fn get_webview_console_returns_the_newest_messages_last() {
    let s = setup();
    s.web.console_of(
        DEVICE,
        (1..=4)
            .map(|n| WebConsoleMessage {
                level: if n == 4 { "error" } else { "log" }.into(),
                source: "console-api".into(),
                text: format!("message {n}"),
                url: None,
                line: None,
                repeat_count: 1,
            })
            .collect(),
    );
    let text = s.h.text("get_webview_console", json!({"limit": 2})).await;
    assert!(
        text.contains("The newest 2 of 4 console messages"),
        "{text}"
    );
    let lines: Vec<&str> = text.lines().skip(1).collect();
    assert_eq!(
        lines,
        [
            "[log] message 3 (console-api)",
            "[error] message 4 (console-api)"
        ]
    );
    let all = s.h.text("get_webview_console", json!({})).await;
    assert!(all.starts_with("4 console messages"), "{all}");
    assert_eq!(
        s.h.feed.finished().last().unwrap().summary,
        "Read 4 console messages"
    );
}

#[tokio::test]
async fn with_several_pages_the_agent_must_choose_and_gets_the_choices() {
    let s = setup();
    s.web.list(
        DEVICE,
        listing(vec![
            fixture_page(),
            page("PID:7/2", "Second", "http://127.0.0.1:8000/second.html"),
        ]),
    );
    s.web.html_for("", "<html></html>", 0);
    let message = failure(s.h.call("get_webview_html", json!({})).await);
    assert!(
        message.contains("has 2 inspectable web views, so say which one with page")
            && message.contains("- PID:7/1: page \"Web Fixture\"")
            && message.contains("- PID:7/2: page \"Second\""),
        "{message}"
    );
    let text =
        s.h.text("get_webview_html", json!({"page": "PID:7/2"}))
            .await;
    assert!(text.contains("PID:7/2"), "{text}");
    let message = failure(
        s.h.call("get_webview_html", json!({"page": "nothing"}))
            .await,
    );
    assert!(
        message.starts_with(
            "No inspectable page on Fake iPhone matches \"nothing\". Pass one of these as page"
        ) && message.contains("PID:7/2"),
        "{message}"
    );
}

#[tokio::test]
async fn host_errors_become_messages_an_agent_can_act_on() {
    let s = setup();
    let cases = [
        (
            WebError::ElementNotFound("#gone".into()),
            "No element matches \"#gone\" in the page.",
        ),
        (
            WebError::TimedOut("the page to load".into()),
            "Timed out waiting for the page to load on Fake iPhone.",
        ),
        (
            WebError::PageNotAnswering,
            "The page on Fake iPhone stopped answering.",
        ),
        (WebError::PageClosed, "The page on Fake iPhone closed while"),
        (
            WebError::Disconnected,
            "The connection to the web inspector service of Fake iPhone closed.",
        ),
        (
            WebError::ServiceUnavailable("the simulator is not booted.".into()),
            "The web inspector service of Fake iPhone is not available: the simulator is not booted.",
        ),
        (WebError::Failed("Something odd.".into()), "Something odd."),
    ];
    for (error, expected) in cases {
        s.web.fail(Some(error));
        let message = failure(
            s.h.call("inspect_webview_element", json!({"selector": "#x"}))
                .await,
        );
        assert!(message.starts_with(expected), "{message}");
    }
    s.web.fail(Some(WebError::PageNotAnswering));
    let message = failure(s.h.call("get_webview_console", json!({})).await);
    assert!(
        message.contains("Reloading the page or relaunching the app usually brings it back"),
        "{message}"
    );
    s.web.fail(Some(WebError::Cancelled));
    assert!(matches!(
        s.h.call("list_webviews", json!({})).await,
        Err(ToolFailure::Cancelled)
    ));
    // A failure is recorded as one.
    s.web.fail(Some(WebError::PageClosed));
    let _ = s.h.call("list_webviews", json!({})).await;
    assert!(matches!(
        s.h.feed.finished().last().unwrap().outcome,
        ActivityOutcome::Failed(_)
    ));
}

#[tokio::test]
async fn real_and_android_devices_get_a_simulators_only_error() {
    let s = setup_with(vec![Some(ApprovalDecision::AllowOnce)]);
    let mut devices = sample_devices("fake");
    let mut pixel = devices[0].clone();
    pixel.id = "FAKE-PIXEL".into();
    pixel.name = "Fake Pixel".into();
    pixel.platform = DevicePlatform::Android;
    pixel.kind = DeviceKind::Emulator;
    devices.push(pixel);
    let mut phone = devices[2].clone();
    phone.state = tether_core::model::DeviceState::Booted;
    phone.unavailability_reason = None;
    devices[2] = phone;
    s.h.backend.set_devices(devices);
    for (device, fragment) in [
        ("FAKE-PIXEL", "an Android device"),
        ("FAKE-PHONE", "a real device"),
    ] {
        for (tool, args) in [
            ("list_webviews", json!({"device": device})),
            (
                "inspect_webview_element",
                json!({"device": device, "selector": "a"}),
            ),
            ("get_webview_html", json!({"device": device})),
            ("get_webview_console", json!({"device": device})),
            (
                "evaluate_webview_js",
                json!({"device": device, "expression": "1"}),
            ),
        ] {
            let message = failure(s.h.call(tool, args).await);
            assert!(
                message.starts_with(&format!("{tool} works on simulators only for now"))
                    && message.contains(fragment),
                "{message}"
            );
        }
    }
    assert!(s.web.calls().is_empty(), "{:?}", s.web.calls());
}

#[tokio::test]
async fn arguments_are_checked_before_the_host_is_asked() {
    let s = setup_with(vec![Some(ApprovalDecision::AllowOnce)]);
    let bad = [
        ("inspect_webview_element", json!({})),
        ("inspect_webview_element", json!({"selector": ""})),
        ("inspect_webview_element", json!({"selector": 1})),
        ("inspect_webview_element", json!({"x": 10})),
        ("inspect_webview_element", json!({"y": 10})),
        (
            "inspect_webview_element",
            json!({"selector": "a", "x": 10, "y": 10}),
        ),
        ("get_webview_html", json!({"max_length": 0})),
        ("get_webview_html", json!({"max_length": 2.5})),
        ("get_webview_html", json!({"selector": 4})),
        ("get_webview_console", json!({"limit": 0})),
        ("get_webview_console", json!({"limit": 5000})),
        ("evaluate_webview_js", json!({})),
        ("evaluate_webview_js", json!({"expression": ""})),
        ("evaluate_webview_js", json!({"expression": "   "})),
        ("evaluate_webview_js", json!({"expression": "1", "page": 3})),
    ];
    for (tool, args) in bad {
        match s.h.call(tool, args.clone()).await {
            Err(ToolFailure::Invalid(message)) => {
                assert!(message.starts_with(&format!("{tool}: ")), "{message}")
            }
            other => panic!("{tool} {args}: {other:?}"),
        }
    }
    assert!(s.web.calls().is_empty());
    assert!(s.h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn the_web_tools_work_as_batch_steps() {
    let s = setup();
    s.web.element_for("#target", button(true));
    let text =
        s.h.text(
            "batch",
            json!({"steps": [
                {"tool": "list_webviews"},
                {"tool": "inspect_webview_element", "arguments": {"selector": "#target"}},
            ]}),
        )
        .await;
    assert!(
        text.contains("Step 1 (list_webviews): 1 inspectable web view"),
        "{text}"
    );
    assert!(
        text.contains("Step 2 (inspect_webview_element): <button>"),
        "{text}"
    );
}

#[test]
fn the_catalog_describes_the_tools() {
    let names: Vec<&str> = WEB_TOOLS.iter().map(|t| t.name()).collect();
    assert_eq!(
        names,
        [
            "list_webviews",
            "inspect_webview_element",
            "get_webview_html",
            "get_webview_console",
            "evaluate_webview_js"
        ]
    );
    for tool in WEB_TOOLS {
        let schema = serde_json::Value::Object(tool.input_schema());
        assert_eq!(schema["properties"]["device"]["type"], "string");
        assert_eq!(
            schema["properties"].get("page").is_some(),
            tool != Tool::ListWebviews,
            "{}",
            tool.name()
        );
        // Taking the device's turn: two agents do not attach to a page at once.
        assert!(tool.is_serialized(), "{}", tool.name());
        let description = tool.description();
        assert!(description.contains("simulator"), "{}", tool.name());
        assert!(description.contains("Android"), "{}", tool.name());
        assert_eq!(
            tool.annotations().read_only,
            tool != Tool::EvaluateWebviewJs,
            "{}",
            tool.name()
        );
    }
    // Either a selector or a point, so the schema requires neither.
    let element = serde_json::Value::Object(Tool::InspectWebviewElement.input_schema());
    assert!(element["required"].is_null());
    for key in ["selector", "x", "y"] {
        assert!(element["properties"][key].is_object(), "{key}");
    }
    assert_eq!(
        serde_json::Value::Object(Tool::EvaluateWebviewJs.input_schema())["required"],
        json!(["expression"])
    );
    assert!(Tool::InspectWebviewElement.description().contains("tap"));
    assert!(Tool::ListWebviews.description().contains("isInspectable"));
    assert!(
        Tool::EvaluateWebviewJs
            .description()
            .contains("asked each time unless they chose not to be asked again")
    );
    assert!(tether_core::tools::catalog::instructions().contains("inspect_webview_element"));
}
