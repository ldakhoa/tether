import CoreGraphics
import Foundation
import TetherCore
import TetherCoreTesting
import TetherInspector
import TetherInspectorTesting

/// What the inspector finds on Lakeside's devices in the `--demo` app: the apps installed, the
/// log lines and crash Lakeside writes, the bookings it sends, its Xcode project, the push and
/// links its README lists, an audit of the screen shown, and an agent's calls testing it. All of
/// it is taken from `Tools/LakesideDemo` and its README.
enum LakesideContent {
    // MARK: Apps

    /// Lakeside first among the developer's apps, and the simulator's own apps.
    static let apps: [AppInfo] = [
        AppInfo(bundleID: Lakeside.bundleID, name: Lakeside.name, version: Lakeside.version, isDeveloperApp: true),
    ] + systemApps.map { AppInfo(bundleID: $0.1, name: $0.0, version: "26.3", isSystemApp: true) }

    private static let systemApps: [(String, String)] = [
        ("Calendar", "com.apple.mobilecal"), ("Contacts", "com.apple.MobileAddressBook"), ("Files", "com.apple.DocumentsApp"),
        ("Health", "com.apple.Health"), ("Maps", "com.apple.Maps"), ("Messages", "com.apple.MobileSMS"),
        ("News", "com.apple.news"), ("Passwords", "com.apple.Passwords"), ("Photos", "com.apple.mobileslideshow"),
        ("Reminders", "com.apple.reminders"), ("Safari", "com.apple.mobilesafari"), ("Settings", "com.apple.Preferences"),
        ("Shortcuts", "com.apple.shortcuts"), ("Wallet", "com.apple.Passbook"), ("Watch", "com.apple.Bridge"),
    ]

    /// Lakeside's Android app, and a few of the emulator's own.
    static let androidApps: [AppInfo] = [
        AppInfo(bundleID: Lakeside.androidPackage, name: Lakeside.name, version: Lakeside.version, isDeveloperApp: true),
        AppInfo(bundleID: "com.android.chrome", name: "Chrome", isSystemApp: true),
        AppInfo(bundleID: "com.google.android.apps.maps", name: "Maps", isSystemApp: true),
        AppInfo(bundleID: "com.google.android.apps.photos", name: "Photos", isSystemApp: true),
        AppInfo(bundleID: "com.android.settings", name: "Settings", isSystemApp: true),
    ]

    /// Lakeside's watch app, and a few of the watch's own.
    static let watchApps: [AppInfo] = [
        AppInfo(bundleID: Lakeside.watchBundleID, name: Lakeside.name, version: Lakeside.version, isDeveloperApp: true),
        AppInfo(bundleID: "com.apple.NanoMaps", name: "Maps", version: "26.3", isSystemApp: true),
        AppInfo(bundleID: "com.apple.NanoWorldClock", name: "World Clock", version: "26.3", isSystemApp: true),
        AppInfo(bundleID: "com.apple.NanoSettings", name: "Settings", version: "26.3", isSystemApp: true),
    ]

    // MARK: Reports and logs

    /// When the demo's crash happened, a few minutes before the demo starts; the log lines lead
    /// up to it.
    static func crashDate(now: Date = .now) -> Date { now.addingTimeInterval(-7 * 60) }

    private static func stamp(_ date: Date) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd-HHmmss"
        return formatter.string(from: date)
    }

    /// The crash `lakeside-demo://crash` causes, a hang from a day before, and a system report.
    static func reports(now: Date = .now) -> [DiagnosticReport] {
        let crash = crashDate(now: now)
        let hang = now.addingTimeInterval(-26 * 3600)
        let jetsam = now.addingTimeInterval(-3 * 86_400)
        return [
            DiagnosticReport(
                id: "\(Lakeside.processName)-\(stamp(crash)).ips", kind: .crash, name: "\(Lakeside.processName)-\(stamp(crash)).ips",
                processName: Lakeside.processName, bundleID: Lakeside.bundleID, date: crash
            ),
            DiagnosticReport(
                id: "\(Lakeside.processName)-\(stamp(hang)).hang", kind: .hang, name: "\(Lakeside.processName)-\(stamp(hang)).hang",
                processName: Lakeside.processName, bundleID: Lakeside.bundleID, date: hang
            ),
            DiagnosticReport(
                id: "JetsamEvent-\(stamp(jetsam)).ips", kind: .diagnostic, name: "JetsamEvent-\(stamp(jetsam)).ips",
                processName: "JetsamEvent", date: jetsam
            ),
        ]
    }

    /// What reading the crash report gives: the `.ips` of Lakeside's `fatalError` in
    /// `DemoModel.open(_:)`, reached from the scene delegate opening the link.
    static func reportContents(osVersion: String, now: Date = .now) -> [DiagnosticReport.ID: Data] {
        let crash = crashDate(now: now)
        let id = "\(Lakeside.processName)-\(stamp(crash)).ips"
        let timestamp: String = {
            let formatter = DateFormatter()
            formatter.locale = Locale(identifier: "en_US_POSIX")
            formatter.dateFormat = "yyyy-MM-dd HH:mm:ss.SS Z"
            return formatter.string(from: crash)
        }()
        let message = "LakesideDemo/DemoModel.swift:154: Fatal error: Lakeside demo crash (lakeside-demo://crash)"
        let header: [String: Any] = [
            "app_name": Lakeside.processName, "timestamp": timestamp, "app_version": Lakeside.version, "build_version": "1",
            "bundleID": Lakeside.bundleID, "bug_type": "309", "os_version": "iPhone OS \(osVersion)", "name": Lakeside.processName,
        ]
        let frames: [[String: Any]] = [
            ["imageIndex": 1, "symbol": "_assertionFailure(_:_:file:line:flags:)", "symbolLocation": 172],
            ["imageIndex": 0, "symbol": "DemoModel.open(_:)", "symbolLocation": 1_544, "sourceFile": "DemoModel.swift", "sourceLine": 154],
            ["imageIndex": 0, "symbol": "SceneDelegate.scene(_:openURLContexts:)", "symbolLocation": 260, "sourceFile": "LakesideApp.swift", "sourceLine": 57],
            ["imageIndex": 2, "symbol": "-[UIScene _openURLContexts:]", "symbolLocation": 196],
            ["imageIndex": 2, "symbol": "UIApplicationMain", "symbolLocation": 148],
            ["imageIndex": 0, "symbol": "main", "symbolLocation": 64, "sourceFile": "LakesideApp.swift", "sourceLine": 4],
        ]
        let body: [String: Any] = [
            "procName": Lakeside.processName,
            "bundleInfo": ["CFBundleIdentifier": Lakeside.bundleID, "CFBundleShortVersionString": Lakeside.version, "CFBundleVersion": "1"],
            "exception": ["type": "EXC_BREAKPOINT", "signal": "SIGTRAP", "codes": "0x0000000000000001, 0x00000001a3c4e2f8"],
            "termination": ["indicator": "Trace/BPT trap: 5", "namespace": "SIGNAL"],
            "asi": ["libswiftCore.dylib": [message]],
            "faultingThread": 0,
            "threads": [["triggered": true, "queue": "com.apple.main-thread", "frames": frames]],
            "usedImages": [["name": Lakeside.processName, "arch": "arm64"], ["name": "libswiftCore.dylib", "arch": "arm64"], ["name": "UIKitCore", "arch": "arm64"]],
        ]
        func line(_ object: [String: Any]) -> String {
            String(decoding: (try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys, .withoutEscapingSlashes])) ?? Data(), as: UTF8.self)
        }
        return [id: Data((line(header) + "\n" + line(body)).utf8)]
    }

    /// The lines Lakeside writes (subsystem `com.example.LakesideDemo`, category `app`; tag
    /// `Lakeside` on Android) for a run that signs in, saves the cabin, books it, is turned down
    /// once by the fixture server, and ends in `lakeside-demo://crash`, with the system's lines
    /// around them.
    static func logs(platform: DevicePlatform, now: Date = .now) -> [LogEntry] {
        let android = platform == .android
        let process = android ? Lakeside.androidPackage : Lakeside.processName
        let subsystem = android ? nil : Lakeside.bundleID
        let category = android ? "Lakeside" : "app"
        let start = crashDate(now: now).addingTimeInterval(-170)
        var entries: [LogEntry] = []
        func app(_ seconds: Double, _ message: String, _ level: LogLevel = .info) {
            entries.append(LogEntry(
                date: start.addingTimeInterval(seconds), level: level, process: process, processID: 48_213,
                subsystem: subsystem, category: category, message: message))
        }
        func system(_ seconds: Double, _ process: String, _ id: Int32, _ message: String) {
            entries.append(LogEntry(date: start.addingTimeInterval(seconds), level: .notice, process: process, processID: id, message: message))
        }
        let server = "http://127.0.0.1:8787"
        system(0, android ? "ActivityManager" : "SpringBoard", 61, android
            ? "Start proc 48213:\(Lakeside.androidPackage)/u0a190 for next-top-activity"
            : "Bootstrapping \(Lakeside.bundleID) with intent foreground-interactive")
        app(0.4, "launch screen=start signedIn=no scenario=success server=\(server) remember=yes language=en")
        app(21.2, "sign_in ok")
        app(21.3, "session stored")
        app(34.8, "favorite saved")
        app(41.0, "reserve start attempt=1")
        app(41.3, "reserve booked id=LK-2048 duration_ms=286")
        app(41.3, "trips saved count=1")
        app(62.5, "deep_link configure")
        app(62.6, "launch screen=start signedIn=yes scenario=reject server=\(server) remember=yes language=en")
        app(70.1, "reserve start attempt=2")
        app(70.2, "reserve failed status=422 duration_ms=118", .error)
        app(96.4, "notifications granted")
        app(96.5, "reminder scheduled")
        app(121.0, "location granted")
        app(122.7, "distance km=4.2")
        app(140.9, "deep_link trip")
        app(152.3, "rules loaded")
        app(170.0, "deep_link crash")
        system(170.4, android ? "ActivityManager" : "SpringBoard", 61, android
            ? "Process \(Lakeside.androidPackage) (pid 48213) has died: fg TOP"
            : "Application \(Lakeside.bundleID) exited abnormally with signal 5: Trace/BPT trap: 5")
        return entries
    }

    // MARK: Network

    /// Where Lakeside sends its bookings: the fixture server its README runs on the Mac.
    static let server = "http://127.0.0.1:8787"

    /// Loads what Tether's proxy recorded while Lakeside booked: the first booking, one the
    /// fixture server turned down (`-LakesideScenario reject`), one sent with the network off, and
    /// one still on its way under 3G conditions. Capture is on, with those conditions.
    static func loadTraffic(into service: FakeNetworkCaptureService, for deviceID: DeviceID, platform: String = "ios", now: Date = .now) {
        let start = crashDate(now: now).addingTimeInterval(-130)
        func at(_ seconds: Double) -> Date { start.addingTimeInterval(seconds) }
        let json = "application/json; charset=utf-8"
        func requestHeaders(scenario: String, attempt: Int) -> [NetworkHeader] {
            [
                NetworkHeader(name: "Content-Type", value: "application/json"),
                NetworkHeader(name: "Accept", value: "*/*"),
                NetworkHeader(name: "X-Lakeside-Platform", value: platform),
                NetworkHeader(name: "X-Lakeside-Scenario", value: scenario),
                NetworkHeader(name: "X-Lakeside-Attempt", value: "\(attempt)"),
                NetworkHeader(name: "User-Agent", value: platform == "ios" ? "LakesideDemo/1 CFNetwork/3860.100.1 Darwin/26.3.0" : "okhttp/4.12.0"),
            ]
        }
        func responseHeaders(length: Int) -> [NetworkHeader] {
            [
                NetworkHeader(name: "Content-Type", value: json),
                NetworkHeader(name: "Content-Length", value: "\(length)"),
                NetworkHeader(name: "Server", value: "BaseHTTP/0.6 Python/3.13"),
            ]
        }
        func body(attempt: Int) -> Data {
            Data(#"{"listingId":"lakeside-cabin","checkIn":"2027-06-12","checkOut":"2027-06-15","guests":2,"total":384,"currency":"USD","platform":"\#(platform)","attempt":\#(attempt)}"#.utf8)
        }
        let booked = Data(#"{"id":"LK-2048","status":"confirmed","listingId":"lakeside-cabin","checkIn":"2027-06-12","checkOut":"2027-06-15","guests":2,"total":384,"currency":"USD"}"#.utf8)
        let rejected = Data(#"{"error":"dates_unavailable","message":"Jun 12 – 15 is no longer available."}"#.utf8)
        let url = "\(server)/bookings"
        let host = "127.0.0.1"
        let requests = [
            NetworkRequest(
                id: 1, deviceID: deviceID, state: .completed, method: "POST", url: url, host: host, httpVersion: "HTTP/1.1",
                requestHeaders: requestHeaders(scenario: "success", attempt: 1), requestBodySize: Int64(body(attempt: 1).count),
                status: 201, responseHeaders: responseHeaders(length: booked.count), responseBodySize: Int64(booked.count),
                startedAt: at(0), respondedAt: at(0.27), finishedAt: at(0.286)
            ),
            NetworkRequest(
                id: 2, deviceID: deviceID, state: .completed, method: "POST", url: url, host: host, httpVersion: "HTTP/1.1",
                requestHeaders: requestHeaders(scenario: "reject", attempt: 2), requestBodySize: Int64(body(attempt: 2).count),
                status: 422, responseHeaders: responseHeaders(length: rejected.count), responseBodySize: Int64(rejected.count),
                startedAt: at(29.1), respondedAt: at(29.21), finishedAt: at(29.218)
            ),
            NetworkRequest(
                id: 3, deviceID: deviceID, state: .failed("The Internet connection appears to be offline."), method: "POST",
                url: url, host: host, requestHeaders: requestHeaders(scenario: "success", attempt: 3),
                requestBodySize: Int64(body(attempt: 3).count), startedAt: at(64.0), finishedAt: at(64.002),
                conditions: "Offline"
            ),
            NetworkRequest(
                id: 4, deviceID: deviceID, state: .completed, method: "POST", url: url, host: host, httpVersion: "HTTP/1.1",
                requestHeaders: requestHeaders(scenario: "success", attempt: 4), requestBodySize: Int64(body(attempt: 4).count),
                status: 201, responseHeaders: responseHeaders(length: booked.count), responseBodySize: Int64(booked.count),
                startedAt: at(88.4), respondedAt: at(89.1), finishedAt: at(89.12), conditions: "3G, +100 ms, 780 down / 330 up kbit/s"
            ),
        ]
        service.setRequests(requests, for: deviceID)
        for request in requests {
            let attempt = Int(request.id)
            service.setBody(NetworkBody(data: body(attempt: attempt), contentType: "application/json"), .request, of: request.id)
        }
        service.setBody(NetworkBody(data: booked, contentType: json), .response, of: 1)
        service.setBody(NetworkBody(data: rejected, contentType: json), .response, of: 2)
        service.setBody(NetworkBody(data: booked, contentType: json), .response, of: 4)
        let conditions = NetworkConditions.Preset.threeG.conditions
        service.updateStatus(of: deviceID) {
            $0.isCapturing = true
            $0.proxyHost = $0.proxyHost ?? "127.0.0.1"
            $0.proxyPort = $0.proxyPort ?? 9090
            $0.hasSeenTraffic = true
            $0.certificateTrust = .trusted
            $0.conditions = conditions
        }
    }

    // MARK: Build

    /// Lakeside's Xcode workspace, where someone who cloned Tether would have it.
    static let workspaceURL = URL(filePath: "/Users/someone/Developer/tether/Tools/LakesideDemo/Lakeside.xcworkspace")

    /// Builds Lakeside's two schemes: the iOS app and the watch app.
    static func buildService() -> FakeBuildService {
        FakeBuildService(
            schemes: ["Lakeside", "Lakeside Watch"],
            products: [
                "Lakeside": FakeBuildService.Product(bundleID: Lakeside.bundleID, name: Lakeside.processName),
                "Lakeside Watch": FakeBuildService.Product(bundleID: Lakeside.watchBundleID, name: "LakesideWatch"),
            ])
    }

    /// The Build tab opens on Lakeside's workspace and scheme, for every device.
    @MainActor
    static func buildSettings(for devices: [DeviceDescriptor]) -> InMemoryBuildSettingsStore {
        InMemoryBuildSettingsStore(Dictionary(uniqueKeysWithValues: devices.map {
            ($0.id, RememberedBuildSettings(projectURL: workspaceURL, scheme: "Lakeside"))
        }))
    }

    static func buildHistory(now: Date = .now) -> FakeBuildHistoryService {
        FakeBuildHistoryService.demo(now: now, project: "Lakeside.xcworkspace", schemes: ("Lakeside", "Lakeside Watch"))
    }

    // MARK: App actions

    /// The push Lakeside ships (`Assets/trip-push.apns`), and the links its README lists.
    @MainActor
    static func appActions() -> InMemoryAppActionsStore {
        InMemoryAppActionsStore(
            payloads: [SavedPushPayload(name: "Check-in reminder", json: tripPush)],
            links: [
                SavedDeepLink(name: "Trip", url: "lakeside-demo://trip"),
                SavedDeepLink(name: "Stays", url: "lakeside-demo://stays"),
                SavedDeepLink(name: "Turn bookings down", url: "lakeside-demo://configure?scenario=reject"),
                SavedDeepLink(name: "Crash", url: "lakeside-demo://crash"),
            ]
        )
    }

    /// `Tools/LakesideDemo/Assets/trip-push.apns`.
    static let tripPush = """
        {
          "Simulator Target Bundle": "com.example.LakesideDemo",
          "aps": {
            "alert": {
              "title": "Check-in opens tomorrow",
              "body": "Lakeside Cabin, Jun 12 – 15. Confirmation LK-2048."
            },
            "sound": "default"
          },
          "link": "lakeside-demo://trip"
        }
        """

    // MARK: Accessibility

    /// What Tether's audit reports on the listing when Lakeside runs with
    /// `-LakesideAuditFaults YES`, the three faults its README describes: Save to favorites drawn
    /// at 24 points with no larger hit area, "Dolomites, Italy" in a grey with too little
    /// contrast against the sheet, and the photo without a label. The titles and advice are the
    /// audit's own. VoiceOver goes through the iPhone's elements in reading order, the photo
    /// without its label.
    static func accessibility(appearance: Appearance = .dark, screens: LakesideScreens = .main) -> FakeAccessibilityService {
        let elements = screens.layout(of: .iPhone).elements
        func element(_ identifier: String) -> LakesideScreens.Element? { elements.first { $0.identifier == identifier } }
        func audited(_ element: LakesideScreens.Element, label: String?? = .none, frame: CGRect? = nil) -> AccessibilityAuditElement {
            AccessibilityAuditElement(
                role: element.role, label: label ?? element.label, identifier: element.identifier, frame: frame ?? element.rect)
        }
        var issues: [AccessibilityIssue] = []
        if let save = element("save_favorite") {
            let small = CGRect(x: save.rect.midX - 12, y: save.rect.midY - 12, width: 24, height: 24)
            issues.append(AccessibilityIssue(
                id: "touch-target-1", check: "touch-target", severity: .error, elements: [audited(save, frame: small)],
                title: "Touch target is 24×24 pt, smaller than 44×44 pt",
                why: "Small targets are hard to hit for people with limited dexterity or tremor and easy to miss for everyone; Apple's guidelines ask for 44×44 pt and WCAG 2.2 for at least 24×24 pt.",
                fix: "Make the tappable area at least 44×44 pt, for example with padding or a larger content shape, while keeping the visible size if needed."
            ))
        }
        if let location = element("location") {
            // Lakeside's grey (`#B8BCC4`, `#4A4D55` in dark) against the sheet in the screenshot.
            let (ratio, colours) = appearance == .dark ? ("2.1", "#4A4D55 on #16171C") : ("1.9", "#B8BCC4 on #FFFFFF")
            issues.append(AccessibilityIssue(
                id: "contrast-1", check: "contrast", severity: .error, elements: [audited(location)],
                title: "Text contrast is about \(ratio):1, below 4.5:1",
                why: "Low-contrast text is hard to read for people with low vision or colour blindness, and for anyone in bright light. WCAG AA asks for 4.5:1, or 3:1 for large text.",
                fix: "Darken the text or lighten its background (or the reverse in Dark Mode); system colours such as label and secondaryLabel adapt for you. Check again with Increase Contrast on.",
                detail: "Estimated from the screenshot: \(colours), text about 15 pt", isEstimate: true
            ))
        }
        if let photo = element("photo_pager") {
            issues.append(AccessibilityIssue(
                id: "image-1", check: "image", severity: .warning, elements: [audited(photo, label: .some(nil))],
                title: "Image without a label is exposed to VoiceOver",
                why: "VoiceOver stops on it and says only \"Image\" (or reads its file name), so a listener cannot tell whether it matters.",
                fix: "Give it a label that says what it shows, or hide it from accessibility if it is decoration."
            ))
        }
        let texts = elements.filter { $0.role == "StaticText" }.count
        let report = AccessibilityAuditReport(
            issues: issues, elementsChecked: elements.count, contrastChecked: texts,
            notes: ["Contrast ratios are estimates read from the screenshot's pixels, not from the colours the app set."],
            text: "Accessibility audit: 2 errors, 1 warning, no notices among \(elements.count) elements on screen."
        )
        let stops = elements.map { element in
            let isPhoto = element.identifier == "photo_pager"
            let label = isPhoto ? nil : element.label
            let value = isPhoto ? nil : element.value
            let traits = element.isHeading ? ["Heading"] : (element.role == "Button" ? ["Button"] : [])
            let spoken = [label, value].compactMap { $0 } + (isPhoto ? ["Image"] : traits)
            return VoiceOverStop(
                role: element.isHeading ? "Heading" : element.role, identifier: element.identifier, frame: element.rect,
                label: label, value: value, traits: traits,
                announcement: spoken.joined(separator: ", "), isHeading: element.isHeading)
        }
        return FakeAccessibilityService(report: report, stops: stops)
    }

    // MARK: Agent

    /// The agent the demo's activity comes from, as Claude Code names itself to MCP servers.
    static let agent = AgentClient(name: "claude-code", version: "2.1.0")

    /// An agent's calls testing a booking on the iPhone a few minutes ago: launch Lakeside signed
    /// in, read the screen, save the cabin, reserve it, wait for the confirmation, check the
    /// request it sent and take a screenshot. Taps are at the controls' centres on the iPhone's
    /// screen.
    static func agentActivity(deviceID: DeviceID = Lakeside.iPhoneID, screens: LakesideScreens = .main, now: Date = .now) -> [AgentActivity] {
        let elements = screens.layout(of: .iPhone).elements
        func centre(_ identifier: String, _ fallback: CGPoint) -> String {
            let rect = elements.first { $0.identifier == identifier }?.rect
            let point = rect.map { CGPoint(x: $0.midX, y: $0.midY) } ?? fallback
            // An agent taps at whole points.
            return "(\(Int(point.x.rounded())), \(Int(point.y.rounded())))"
        }
        let calls: [(tool: String, summary: String, seconds: Double, outcome: AgentActivity.Outcome)] = [
            ("launch_app", "Launch \(Lakeside.bundleID)", 1.4, .succeeded),
            ("describe_ui", "Read UI tree", 0.3, .succeeded),
            ("tap", "Tap \(centre("save_favorite", CGPoint(x: 368, y: 88)))", 0.2, .succeeded),
            ("network_start", "Start network capture", 0.6, .succeeded),
            ("tap", "Tap \(centre("reserve", CGPoint(x: 201, y: 768)))", 0.2, .succeeded),
            ("wait_for", "Wait for \"You’re booked!\"", 0.9, .succeeded),
            ("network_requests", "List network requests", 0.1, .succeeded),
            ("logs", "Read logs", 0.4, .succeeded),
            ("screenshot", "Take screenshot", 0.3, .succeeded),
        ]
        var at = now.addingTimeInterval(-4 * 60)
        return calls.map { call in
            defer { at = at.addingTimeInterval(call.seconds + 2.5) }
            return AgentActivity(
                client: agent, tool: call.tool, summary: call.summary, deviceID: deviceID, startedAt: at,
                finishedAt: at.addingTimeInterval(call.seconds), outcome: call.outcome)
        }
    }
}
