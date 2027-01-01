import AppKit
import SwiftUI
import Testing
import TetherCore
import TetherCoreTesting
import TetherInspector
import TetherInspectorTesting

/// Every tab must fit the inspector's 280-point column with long content: offered 280 points it
/// takes at most 280, its narrowest is at most 280, and no AppKit control is drawn past either
/// edge or narrower than its segments need. A tab whose minimum is wider is laid out wider than
/// the column, centred, and cut on both sides. A segmented control squeezed here asks for its
/// full width in the app's inspector and pushes the whole tab past both edges. (Ideal widths are
/// reported but not checked: truncating text ideally shows all of itself, and the column always
/// offers a width.)
@MainActor
@Suite(.serialized) struct InspectorWidthTests {
    nonisolated static let column: CGFloat = 280

    struct Widths: CustomStringConvertible {
        var minimum: CGFloat
        var ideal: CGFloat
        var laidOut: CGFloat
        /// AppKit controls drawn past the column's edges or squeezed, with their frames.
        var pastEdges: [String] = []
        var description: String {
            "minimum \(minimum), ideal \(ideal), laid out \(laidOut)"
                + (pastEdges.isEmpty ? "" : ", past the edges: \(pastEdges.joined(separator: "; "))")
        }
        var fits: Bool {
            minimum <= InspectorWidthTests.column && laidOut <= InspectorWidthTests.column && pastEdges.isEmpty
        }
    }

    /// Hosts `view` in a window as wide as the column, lets lazy rows and tasks run, then reads
    /// the widths SwiftUI asks for.
    func widths(of view: some View) async -> Widths {
        let controller = NSHostingController(rootView: view.frame(maxWidth: .infinity, maxHeight: .infinity))
        controller.sizingOptions = [.intrinsicContentSize]
        let window = NSWindow(
            contentRect: CGRect(x: 0, y: 0, width: Self.column, height: 700), styleMask: [.borderless],
            backing: .buffered, defer: true
        )
        // A plain container, so the window keeps the column's width whatever the view asks for.
        let container = NSView(frame: CGRect(x: 0, y: 0, width: Self.column, height: 700))
        window.contentView = container
        let hosting = controller.view
        hosting.frame = container.bounds
        container.addSubview(hosting)
        for _ in 0..<4 {
            hosting.layoutSubtreeIfNeeded()
            try? await Task.sleep(for: .milliseconds(60))
        }
        let result = Widths(
            minimum: controller.sizeThatFits(in: CGSize(width: 0, height: 700)).width,
            ideal: hosting.intrinsicContentSize.width,
            laidOut: controller.sizeThatFits(in: CGSize(width: Self.column, height: 700)).width,
            pastEdges: controls(pastTheEdgesOf: container, in: hosting)
        )
        hosting.removeFromSuperview()
        return result
    }

    /// The visible AppKit controls under `view` whose frames run past `column`'s sides, and the
    /// segmented controls narrower than their segments need.
    func controls(pastTheEdgesOf column: NSView, in view: NSView) -> [String] {
        view.subviews.filter { !$0.isHiddenOrHasHiddenAncestor }.flatMap { subview in
            var found = controls(pastTheEdgesOf: column, in: subview)
            if subview is NSControl {
                let frame = subview.convert(subview.bounds, to: column)
                if frame.minX < -0.5 || frame.maxX > column.bounds.width + 0.5 {
                    found.insert("\(type(of: subview)) at x \(frame.minX)…\(frame.maxX)", at: 0)
                }
            }
            if let segmented = subview as? NSSegmentedControl,
               segmented.frame.width + 0.5 < segmented.intrinsicContentSize.width {
                found.insert(
                    "segmented control \(segmented.frame.width) wide, needs \(segmented.intrinsicContentSize.width)", at: 0
                )
            }
            return found
        }
    }

    // MARK: Long content

    static let longApps: [AppInfo] = [
        AppInfo(
            bundleID: "com.example.travel.planner.companion.internal-beta", name: "Example Travel Planner Companion",
            version: "0.9.12345 (2026120312345)", isDeveloperApp: true
        ),
        AppInfo(
            bundleID: "com.example.smarthome.bridge.configuration.utility.production",
            name: "Example Smart Home Bridge Configuration Utility", version: "12.0.3"
        ),
        AppInfo(bundleID: "com.example.Notes", name: "Notes Demo", version: "1.2", processID: 4242, isDeveloperApp: true),
        AppInfo(bundleID: "com.apple.mobilesafari", name: "Safari", version: "26.3", isSystemApp: true),
    ]

    static func longReports(now: Date = Date()) -> [DiagnosticReport] {
        let processes = [
            ("SomeVendorDesktopWidgetExtension", 30.0),
            ("ExampleCompanionNotificationSvc", 21 * 3600.0),
            ("ExampleTravelPlannerWidgetsExtn", 26 * 3600.0),
            ("SomeVendorDesktopWidget", 2 * 86_400.0),
        ]
        return processes.enumerated().flatMap { index, entry in
            let (process, age) = entry
            let date = now.addingTimeInterval(-age)
            return [DiagnosticReport.Kind.crash, .hang, .diagnostic].map { kind in
                let name = "\(process)-2026-12-02-12475\(index).000.\(kind == .hang ? "spin" : "ips")"
                return DiagnosticReport(
                    id: "\(kind)-\(name)", kind: kind, name: name, processName: process,
                    bundleID: "com.example.\(process)", date: date
                )
            }
        }
    }

    func longSession() -> FakeSession {
        let base = makeFakeSession()
        base.setApps(Self.longApps)
        base.setReports(Self.longReports())
        base.appendLog(LogEntry(
            date: .now, level: .error, process: "SomeVendorDesktopWidgetExtension", processID: 4242,
            subsystem: "com.example.desktop.widgets.timeline-provider", category: "networking-and-sync",
            message: "Request to https://api.example.com/v2/accounts/0123456789abcdef/widgets/timeline?include=everything failed"
        ))
        return base
    }

    // MARK: Tabs

    @Test(arguments: ReportsModel.Section.allCases)
    func reportsTab(section: ReportsModel.Section) async {
        let model = ReportsModel(session: longSession())
        await model.refresh()
        model.section = section
        let widths = await widths(of: ReportsTab(model: model))
        #expect(widths.fits, "Reports, \(section.title): \(widths)")
    }

    /// Four section segments need more than the column, so there the picker is the pop-up button
    /// (no segmented control drawn); a wider inspector shows the segments.
    @Test func reportsSectionPickerBecomesPopUpInColumn() async {
        let model = ReportsModel(session: longSession())
        await model.refresh()
        #expect(await segmentedControls(in: ReportsTab(model: model), width: Self.column) == 0)
        #expect(await segmentedControls(in: ReportsTab(model: model), width: 480) == 1)
    }

    /// How many visible segmented controls `view` draws when laid out `width` points wide.
    func segmentedControls(in view: some View, width: CGFloat) async -> Int {
        let hosting = NSHostingView(rootView: view.frame(width: width, height: 700))
        hosting.frame = CGRect(x: 0, y: 0, width: width, height: 700)
        let window = NSWindow(
            contentRect: hosting.frame, styleMask: [.borderless], backing: .buffered, defer: true
        )
        window.contentView = hosting
        for _ in 0..<4 {
            hosting.layoutSubtreeIfNeeded()
            try? await Task.sleep(for: .milliseconds(60))
        }
        func count(_ view: NSView) -> Int {
            view.subviews.filter { !$0.isHiddenOrHasHiddenAncestor }.reduce(0) { total, subview in
                total + (subview is NSSegmentedControl ? 1 : 0) + count(subview)
            }
        }
        return count(hosting)
    }

    @Test func reportDetail() async {
        let model = ReportsModel(session: longSession())
        await model.refresh()
        await model.select(model.visibleReports.first?.id)
        let widths = await widths(of: ReportsTab(model: model))
        #expect(widths.fits, "Report detail: \(widths)")
    }

    @Test func appsTab() async {
        let model = AppsModel(session: longSession())
        await model.refresh()
        let widths = await widths(of: AppsTab(model: model))
        #expect(widths.fits, "Apps: \(widths)")
    }

    @Test func appActionsTab() async {
        let model = AppActionsModel(session: FakeAppActionsSession(base: longSession()), store: InMemoryAppActionsStore())
        await model.refresh()
        model.selectTarget("com.example.smarthome.bridge.configuration.utility.production")
        model.linkText = "example-smarthome-bridge://configuration/devices/0123456789abcdef/settings?tab={tab}"
        let widths = await widths(of: AppActionsTab(model: model))
        #expect(widths.fits, "App Actions: \(widths)")
    }

    @Test func networkTab() async {
        let session = longSession()
        let service = FakeNetworkCaptureService(defaultRouting: .automatic)
        let model = NetworkModel(session: session, service: service)
        let host = "telemetry-ingest.eu-central-1.production.services.example.com"
        for id in UInt64(1)...6 {
            service.emit(NetworkRequest(
                id: id, deviceID: model.deviceID, state: .completed, method: "POST",
                url: "https://\(host)/v2/accounts/0123456789abcdef/devices/fedcba9876543210/events/batch?compress=gzip&retry=\(id)",
                host: host, status: 201, responseBodySize: 123_456_789, startedAt: .now.addingTimeInterval(-Double(id)),
                finishedAt: .now
            ))
        }
        let list = await widths(of: NetworkTab(model: model))
        #expect(list.fits, "Network: \(list)")
        model.select(1)
        let detail = await widths(of: NetworkTab(model: model))
        #expect(detail.fits, "Network request: \(detail)")
    }

    @Test func networkSetupGuide() async {
        let service = FakeNetworkCaptureService(defaultRouting: .manual)
        let model = NetworkModel(session: longSession(), service: service)
        service.loadSamplePhoneSetup(for: model.deviceID)
        model.apply(await service.status(for: model.deviceID))
        #expect(model.isSetupGuideVisible)
        #expect(model.status.proxyCredentials == FakeNetworkCaptureService.sampleCredentials)
        let widths = await widths(of: NetworkTab(model: model))
        #expect(widths.fits, "Network setup: \(widths)")
    }

    @Test func buildTab() async {
        let session = longSession()
        let store = InMemoryBuildSettingsStore([
            session.device.id: RememberedBuildSettings(
                projectURL: URL(filePath: "/Users/Shared/Projects/ExampleTravelPlannerCompanionWorkspace/ExampleTravelPlannerCompanion.xcworkspace"),
                scheme: "ExampleTravelPlannerCompanionWidgetsExtension-InternalBeta"
            ),
        ])
        let model = BuildModel(session: session, service: FakeBuildService(), store: store)
        let widths = await widths(of: BuildTab(model: model))
        #expect(widths.fits, "Build: \(widths)")
    }

    @Test func buildHistory() async {
        let widths = await widths(of: BuildHistoryView(service: FakeBuildHistoryService.demo()))
        #expect(widths.fits, "Build history: \(widths)")
    }

    @Test func settingsTab() async {
        let widths = await widths(of: DeviceSettingsTab(session: longSession(), audioDevices: FixedAudioDeviceProvider(
            outputs: [AudioDevice(uid: "out", name: "Example Studio Monitor Headphones with a Very Long Name (USB-C)")],
            inputs: [AudioDevice(uid: "in", name: "Example Conference Room Ceiling Microphone Array, Left")]
        )))
        #expect(widths.fits, "Settings: \(widths)")
    }

    @Test(arguments: [DevicePlatform.iPadOS, .android])
    func utilityCardsFitTheSettingsTab(_ platform: DevicePlatform) async {
        let session = UtilitySession(platform, kind: platform == .android ? .emulator : .simulator, capabilities: [.touch, .uiTree])
        let widths = await widths(of: DeviceSettingsTab(session: session, audioDevices: FixedAudioDeviceProvider(outputs: [], inputs: [])))
        #expect(widths.fits, "Device utilities, \(platform): \(widths)")
    }

    @Test(arguments: AccessibilityModel.Section.allCases)
    func accessibilityTab(section: AccessibilityModel.Section) async {
        let label = "Configure the bridge’s automatic firmware updates for every connected accessory in this home"
        let element = AccessibilityAuditElement(
            role: "Button", label: label, identifier: "settings.firmware.automaticUpdates.configureEveryAccessoryButton",
            frame: CGRect(x: 0, y: 0, width: 300, height: 44)
        )
        let service = FakeAccessibilityService(
            report: AccessibilityAuditReport(issues: [
                AccessibilityIssue(
                    id: "long", check: "touch-target", severity: .warning, elements: [element],
                    title: "Touch target of “\(label)” is 30×30 pt", why: "Small targets are hard to hit.",
                    fix: "Make the tappable area at least 44×44 pt.", detail: "Identifier: \(element.identifier!)"
                ),
            ], elementsChecked: 1),
            stops: [VoiceOverStop(
                role: "Button", identifier: element.identifier, frame: element.frame, label: label,
                traits: ["Button"], announcement: "\(label), Button"
            )]
        )
        let model = AccessibilityModel(session: longSession(), service: service)
        model.section = section
        if section == .audit { await model.runAudit() } else { await model.refreshStops() }
        let widths = await widths(of: AccessibilityTab(model: model))
        #expect(widths.fits, "Accessibility, \(section.title): \(widths)")
    }

    // MARK: Android tabs

    private func longAndroidSession() -> FakeSession {
        let device = DeviceDescriptor(
            id: "Pixel_9_Pro_Fold_API_35", name: "Pixel 9 Pro Fold", kind: .emulator, platform: .android,
            osVersion: "15", modelName: "Pixel 9 Pro Fold", state: .booted, backendID: "android",
            formFactor: .foldable
        )
        let session = FakeSession(device: device)
        session.setApps(Self.longApps)
        session.setReports(Self.longReports())
        session.setAppActions([.permissions, .statusBar])
        session.appendLog(LogEntry(
            date: .now, level: .error, process: "com.example.travel.planner.companion.internal", processID: 4242,
            category: "TimelineSyncWorker",
            message: "Request to https://api.example.com/v2/accounts/0123456789abcdef/widgets/timeline failed"
        ))
        return session
    }

    @Test func androidInspectorTabsFitColumn() async {
        let session = longAndroidSession()

        let settingsWidths = await widths(of: DeviceSettingsTab(session: session))
        #expect(settingsWidths.fits, "Android Settings: \(settingsWidths)")

        let appsModel = AppsModel(session: session)
        await appsModel.refresh()
        let appsWidths = await widths(of: AppsTab(model: appsModel))
        #expect(appsWidths.fits, "Android Apps: \(appsWidths)")

        let actionsModel = AppActionsModel(
            session: FakeAppActionsSession(base: session, appActions: [.permissions, .statusBar]),
            store: InMemoryAppActionsStore()
        )
        await actionsModel.refresh()
        let actionsWidths = await widths(of: AppActionsTab(model: actionsModel))
        #expect(actionsWidths.fits, "Android App Actions: \(actionsWidths)")

        let reportsModel = ReportsModel(session: session)
        await reportsModel.refresh()
        for section in [ReportsModel.Section.crashes, .spins, .logs] {
            reportsModel.section = section
            let w = await widths(of: ReportsTab(model: reportsModel))
            #expect(w.fits, "Android Reports (\(reportsModel.title(for: section))): \(w)")
        }

        let networkService = FakeNetworkCaptureService(defaultRouting: .manual)
        let networkModel = NetworkModel(session: session, service: networkService)
        await networkModel.startCapture()
        let setupWidths = await widths(of: NetworkTab(model: networkModel))
        #expect(setupWidths.fits, "Android Network Setup: \(setupWidths)")

        let buildModel = BuildModel(session: session, service: FakeBuildService(), store: InMemoryBuildSettingsStore())
        let buildWidths = await widths(of: BuildTab(model: buildModel, history: BuildHistoryModel(service: FakeBuildHistoryService.demo())))
        #expect(buildWidths.fits, "Android Build: \(buildWidths)")

        let accessibilityModel = AccessibilityModel(session: session, service: FakeAccessibilityService.demo())
        accessibilityModel.section = .voiceOver
        await accessibilityModel.refreshStops()
        let accessibilityWidths = await widths(of: AccessibilityTab(model: accessibilityModel))
        #expect(accessibilityWidths.fits, "Android Accessibility (TalkBack): \(accessibilityWidths)")
    }
}
