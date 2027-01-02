import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherAndroid

struct AndroidTouchMapTests {
    private typealias Row = [String: Any]
    private let middle = CGPoint(x: 50, y: 100)
    private let portrait = AndroidAccessibility.Geometry(nativePixelSize: CGSize(width: 200, height: 400), scale: 2, orientation: .portrait)

    @Test func keyboardBoundsUseTheCurrentUprightScreenAndNeverAssumeAnAction() throws {
        let report: Row = ["width": 200, "height": 400, "rotation": 0, "keyboard": "[0,210][200,400]", "action": "[165,355][200,395]"]
        func decode(_ changes: Row, geometry: AndroidAccessibility.Geometry? = nil) throws -> KeyboardLayout {
            let input = report.merging(changes) { _, replacement in replacement }
            return try AndroidTouchMap.keyboard(data: JSONSerialization.data(withJSONObject: input), geometry: geometry ?? portrait)
        }
        let layout = try decode([:])
        #expect(layout.screen == portrait.nativePixelSize)
        #expect(layout.keyboard == CGRect(x: 0, y: 210, width: 200, height: 190))
        #expect(layout.action == CGRect(x: 165, y: 355, width: 35, height: 40))
        #expect(try decode(["action": NSNull()]).action == nil)
        #expect(try decode(["keyboard": NSNull(), "action": NSNull()]).keyboard == nil)
        let turned = AndroidAccessibility.Geometry(nativePixelSize: portrait.nativePixelSize, scale: 2, orientation: .landscapeLeft)
        let sideways = try decode(["width": 400, "height": 200, "rotation": 1, "keyboard": "[35,111][380,200]", "action": NSNull()], geometry: turned)
        #expect(sideways.keyboard == CGRect(x: 35, y: 111, width: 345, height: 89))
        let invalid: [Row] = [
            ["rotation": 2], ["rotation": false], ["width": 199], ["height": 401], ["keyboard": NSNull()],
            ["keyboard": "[0,0][200,400]"], ["keyboard": "[0,200][200,401]"], ["keyboard": "[0,200][200,300]extra"],
            ["action": "[0,210][200,400]"], ["action": "[0,209][20,250]"], ["action": "[0,250][0,310]"], ["text": "unexpected"]
        ]
        for changes in invalid {
            #expect(throws: DeviceError.self) { try decode(changes) }
        }
        #expect(throws: DeviceError.self) { try decode([:], geometry: turned) }
        #expect(throws: DeviceError.self) { try AndroidTouchMap.keyboard(data: Data(repeating: 32, count: 1025), geometry: portrait) }
    }

    private func node(_ name: String, parent: Int = 0, order: Int = 0, bounds: String = "[0,0][200,400]", extra: [String: String] = [:]) -> Row {
        var attributes = ["class": "android.widget.Button", "bounds": bounds, "text": name, "resource-id": name]
        attributes.merge(extra) { _, value in value }
        return ["parent": parent, "order": order, "attributes": attributes]
    }

    private var root: Row { node("page", parent: -1) }

    private func map(_ nodes: [Row], covers: [String] = [], rotation: Int = 0, geometry: AndroidAccessibility.Geometry? = nil) throws -> AndroidTouchMap {
        let report: Row = ["nodes": nodes, "covers": covers, "width": rotation % 2 == 0 ? 200 : 400,
                           "height": rotation % 2 == 0 ? 400 : 200, "rotation": rotation]
        return try AndroidTouchMap(data: JSONSerialization.data(withJSONObject: report), geometry: geometry ?? portrait)
    }

    @Test func switchHitsDistinguishUncheckedFromMissingState() throws {
        func hit(_ state: [String: String]) throws -> UIElement {
            let attributes = ["class": "android.widget.Switch", "clickable": "true"].merging(state) { _, new in new }
            let report = try map([root, node("Sound", extra: attributes)])
            return try #require(report.hit(at: middle))
        }
        let off = try hit(["checkable": "true", "checked": "false"])
        #expect(off.role == "Switch" && off.value == "0")
        #expect(off.traits.contains("checkable") && !off.traits.contains("checked"))
        let on = try hit(["checkable": "true", "checked": "true"])
        #expect(on.value == "1" && on.traits.contains("checked"))
        #expect(try hit(["checkable": "true"]).value == nil)
        #expect(try hit(["checked": "false"]).value == nil)
    }

    @Test func higherSiblingWinsEvenWhenItsNeighbourHasALaterDrawingChild() throws {
        let report = try map([
            root,
            node("front", order: 5, bounds: "[70,100][130,300]"),
            node("back", order: 2),
            node("inside", parent: 2, order: 99),
        ])
        #expect(report.hit(at: middle)?.identifier == "front")
        #expect(report.hit(at: CGPoint(x: 35, y: 100)) == nil)
        #expect(report.hit(at: CGPoint(x: 65, y: 100)) == nil)
        #expect(report.hit(at: CGPoint(x: 34, y: 100))?.identifier == "inside")
        #expect(report.hit(at: CGPoint(x: 66, y: 100))?.identifier == "inside")
    }

    @Test func aWebPageWithoutADrawingOrderIsInFrontOfTheViewsNumberedBeforeIt() throws {
        // As Android reports a web page laid over native buttons: the page first, numbered 0
        // (its node comes from a node provider), the buttons' parent numbered 1.
        let web = ["class": "android.webkit.WebView"]
        let rows: [Row] = [
            root,
            node("export", order: 0, extra: web),
            node("title", parent: 1, order: 0, bounds: "[0,0][200,300]", extra: ["class": "android.widget.TextView"]),
            node("content", order: 1, extra: ["class": "android.widget.LinearLayout"]),
            node("apply", parent: 3, order: 1, bounds: "[0,0][200,300]", extra: ["clickable": "true"]),
        ]
        #expect(try map(rows).hit(at: middle)?.identifier == "title")
        // Numbered 2, the content leaves room for the page below it: the order is unclear.
        var gap = rows
        gap[3] = node("content", order: 2, extra: ["class": "android.widget.LinearLayout"])
        #expect(try map(gap).hit(at: middle) == nil)
    }

    @Test func tiedLeadersAreInconclusiveButATieUnderTheLeaderDoesNotHideIt() throws {
        let rows = [root, node("one", order: 4), node("two", order: 4), node("three", order: 2)]
        #expect(try map(rows).hit(at: middle) == nil)
        #expect(try map(rows + [node("four", order: 7)]).hit(at: middle)?.label == "four")
        #expect(try map([root, node("one"), node("two")]).hit(at: middle) == nil)
    }

    @Test func namelessDecorationBelongsToTheControlItIsDrawnIn() throws {
        func plain(_ type: String, parent: Int, order: Int, bounds: String) -> Row {
            ["parent": parent, "order": order, "attributes": ["class": type, "bounds": bounds]]
        }
        // As Compose reports a button: its text, then a node that only says it is a button.
        let button: [Row] = [
            root,
            ["parent": 0, "order": 1, "attributes": [
                "class": "android.view.View", "resource-id": "save", "clickable": "true", "bounds": "[20,100][180,300]"]],
            ["parent": 1, "order": 0, "attributes": [
                "class": "android.widget.TextView", "text": "Save", "bounds": "[60,180][140,220]"]],
            plain("android.widget.Button", parent: 1, order: 1, bounds: "[20,110][180,290]"),
        ]
        let report = try map(button)
        #expect(report.hit(at: CGPoint(x: 20, y: 70))?.identifier == "save")
        #expect(report.hit(at: middle)?.label == "Save")

        // The same nameless view drawn over the button, rather than in it, still covers it.
        let covered = try map(button + [plain("android.view.View", parent: 0, order: 2, bounds: "[0,0][200,400]")])
        #expect(covered.hit(at: middle)?.label == "page")
        // So does one in front of another control inside a control.
        let nested = try map([
            root, node("card", order: 1, extra: ["clickable": "true"]),
            node("delete", parent: 1, order: 1, extra: ["clickable": "true"]),
            plain("android.view.View", parent: 1, order: 2, bounds: "[0,0][200,400]"),
        ])
        #expect(nested.hit(at: middle)?.label == "card")
        // Nor is the gap in a nameless row inside a control a cover.
        let gap = try map([
            root, node("row", order: 1, extra: ["clickable": "true"]),
            plain("android.widget.LinearLayout", parent: 1, order: 1, bounds: "[0,0][200,400]"),
            node("icon", parent: 2, bounds: "[0,0][40,400]", extra: ["class": "android.widget.ImageView"]),
        ])
        #expect(gap.hit(at: middle)?.label == "row")
        // A slider takes drags and taps without being clickable.
        let slider = try map([
            root, node("row", order: 1, extra: ["clickable": "true"]),
            plain("android.widget.SeekBar", parent: 1, order: 1, bounds: "[0,0][200,400]"),
        ])
        #expect(slider.hit(at: middle)?.role == "Slider")
    }

    @Test func aWindowOnlyCoversItsOwnRegions() throws {
        let report = try map([root, node("row")], covers: ["[0,0][200,40]", "[0,300][200,400]"])
        #expect(report.hit(at: CGPoint(x: 10, y: 8))?.role == "Window")
        #expect(report.hit(at: middle)?.label == "row")
        #expect(report.hit(at: CGPoint(x: 90, y: 150))?.role == "Window")
        #expect(report.hit(at: CGPoint(x: -1, y: 50)) == nil)
        #expect(report.hit(at: CGPoint(x: 0, y: 200)) == nil)
    }

    @Test func unclippedFramesRetainTheExactDumpCoordinatesAtFractionalDensity() throws {
        var geometry = portrait
        geometry.scale = 2.75
        let item = node("settings", bounds: "[31,111][117,145]")
        let report = try map([root, item], geometry: geometry)
        let expected = geometry.nativePoints(forShownPixels: CGRect(x: 31, y: 111, width: 86, height: 34))
        let hit = try #require(report.hit(at: CGPoint(x: expected.midX, y: expected.midY)))
        #expect(hit.frame == expected)
    }

    @Test(arguments: DeviceOrientation.allCases)
    func aClippedControlOnePixelHighCannotBeVerified(orientation: DeviceOrientation) throws {
        var geometry = portrait
        geometry.scale = 2.75
        geometry.orientation = orientation
        let screen = orientation.isLandscape ? "[0,0][400,200]" : "[0,0][200,400]"
        let report = try map([
            node("page", parent: -1, bounds: screen),
            node("row", order: 1, bounds: "[10,20][190,120]"),
            node("button", order: 2, bounds: "[10,120][190,121]"),
        ], rotation: AndroidParsing.rotation(for: orientation), geometry: geometry)

        let row = geometry.nativePoints(forShownPixels: CGRect(x: 10, y: 20, width: 180, height: 100))
        #expect(report.hit(at: CGPoint(x: row.midX, y: row.midY))?.identifier == "row")
        for y in [120.2, 120.5, 120.8] {
            let pixel = CGPoint(x: 100, y: y)
            let native = orientation.nativePoint(for: pixel, in: geometry.nativePixelSize)
            #expect(report.hit(at: CGPoint(x: native.x / geometry.scale, y: native.y / geometry.scale)) == nil)
        }
    }

    @Test func nestedScrollAreasClipTheVisibleTargetWithoutEnablingIt() throws {
        let report = try map([
            root,
            node("list", bounds: "[0,150][200,500]", extra: ["scrollable": "true"]),
            node("row", parent: 1, bounds: "[-50,120][160,240]", extra: ["scrollable": "true"]),
            node("child", parent: 2, bounds: "[-10,50][300,400]", extra: ["enabled": "false"]),
        ])
        let hit = try #require(report.hit(at: middle))
        #expect(hit.frame == CGRect(x: 0, y: 75, width: 80, height: 45))
        #expect(!hit.isEnabled)
        #expect(report.hit(at: CGPoint(x: 70, y: 72))?.label == "page")
        #expect(report.hit(at: CGPoint(x: 90, y: 100))?.label == "list")
    }

    @Test(arguments: DeviceOrientation.allCases)
    func rotatedPixelsMatchTheDumpInNativePoints(orientation: DeviceOrientation) throws {
        var geometry = portrait
        geometry.orientation = orientation
        let bounds = orientation.isLandscape ? "[0,0][400,200]" : "[0,0][200,400]"
        let report = try map([
            node("root", parent: -1, bounds: bounds), node("item", bounds: "[10,20][90,60]")
        ], rotation: AndroidParsing.rotation(for: orientation), geometry: geometry)
        let expected = geometry.nativePoints(forShownPixels: CGRect(x: 10, y: 20, width: 80, height: 40))
        let hit = try #require(report.hit(at: CGPoint(x: expected.midX, y: expected.midY)))
        #expect(hit.frame == expected)
        #expect(hit.label == "item")
    }

    @Test func rejectsRotatedResizedCorruptAndUnboundedMaps() {
        var resized = portrait
        resized.nativePixelSize.width = 202
        #expect(throws: DeviceError.self) { try map([root], rotation: 2) }
        #expect(throws: DeviceError.self) { try map([root], geometry: resized) }
        #expect(throws: DeviceError.self) { try map([]) }
        #expect(throws: DeviceError.self) { try map([root, node("bad", parent: 1)]) }
        #expect(throws: DeviceError.self) { try map([root, root]) }
        #expect(throws: DeviceError.self) { try map([root, node("bad", order: -1)]) }
        #expect(throws: DeviceError.self) { try map([root, node("bad", bounds: "missing")]) }
        #expect(throws: DeviceError.self) { try map([root, node("bad", bounds: "[0,0][4,8]extra")]) }
        #expect(throws: DeviceError.self) { try map([root], covers: ["unknown"]) }
        #expect(throws: DeviceError.self) { try map([root], covers: Array(repeating: "[1,2][3,4]", count: 1025)) }
        #expect(throws: DeviceError.self) { try map([root] + (0...60).map { node("row", parent: $0) }) }
        #expect(throws: DeviceError.self) { try AndroidTouchMap(data: Data("bad".utf8), geometry: portrait) }
    }

    @Test func theDumpUsesTheDeviceRotationBeforeTheHierarchy() async throws {
        let xml = #"<hierarchy rotation="3"><node text="mCurrentRotation=ROTATION_90"/></hierarchy>"#
        let output = """
              Display: mDisplayId=2
                mCurrentRotation=ROTATION_0
              Display: mDisplayId=0
                mRotation=3
            \(xml)
            """
        let adb = TouchTransport([.init(standardOutput: Data(output.utf8), standardError: Data(), exitStatus: 0)])
        let dump = try await AndroidAccessibility.dump(over: adb)
        #expect(dump.xml == Data(xml.utf8))
        #expect(dump.rotation == 3)
        let command = try #require(adb.commands.first)
        #expect(command.contains("Display: mDisplayId="))
    }

    @Test func aTransientMissingRootRereadsIntoADifferentFile() async throws {
        let xml = "<hierarchy rotation=\"1\"></hierarchy>"
        let adb = TouchTransport([.noRoot, .init(standardOutput: Data("mCurrentRotation=ROTATION_90\n\(xml)".utf8),
                                               standardError: Data(), exitStatus: 0)])
        let dump = try await AndroidAccessibility.dump(over: adb)
        #expect(dump.xml == Data(xml.utf8))
        #expect(dump.rotation == 1)
        let commands = adb.commands
        try #require(commands.count == 2)
        #expect(commands[0] != commands[1])
        #expect(commands.allSatisfy { $0.contains("uiautomator dump") && $0.contains("rm -f") })
    }

    @Test func aPermanentlyMissingRootIsBoundedAndOtherErrorsAreNotRetried() async {
        let busy = TouchTransport(Array(repeating: .noRoot, count: 4))
        await #expect(throws: DeviceError.self) { try await AndroidAccessibility.dump(over: busy) }
        #expect(busy.commands.count == 3)
        let broken = TouchTransport([.init(standardOutput: Data("<hierarchy>private".utf8), standardError: Data(), exitStatus: 1)])
        do {
            _ = try await AndroidAccessibility.dump(over: broken)
            Issue.record("Accepted an incomplete hierarchy")
        } catch {
            #expect(!error.localizedDescription.contains("private"))
        }
        #expect(broken.commands.count == 1)
    }

    @Test func aCancelledReadDoesNotContactTheEmulator() async {
        let adb = TouchTransport([.noRoot])
        let task = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            return try await AndroidAccessibility.dump(over: adb)
        }
        await #expect(throws: CancellationError.self) { try await task.value }
        #expect(adb.commands.isEmpty)
    }

    @Test func fieldActionsFrameUTF8OnStdinWithoutExposingTextOrUsingKeys() async throws {
        let temporary = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try Data("Ldev/tether/agent/FocusedField;".utf8).write(to: temporary)
        defer { try? FileManager.default.removeItem(at: temporary) }
        for text in ["", "한글 👩‍💻 '$&\n", String(repeating: "é", count: 32768)] {
            let adb = TouchTransport([.noRoot], answer: "applied")
            try await AndroidAgentClient.perform(.replace(text), apiLevel: 33, dexURL: temporary, over: adb)
            let command = try #require(adb.actions.first)
            #expect(adb.actions.count == 1)
            #expect(command.0 == "CLASSPATH=\(AndroidAgentClient.remoteDexPath) app_process / dev.tether.agent.TouchMap --replace-text")
            let bytes = try #require(command.1)
            #expect(bytes.prefix(4).reduce(0) { $0 * 256 + Int($1) } == text.utf8.count)
            #expect(bytes.dropFirst(4) == Data(text.utf8))
        }
        let adb = TouchTransport([.noRoot], answer: "applied")
        try await AndroidAgentClient.perform(.imeAction, apiLevel: 30, dexURL: temporary, over: adb)
        let command = try #require(adb.actions.first)
        #expect(command.0.hasSuffix("TouchMap --ime-action"))
        #expect(command.1 == nil)
    }

    @Test func fieldActionsFailClosedBeforeDispatchAndNeverRetryAQuestionableReply() async throws {
        let unused = TouchTransport([])
        let old = Fixture.url("TetherTestApp.apk")
        let invalid: [(AndroidAgentClient.FieldAction, Int)] = [
            (.replace("example"), 32), (.imeAction, 29), (.replace("a\0b"), 33),
            (.replace(String(repeating: "é", count: 32769)), 33), (.imeAction, 33),
        ]
        for (action, level) in invalid {
            await #expect(throws: DeviceError.self) {
                try await AndroidAgentClient.perform(action, apiLevel: level, dexURL: old, over: unused)
            }
        }
        #expect(unused.commands.isEmpty && unused.actions.isEmpty)
        let temporary = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try Data("Ldev/tether/agent/FocusedField;".utf8).write(to: temporary)
        defer { try? FileManager.default.removeItem(at: temporary) }
        for answer in ["", "applied\nprivate", "failed", "unconfirmed"] {
            let adb = TouchTransport([.noRoot], answer: answer)
            await #expect(throws: DeviceError.operationFailed("Android did not confirm the action. Check the focused field before trying again.")) {
                try await AndroidAgentClient.perform(.replace("private"), apiLevel: 33, dexURL: temporary, over: adb)
            }
            #expect(adb.actions.count == 1)
        }
    }

    @Test func onlyAMissingHelperCanFallBackToAnUncheckedTap() async throws {
        let failing = ShellResult(standardOutput: Data(), standardError: Data("private".utf8), exitStatus: 1)
        let adb = TouchTransport([failing, failing])
        await #expect(throws: DeviceError.unsupported("accessibility hit testing")) {
            try await AndroidAgentClient.touchMap(dexURL: Fixture.url("TetherTestApp.apk"), geometry: portrait, over: adb)
        }
        #expect(adb.commands.isEmpty)
        let temporary = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try Data("Ldev/tether/agent/TouchMap;".utf8).write(to: temporary)
        defer { try? FileManager.default.removeItem(at: temporary) }
        await #expect(throws: DeviceError.operationFailed("Could not check the Android touch target.")) {
            try await AndroidAgentClient.touchMap(dexURL: temporary, geometry: portrait, over: adb)
        }
        #expect(adb.commands.last?.hasSuffix("dev.tether.agent.TouchMap") == true)
    }
}

private extension ShellResult {
    static let noRoot = ShellResult(standardOutput: Data(), standardError: Data("ERROR: null root node returned by UiTestAutomationBridge.".utf8), exitStatus: 0)
}

private final class TouchTransport: AdbTransport {
    private let replies: [ShellResult]
    private let answer: String
    private let calls = Mutex<[(String, Data?)]>([])
    var actions: [(String, Data?)] { calls.withLock { $0 } }
    private let history = Mutex<[String]>([])
    var commands: [String] { history.withLock { $0 } }
    var isClosed: Bool { false }

    init(_ replies: [ShellResult], answer: String = "") {
        self.replies = replies
        self.answer = answer
    }
    func close() {}

    func shell(_ command: String, timeout: Duration) async throws -> ShellResult {
        let index = history.withLock { commands in
            commands.append(command)
            return commands.count - 1
        }
        return try #require(replies.indices.contains(index) ? replies[index] : nil)
    }

    func exec(_ command: String, input: Data?, timeout: Duration) async throws -> Data {
        if command.contains("app_process") { calls.withLock { $0.append((command, input)) } }
        return Data(answer.utf8)
    }

    func open(
        _ service: String, onData: @escaping @Sendable (Data) -> Void,
        onClose: @escaping @Sendable ((any Error)?) -> Void
    ) async throws -> any AdbStreamHandle {
        throw DeviceError.unsupported("streams")
    }
}
