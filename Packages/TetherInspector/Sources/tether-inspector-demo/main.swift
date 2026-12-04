import AppKit
import SwiftUI
import TetherCore
import TetherCoreTesting
import TetherInspector
import TetherInspectorTesting

// Shows the inspector tabs against a fake device, for looking at them without the app.
//
//   tether-inspector-demo [--tab apps|reports|build|settings|network|actions] [--appearance light|dark]
//                         [--width 320] [--height 680] [--scenario NAME]
//
// Scenarios: apps-installing, apps-install-failed, report, logs, build-running, build-failed,
// build-succeeded, settings-limited, settings-error, unsupported, network, network-empty,
// network-conditions, network-setup, network-rejected, network-detail, actions, actions-problem,
// actions-unsupported, actions-done.
// Prints WINDOW_ID=<n> once the window is on screen, for `screencapture -l`.

struct Options {
    var tab: TetherInspectorTab = .apps
    var appearance: NSAppearance.Name?
    var width: CGFloat = 320
    var height: CGFloat = 680
    var scenario: String?

    init(arguments: [String]) {
        var iterator = arguments.dropFirst().makeIterator()
        while let argument = iterator.next() {
            let value = iterator.next() ?? ""
            switch argument {
            case "--tab": tab = TetherInspectorTab(rawValue: value) ?? .apps
            case "--appearance": appearance = value == "dark" ? .darkAqua : value == "light" ? .aqua : nil
            case "--width": width = Double(value).map { CGFloat($0) } ?? width
            case "--height": height = Double(value).map { CGFloat($0) } ?? height
            case "--scenario": scenario = value
            default:
                FileHandle.standardError.write(Data("Unknown option \(argument)\n".utf8))
                exit(2)
            }
        }
    }
}

/// Summarises the fake `.ips` crash report: the exception and the first frame of the crashed thread.
struct DemoSummarizer: ReportSummarizer {
    func summary(of report: Data) -> String? {
        let lines = String(decoding: report, as: UTF8.self).split(separator: "\n", maxSplits: 1)
        guard lines.count == 2,
            let body = try? JSONSerialization.jsonObject(with: Data(lines[1].utf8)) as? [String: Any],
            let exception = body["exception"] as? [String: Any]
        else { return nil }
        var summary = "\(exception["type"] as? String ?? "Exception") (\(exception["signal"] as? String ?? "?"))"
        if let threads = body["threads"] as? [[String: Any]],
            let crashed = threads.first(where: { $0["triggered"] as? Bool == true }),
            let frame = (crashed["frames"] as? [[String: Any]])?.first,
            let symbol = frame["symbol"] as? String
        {
            summary += " in \(symbol)"
            if let file = frame["sourceFile"] as? String, let line = frame["sourceLine"] as? Int {
                summary += " at \(file):\(line)"
            }
        }
        return summary
    }
}

@MainActor
final class DemoState {
    let session: ScriptedSession
    let apps: AppsModel
    let reports: ReportsModel
    let build: BuildModel
    let settings: DeviceSettingsModel
    let buildService = FakeBuildService()
    let network: NetworkModel
    let networkService: FakeNetworkCaptureService
    let actionsSession: FakeAppActionsSession
    let actions: AppActionsModel

    init(scenario: String?) {
        let device = FakeBackend.sampleDevices()[0]
        let base = FakeSession(device: device)
        base.setApps([
            AppInfo(bundleID: "com.apple.mobilesafari", name: "Safari", version: "26.3", isSystemApp: true, processID: 812),
            AppInfo(bundleID: "com.apple.Preferences", name: "Settings", version: "26.3", isSystemApp: true),
            AppInfo(bundleID: "com.apple.Maps", name: "Maps", version: "26.3", isSystemApp: true),
            AppInfo(bundleID: "com.example.Notes", name: "Notes Demo", version: "1.2", processID: 4242, isDeveloperApp: true),
            AppInfo(bundleID: "com.example.weather.forecast.extended", name: "Weather Forecast Extended Edition", version: "12.0.3"),
            AppInfo(bundleID: "com.example.Recipes", name: "Recipes", version: "3.4.1", isDeveloperApp: true),
        ])
        var sampleReports = FakeSession.sampleReports
        sampleReports.append(DiagnosticReport(
            id: "NotesDemo-2026-11-30-081122.ips", kind: .crash, name: "NotesDemo-2026-11-30-081122.ips",
            processName: "NotesDemo", bundleID: "com.example.Notes", date: Date(timeIntervalSince1970: 1_796_026_282)
        ))
        sampleReports.append(DiagnosticReport(
            id: "Recipes-2026-11-28-170000.ips", kind: .crash, name: "Recipes-2026-11-28-170000.ips",
            processName: "Recipes", bundleID: "com.example.Recipes", date: Date(timeIntervalSince1970: 1_795_885_200)
        ))
        base.setReports(sampleReports)

        let capabilities: DeviceCapabilities? = scenario == "unsupported" ? [.display, .touch] : nil
        session = ScriptedSession(base: base, capabilities: capabilities)
        apps = AppsModel(session: session)
        reports = ReportsModel(session: session, summarizer: DemoSummarizer())
        let store = InMemoryBuildSettingsStore([
            device.id: RememberedBuildSettings(
                projectURL: URL(filePath: "/Projects/NotesDemo/NotesDemo.xcodeproj"),
                scheme: "NotesDemo",
                configuration: .debug
            ),
        ])
        build = BuildModel(session: session, service: buildService, store: store)
        settings = DeviceSettingsModel(
            session: session,
            audioDevices: FixedAudioDeviceProvider(
                outputs: [AudioDevice(uid: "demo-out-1", name: "Built-in Speakers"), AudioDevice(uid: "demo-out-2", name: "USB Audio")],
                inputs: [AudioDevice(uid: "demo-in-1", name: "Built-in Microphone"), AudioDevice(uid: "demo-in-2", name: "USB Audio")]
            )
        )
        // The setup scenarios show a phone, which a person has to put on the proxy.
        let usesPhone = scenario == "network-setup" || scenario == "network-rejected"
        networkService = FakeNetworkCaptureService(defaultRouting: usesPhone ? .manual : .automatic)
        network = NetworkModel(
            session: usesPhone ? FakeSession(device: FakeBackend.sampleDevices()[2]) : session,
            service: networkService
        )
        (actionsSession, actions) = Self.makeActions(base: base, scenario: scenario)
        Task { await self.apply(scenario: scenario) }
        startLogFeed(base)
    }

    /// The App Actions tab on the same apps. The unsupported scenario is a phone, which can only
    /// open links and relaunch apps.
    private static func makeActions(base: FakeSession, scenario: String?) -> (FakeAppActionsSession, AppActionsModel) {
        let session: FakeAppActionsSession
        if scenario == "actions-unsupported" {
            let phone = FakeSession(device: FakeBackend.sampleDevices()[2])
            phone.setApps([
                AppInfo(bundleID: "com.example.Notes", name: "Notes Demo", version: "1.2", isDeveloperApp: true),
                AppInfo(bundleID: "com.apple.mobilesafari", name: "Safari", version: "26.3", isSystemApp: true),
            ])
            session = FakeAppActionsSession(base: phone, appActions: [])
        } else {
            session = FakeAppActionsSession(base: base)
        }
        let store = InMemoryAppActionsStore(
            payloads: [
                SavedPushPayload(name: "New message", json: PushPayload.example),
                SavedPushPayload(name: "Silent refresh", json: #"{"aps":{"content-available":1}}"#),
            ],
            links: [
                SavedDeepLink(name: "Product page", url: "notes://product/{id}"),
                SavedDeepLink(name: "Settings", url: "notes://settings"),
            ]
        )
        let model = AppActionsModel(session: session, store: store)
        switch scenario {
        case "actions-problem":
            model.payloadText = "{\n  \"aps\": {\n    \"alert\": \"Hello\",\n  }\n"
            model.linkText = "notes://product/{id}?ref={source}"
            model.placeholderValues = ["id": "42"]
            model.timeZone = "Mars/Olympus"
            model.statusBarFields.batteryLevel = "140"
        case "actions-done":
            session.statusBar = .clean
            model.linkText = "notes://product/{id}"
            model.placeholderValues = ["id": "café & crème"]
            model.useLocale(LocaleChoice.common.first { $0.language == "fr" })
            model.timeZone = "Europe/Paris"
        default:
            model.linkText = "notes://product/{id}"
        }
        return (session, model)
    }

    private func apply(scenario: String?) async {
        // Settings that show every kind of control in use.
        for setting: DeviceSetting in [
            .appearance(.dark), .liquidGlass(1), .reduceMotion(true), .increaseContrast(true),
            .showBorders(true), .volume(0.6),
        ] {
            try? await session.apply(setting)
        }
        await settings.refresh()
        switch scenario {
        case "apps-installing":
            session.delay(.installApp, by: .seconds(3600))
            Task { await apps.install(from: URL(filePath: "/tmp/Recipes-3.5.ipa")) }
        case "apps-install-failed":
            session.fail(.installApp, message: "The app’s signature isn’t valid for this device.")
            await apps.install(from: URL(filePath: "/tmp/Recipes-3.5.ipa"))
        case "report":
            await reports.refresh()
            await reports.select(reports.visibleReports.first?.id)
        case "logs":
            reports.section = .logs
        case "build-running":
            buildService.hold(at: .building)
            build.start()
        case "build-failed":
            buildService.fail(with: FakeBuildService.sampleFailure)
            await build.buildAndRun()
        case "build-succeeded":
            await build.buildAndRun()
        case "settings-limited":
            session.hideSettings([.liquidGlass, .colorFilter, .voiceOver, .volume, .audioInput])
            await settings.refresh()
        case "settings-error":
            session.fail(.apply, message: "The simulator didn’t accept the change.")
            await settings.apply(.appearance(.light))
        case "actions-done":
            await actions.refresh()
            await actions.sendPush()
            await actions.openLink()
            actionsSession.fail(.changePermission, message: "The simulator couldn’t change the permission.")
            await actions.changePermission(.grant)
        case "network", "network-detail":
            networkService.loadSampleTraffic(for: network.deviceID)
            await network.startCapture()
            networkService.updateStatus(of: network.deviceID) {
                $0.hasSeenTraffic = true
                $0.certificateTrust = .trusted
            }
            if scenario == "network-detail" { network.select(1) }
        case "network-conditions":
            networkService.loadSampleTraffic(for: network.deviceID)
            networkService.loadSampleConditions(for: network.deviceID)
        case "network-setup":
            await network.startCapture()
        case "network-rejected":
            await network.startCapture()
            let id = network.deviceID
            networkService.emit(NetworkRequest(
                id: 1, deviceID: id, kind: .tunnel, state: .completed, method: "CONNECT",
                url: "https://api.notes.example.com:443", host: "api.notes.example.com",
                startedAt: .now.addingTimeInterval(-8), finishedAt: .now.addingTimeInterval(-7)
            ))
            networkService.updateStatus(of: id) {
                $0.hasSeenTraffic = true
                $0.certificateTrust = .rejected
            }
        default:
            break
        }
    }

    private func startLogFeed(_ base: FakeSession) {
        let samples: [(LogLevel, String, String)] = [
            (.info, "NotesDemo", "Loaded 42 notes from the cache"),
            (.debug, "NotesDemo", "Layout pass took 3.2 ms"),
            (.notice, "SpringBoard", "Application com.example.Notes did become active"),
            (.error, "NotesDemo", "Sync failed: the server returned 503"),
            (.info, "locationd", "Simulated location updated"),
            (.fault, "NotesDemo", "Database is locked; retrying in 2 s"),
            (.notice, "NotesDemo", "Sync started"),
        ]
        Task {
            var index = 0
            while !Task.isCancelled {
                let sample = samples[index % samples.count]
                base.appendLog(LogEntry(
                    date: .now, level: sample.0, process: sample.1, processID: sample.1 == "NotesDemo" ? 4242 : 60,
                    subsystem: sample.1 == "NotesDemo" ? "com.example.Notes" : nil, message: sample.2
                ))
                index += 1
                try? await Task.sleep(for: .milliseconds(350))
            }
        }
    }
}

struct DemoInspector: View {
    let state: DemoState
    @State var tab: TetherInspectorTab

    var body: some View {
        VStack(spacing: 0) {
            Picker("Inspector", selection: $tab) {
                ForEach(TetherInspectorTab.allCases) { tab in
                    Image(systemName: tab.systemImage)
                        .help(tab.title)
                        .accessibilityLabel(tab.title)
                        .tag(tab)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .padding(10)
            Divider()
            Group {
                switch tab {
                case .apps: AppsTab(model: state.apps)
                case .reports: ReportsTab(model: state.reports)
                case .build: BuildTab(model: state.build)
                case .settings: DeviceSettingsTab(model: state.settings)
                case .network: NetworkTab(model: state.network)
                case .actions: AppActionsTab(model: state.actions)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(.background)
    }
}

final class DemoDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
}

MainActor.assumeIsolated {
    let options = Options(arguments: CommandLine.arguments)
    let app = NSApplication.shared
    let delegate = DemoDelegate()
    app.delegate = delegate
    app.setActivationPolicy(.regular)
    if let name = options.appearance { app.appearance = NSAppearance(named: name) }

    let state = DemoState(scenario: options.scenario)
    let window = NSWindow(
        contentRect: NSRect(x: 0, y: 0, width: options.width, height: options.height),
        styleMask: [.titled, .closable, .resizable, .miniaturizable],
        backing: .buffered,
        defer: false
    )
    window.title = "Inspector — \(options.tab.title)"
    let hostingView = NSHostingView(rootView: DemoInspector(state: state, tab: options.tab))
    // Keep the size asked for; only a minimum the content truly needs may override it.
    hostingView.sizingOptions = [.minSize]
    window.contentView = hostingView
    window.setContentSize(NSSize(width: options.width, height: options.height))
    window.center()
    window.makeKeyAndOrderFront(nil)
    app.activate()

    Task { @MainActor in
        try? await Task.sleep(for: .milliseconds(300))
        let size = window.contentLayoutRect.size
        FileHandle.standardError.write(Data("content size \(Int(size.width))x\(Int(size.height)) active=\(app.isActive) key=\(window.isKeyWindow)\n".utf8))
        print("WINDOW_ID=\(window.windowNumber)")
        fflush(stdout)
    }
    withExtendedLifetime(delegate) { app.run() }
}
