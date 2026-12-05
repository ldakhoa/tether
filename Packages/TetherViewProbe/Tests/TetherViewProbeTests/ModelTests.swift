import CoreGraphics
import Foundation
import Testing

@testable import TetherViewProbe

@Suite("Models")
struct ModelTests {
    static let app = ViewProbeApp(
        device: testDevice, processID: 1, bundleIdentifier: "dev.tether.fixture", socketPath: "/tmp/tvp/1.sock")

    @Test("Flattening places children in their parent's bounds, so scrolling moves them")
    func flattenedPlacement() throws {
        let label = ViewProbeNode(id: 4, className: "UILabel", frame: CGRect(x: 16, y: 16, width: 100, height: 20))
        let scroll = ViewProbeNode(
            id: 3, className: "UIScrollView", frame: CGRect(x: 0, y: 100, width: 402, height: 700),
            bounds: CGRect(x: 0, y: 40, width: 402, height: 700), children: [label])
        let window = ViewProbeNode(id: 1, className: "UIWindow", frame: CGRect(x: 0, y: 0, width: 402, height: 874), children: [scroll])
        let placed = ViewProbeHierarchy(app: Self.app, windows: [window]).flattened()

        #expect(placed.map(\.node.id) == [1, 3, 4])
        #expect(placed.map(\.order) == [0, 1, 2])
        #expect(placed.map(\.depth) == [0, 1, 2])
        #expect(placed.map(\.parentID) == [nil, 1, 3])
        #expect(placed[1].screenFrame == CGRect(x: 0, y: 100, width: 402, height: 700))
        // 100 (scroll view) - 40 (its content offset) + 16
        #expect(placed[2].screenFrame == CGRect(x: 16, y: 76, width: 100, height: 20))
    }

    @Test("Hidden and transparent nodes hide what they contain")
    func effectivelyHidden() {
        let inner = ViewProbeNode(id: 3, className: "UIView", frame: .zero)
        let hidden = ViewProbeNode(id: 2, className: "UIView", frame: .zero, isHidden: true, children: [inner])
        let clear = ViewProbeNode(id: 4, className: "UIView", frame: .zero, alpha: 0)
        let window = ViewProbeNode(id: 1, className: "UIWindow", frame: .zero, children: [hidden, clear])
        let placed = ViewProbeHierarchy(app: Self.app, windows: [window]).flattened()
        #expect(placed.map(\.isEffectivelyHidden) == [false, true, true, true])
    }

    @Test("Nodes are found by id, layer id or accessibility identifier, and counted")
    func lookup() {
        let child = ViewProbeNode(id: 5, layerID: 6, className: "UILabel", frame: .zero, accessibilityIdentifier: "title")
        let window = ViewProbeNode(id: 1, className: "UIWindow", frame: .zero, children: [child])
        let hierarchy = ViewProbeHierarchy(app: Self.app, windows: [window])
        #expect(hierarchy.nodeCount == 2)
        #expect(hierarchy.node(id: 5)?.id == 5)
        #expect(hierarchy.node(id: 6)?.id == 5)
        #expect(hierarchy.node(id: 7) == nil)
        #expect(hierarchy.node(accessibilityIdentifier: "title")?.id == 5)
        #expect(hierarchy.node(accessibilityIdentifier: "missing") == nil)
    }

    @Test("A node's defaults: its layer id is its id, its bounds are its size, its chain is its class")
    func nodeDefaults() {
        let node = ViewProbeNode(id: 9, className: "UIView", frame: CGRect(x: 5, y: 6, width: 7, height: 8))
        #expect(node.layerID == 9)
        #expect(node.bounds == CGRect(x: 0, y: 0, width: 7, height: 8))
        #expect(node.classChain == ["UIView"])
        #expect(node.name == "UIView")
        #expect(ViewProbeNode(id: 1, className: "_TtC7Fixture4Card", displayName: "Card", frame: .zero).name == "Card")
    }

    @Test("Colours print as hex, with alpha only when not opaque")
    func colorHex() {
        #expect(ViewProbeColor(red: 1, green: 0.5, blue: 0).hex == "#FF8000")
        #expect(ViewProbeColor(red: 0, green: 0, blue: 0, alpha: 0.1).hex == "#0000001A")
        #expect(ViewProbeColor(red: 2, green: -1, blue: 0).hex == "#FF0000")
    }

    @Test("A transform is affine only without z or perspective terms")
    func transforms() {
        #expect(ViewProbeTransform.identity.affine == .identity)
        let scaled = ViewProbeTransform(matrix: [2, 0, 0, 0, 0, 3, 0, 0, 0, 0, 1, 0, 5, 6, 0, 1])
        #expect(scaled.affine == CGAffineTransform(a: 2, b: 0, c: 0, d: 3, tx: 5, ty: 6))
        var perspective = ViewProbeTransform.identity.matrix
        perspective[11] = -0.002
        #expect(ViewProbeTransform(matrix: perspective).affine == nil)
        #expect(ViewProbeTransform(matrix: [1, 2, 3]) == .identity)  // not 4×4
    }

    @Test("Numbers print without needless decimals")
    func numberFormat() {
        #expect(ViewProbeFormat.number(16) == "16")
        #expect(ViewProbeFormat.number(-12) == "-12")
        #expect(ViewProbeFormat.number(0.5) == "0.5")
        #expect(ViewProbeFormat.number(174.333333) == "174.33")
        #expect(ViewProbeFormat.number(.nan) == "nan")
    }

    @Test("Values summarise for people")
    func valueSummaries() {
        #expect(ViewProbeValue.none.summary == "nil")
        #expect(ViewProbeValue.bool(false).summary == "false")
        #expect(ViewProbeValue.string("Hi").summary == "\"Hi\"")
        #expect(ViewProbeValue.rect(CGRect(x: 1, y: 2, width: 3.5, height: 4)).summary == "(1, 2, 3.5, 4)")
        #expect(ViewProbeValue.insets(top: 1, left: 2, bottom: 3, right: 4).summary == "(top 1, left 2, bottom 3, right 4)")
        #expect(ViewProbeValue.enumeration(name: "scaleAspectFit", rawValue: 1).summary == "scaleAspectFit")
        #expect(ViewProbeValue.font(name: "Menlo", pointSize: 12).summary == "Menlo 12 pt")
        #expect(ViewProbeValue.object(ViewProbeObjectReference(id: 3, className: "UIView")).summary == "UIView#3")
        #expect(
            ViewProbeValue.objects([ViewProbeObjectReference(id: 3, className: "_TtC1A1B", displayName: "B")]).summary == "[B#3]")
    }

    @Test("A node decodes from the probe's JSON, nulls for NaN reading as 0")
    func nodeDecoding() throws {
        let json = """
            {"id":10,"className":"_TtGC7SwiftUI14_UIHostingViewV7Fixture11ContentView_","displayName":"_UIHostingView<ContentView>",
             "swiftUI":"hostingView","frame":[0,null,402,874],"secureTextEntry":false,"placeholder":"Search",
             "accessibilityElements":[{"id":11,"className":"AccessibilityNode","label":"Hello","identifier":"swiftui.title","traits":64,
                                       "frame":[16,184,167.33,28.33]}]}
            """
        let node = try JSONDecoder().decode(WireNode.self, from: Data(json.utf8)).model
        #expect(node.kind == .view)
        #expect(node.swiftUIRole == .hostingView)
        #expect(node.name == "_UIHostingView<ContentView>")
        #expect(node.frame == CGRect(x: 0, y: 0, width: 402, height: 874))
        #expect(node.placeholder == "Search")
        #expect(node.alpha == 1)
        #expect(!node.isHidden)
        let element = try #require(node.accessibilityElements.first)
        #expect(element.identifier == "swiftui.title")
        #expect(element.traits == 64)
        #expect(element.screenFrame == CGRect(x: 16, y: 184, width: 167.33, height: 28.33))
    }

    @Test("Unknown kinds, roles and states read as their defaults")
    func unknownNames() throws {
        let node = try JSONDecoder().decode(
            WireNode.self, from: Data(#"{"id":1,"className":"X","kind":"portal","swiftUI":"mystery","frame":[]}"#.utf8)).model
        #expect(node.kind == .view)
        #expect(node.swiftUIRole == nil)
        #expect(Wire.state("dreaming") == .unknown)
        #expect(Wire.state("busy") == .busy)
        #expect(Wire.color([1, 0]) == nil)
    }

    @Test("Every error reads as a sentence")
    func errorSentences() {
        let errors: [ViewProbeError] = [
            .notLaunchedWithProbe("dev.tether.fixture"), .appNotRunning("Fixture"), .appNotResponding("Fixture"),
            .mainThreadBusy("Fixture"), .timedOut("reading the hierarchy"), .versionMismatch(probe: 0...0, supported: 1...1),
            .versionMismatch(probe: 2...2, supported: 1...1), .objectNotFound(4), .nothingToDraw("The layer has no area."),
            .disconnected, .frameTooLarge(10, limit: 5), .socketPathTooLong("/tmp/x"), .libraryMissing("/tmp/lib.dylib"),
            .unsafeDirectory("/tmp/x"), .probe(code: "internal", message: "It broke."), .malformedResponse("junk"),
        ]
        for error in errors {
            let text = error.localizedDescription
            #expect(text.hasSuffix("."), "\(error)")
            #expect(text.first?.isUppercase == true || text.first == "/" || text.hasPrefix("dev."), "\(error)")
        }
        #expect(ViewProbeError.versionMismatch(probe: 0...0, supported: 1...1).localizedDescription.contains("Relaunch the app"))
    }
}
