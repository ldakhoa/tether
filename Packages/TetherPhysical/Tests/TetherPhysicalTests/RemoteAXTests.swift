import Foundation
import Synchronization
import TetherCore
import TetherPhysicalBridge
import Testing
import XPC

@testable import TetherPhysical

/// Synthetic wire data. The two archives deliberately use different object IDs below the root.
@objc(TPBFixtureReference)
private final class FixtureReference: NSObject, NSSecureCoding {
    static let supportsSecureCoding = true
    let id: Int

    init(_ id: Int) { self.id = id }
    required init?(coder: NSCoder) { nil }

    func encode(with coder: NSCoder) {
        coder.encode(Int32(77), forKey: "pid")
        coder.encode(NSNumber(value: id), forKey: "objectID")
        coder.encode(id == 1, forKey: "isApplicationElement")
    }
}

@objc(TPBFixtureResponse)
private final class FixtureResponse: NSObject, NSSecureCoding {
    static let supportsSecureCoding = true
    let type: Int
    let result: Any
    let ref: FixtureReference?
    let attribute: Int

    init(_ type: Int, _ result: Any, ref: FixtureReference? = nil, attribute: Int = 0) {
        self.type = type
        self.result = result
        self.ref = ref
        self.attribute = attribute
    }

    required init?(coder: NSCoder) { nil }

    func encode(with coder: NSCoder) {
        coder.encode(type, forKey: "associatedRequestType")
        coder.encode(0, forKey: "error")
        coder.encode(attribute, forKey: "attribute")
        coder.encode(ref, forKey: "associatedTranslationObject")
        coder.encode(result, forKey: "resultData")
    }
}

enum AXFixture {
    static let udid = "00000000-000000000000A001"
    static let native = CGSize(width: 440, height: 956)
    static let button = CGRect(x: 70, y: 110, width: 100, height: 44)

    static func archive(initial: Bool, cycle: Bool = false, missing: Bool = false, invalidFrame: Bool = false) -> Data {
        let app = FixtureReference(1)
        let button = FixtureReference(initial ? 2 : 12)
        let field = FixtureReference(initial ? 3 : 13)
        let children = missing ? [button] : [button, field]
        let references = cycle ? [app] : []
        let frame = invalidFrame ? CGRect(x: CGFloat.nan, y: 20, width: 120, height: 45) : self.button
        let appData: [Int: Any] = [8: children, 9: children, 21: NSValue(rect: CGRect(origin: .zero, size: native)), 33: "Lakeside"]
        let buttonData: [Int: Any] = [
            8: references, 9: references, 21: NSValue(rect: frame), 25: "save", 27: false, 30: true,
            33: NSAttributedString(string: initial ? "Before" : "Save"), 45: 2, 53: 42,
            120: URL(string: "https://example.com/")!,
        ]
        let fieldData: [Int: Any] = [8: [], 9: [], 28: true, 42: "Password", 45: 15, 51: 5, 53: "hidden"]
        let records = [
            FixtureResponse(5, buttonData, ref: button),
            FixtureResponse(2, "Keep this item", ref: button, attribute: 23),
            FixtureResponse(4, app), FixtureResponse(5, appData, ref: app), FixtureResponse(5, fieldData, ref: field),
        ]
        let kind = initial ? "AXPTreeDumpTypeInitialDump" : "AXPTreeDumpTypeAdditionalData"
        let archiver = NSKeyedArchiver(requiringSecureCoding: true)
        archiver.setClassName("AXPTranslatorResponse", for: FixtureResponse.self)
        archiver.setClassName("AXPTranslationObject", for: FixtureReference.self)
        archiver.encode(FixtureResponse(11, ["treeDump": records, "treeDumpType": kind]), forKey: NSKeyedArchiveRootObjectKey)
        archiver.finishEncoding()
        return archiver.encodedData
    }

    static func locator(udid: String = udid, encrypted: Bool = false) -> RemoteHIDLocator {
        RemoteHIDLocator(readConnections: { "tcp6 fd00::2.50000<->fd00::1.51000,Established," }, readListing: { _, _ in
            let handshake = xpc_dictionary_create(nil, nil, 0)
            xpc_dictionary_set_string(handshake, "MessageType", "Handshake")
            let device = xpc_dictionary_create(nil, nil, 0)
            xpc_dictionary_set_string(device, "UniqueDeviceID", udid.lowercased())
            xpc_dictionary_set_value(handshake, "Properties", device)
            let services = xpc_dictionary_create(nil, nil, 0)
            let service = xpc_dictionary_create(nil, nil, 0)
            let properties = xpc_dictionary_create(nil, nil, 0)
            xpc_dictionary_set_bool(properties, "UsesRemoteXPC", true)
            xpc_dictionary_set_bool(properties, "EncryptSocketData", encrypted)
            xpc_dictionary_set_value(service, "Properties", properties)
            xpc_dictionary_set_string(service, "Port", "52000")
            xpc_dictionary_set_value(services, "com.apple.accessibility.axAuditDaemon.remoteAXService", service)
            xpc_dictionary_set_value(handshake, "Services", services)
            return TPBServicesFromHandshake(handshake) ?? [:]
        })
    }

    /// A two-part DTX body. Fragment zero carries the length but no bytes.
    static func fragmented(_ packet: Data) -> Data {
        var header = Data(packet.prefix(32))
        header[10] = 3
        var result = header
        for (i, part) in [packet.dropFirst(32).prefix(12), packet.dropFirst(44)].enumerated() {
            header[8] = UInt8(i + 1)
            header.replaceSubrange(12..<16, with: withUnsafeBytes(of: UInt32(part.count).littleEndian) { Data($0) })
            result += header + part
        }
        return result
    }

    static func stream(changed: Bool = false) throws -> Data {
        let hello = try AccessibilityDTX.call("_notifyOfPublishedCapabilities:", NSDictionary(), id: 40)
        var first = try AccessibilityDTX.call("processDataFromRemoteDevice:", archive(initial: true) as NSData, id: 41)
        first[28] = 1
        let second = try AccessibilityDTX.call("processDataFromRemoteDevice:", archive(initial: false, missing: changed) as NSData, id: 42)
        return hello + fragmented(first) + second
    }
}

final class FixtureChannel: AccessibilityChannel {
    private let input: Mutex<Data>
    private let output = Mutex([Data]())
    private let closed = Mutex(false)
    var sent: [Data] { output.withLock { $0 } }
    var isClosed: Bool { closed.withLock { $0 } }

    init(_ bytes: Data) { input = Mutex(bytes) }

    func receive(_ count: Int) async throws -> Data {
        let chunk = input.withLock { bytes in
            let prefix = Data(bytes.prefix(count))
            bytes = Data(bytes.dropFirst(count))
            return prefix
        }
        if chunk.isEmpty { try await Task.sleep(for: .seconds(30)) }
        return chunk
    }

    func send(_ bytes: Data) async throws { output.withLock { $0.append(bytes) } }
    func close() { closed.withLock { $0 = true } }
}

@Suite("Physical accessibility service")
struct RemoteAXTests {
    @Test func translatesOnlyMatchingCompleteTrees() throws {
        var receiver = AccessibilityTree()
        #expect(try receiver.accept(AXFixture.archive(initial: true)) == nil)
        let tree = try #require(try receiver.accept(AXFixture.archive(initial: false)))
        #expect(tree.role == "Application" && tree.label == "Lakeside")
        #expect(tree.children.count == 2)
        #expect(tree.children.first == UIElement(
            role: "Button", label: "Save", value: "42", identifier: "save", hint: "Keep this item",
            frame: AXFixture.button, isEnabled: false, traits: ["selected"]
        ))
        let field = try #require(tree.children.last)
        #expect(field.label == "Password" && field.value == nil && field.traits == ["secureTextField", "focused"])
        #expect(throws: AccessibilityTree.Failure.changed) { try receiver.accept(AXFixture.archive(initial: false)) }
    }

    @Test func rejectsCyclesBadArchivesAndNonFiniteFrames() throws {
        var receiver = AccessibilityTree()
        #expect(throws: AccessibilityTree.Failure.invalid) { try receiver.accept(Data("not a tree".utf8)) }
        #expect(throws: AccessibilityTree.Failure.invalid) { try receiver.accept(AXFixture.archive(initial: true, cycle: true)) }
        _ = try receiver.accept(AXFixture.archive(initial: true))
        #expect(throws: AccessibilityTree.Failure.invalid) { try receiver.accept(AXFixture.archive(initial: false, invalidFrame: true)) }
    }

    @Test(arguments: DeviceOrientation.allCases)
    func convertsUprightPointsBackToTheNativePanel(turn: DeviceOrientation) throws {
        let panel = CGSize(width: 768, height: 1024)
        let child = UIElement(role: "Button", frame: AXFixture.button)
        let root = UIElement(role: "Application", frame: CGRect(origin: .zero, size: turn.uprightSize(for: panel)), children: [child])
        let mapped = try AccessibilityTree.native(root, size: panel, orientation: turn, platform: .iPadOS)
        #expect(mapped.frame.size == panel)
        let button = try #require(mapped.children.first)
        #expect(turn.uprightRect(for: button.frame, in: panel) == AXFixture.button)
    }

    @Test func portraitOnlyAppAndFloatingWindow() throws {
        let button = UIElement(role: "Button", frame: AXFixture.button)
        let root = UIElement(role: "Application", frame: CGRect(origin: .zero, size: AXFixture.native), children: [button])
        let mapped = try AccessibilityTree.native(root, size: AXFixture.native, orientation: .landscapeLeft, platform: .iOS)
        #expect(mapped == root)
        #expect(throws: AccessibilityTree.Failure.window) {
            try AccessibilityTree.native(root, size: CGSize(width: 834, height: 1194), orientation: .portrait, platform: .iPadOS)
        }
    }

    @Test func aSidewaysIPadPanelCanBeLockedInLandscape() throws {
        let panel = CGSize(width: 768, height: 1024)
        let root = UIElement(role: "Application", frame: CGRect(x: 0, y: 0, width: 1024, height: 768),
            children: [UIElement(role: "Button", frame: AXFixture.button)])
        let display = DisplaysResult.Display(currentOrientation: "rot0", nativeOrientation: "rot270")
        let tree = try AccessibilityTree.native(root, size: panel, orientation: .portrait, platform: .iPadOS, display: display)
        #expect(tree.children.first?.frame == CGRect(x: 614, y: 70, width: 44, height: 100))
    }

    @Test func subscribesAcknowledgesFragmentsAndUnsubscribes() async throws {
        let channel = FixtureChannel(try AXFixture.stream())
        let reader = RemoteAXReader { channel }
        let root = try await reader.read()
        #expect(root.children.first?.label == "Save")
        let packets = channel.sent
        try #require(packets.count == 4)
        #expect(packets[0].prefix(4) == Data([0x79, 0x5b, 0x3d, 0x1f]))
        #expect(try await AccessibilityDTX.read(from: FixtureChannel(packets[0])).selector == "_notifyOfPublishedCapabilities:")
        for index in [1, 3] {
            let frame = packets[index]
            #expect(try await AccessibilityDTX.read(from: FixtureChannel(frame)).selector == "clientNeedsAccessibility:")
            let count = frame.withUnsafeBytes { UInt32(littleEndian: $0.loadUnaligned(fromByteOffset: 72, as: UInt32.self)) }
            let argument = Data(frame.dropFirst(76).prefix(Int(count)))
            #expect(try NSKeyedUnarchiver.unarchivedObject(ofClass: NSNumber.self, from: argument)?.boolValue == (index == 1))
        }
        #expect(packets[2].count == 48 && packets[2][16] == 41 && packets[2][20] == 1 && packets[2][32] == 0)
        #expect(channel.isClosed)
    }

    @Test func rejectsOversizeTruncationAndUnrelatedFragments() async throws {
        var packet = AXFixture.fragmented(try AccessibilityDTX.call("test", NSNumber(value: 1), id: 2))
        packet[48] = 3
        var large = Data(packet.prefix(32))
        large[15] = 255
        for bytes in [packet, large, Data(packet.prefix(8))] {
            await #expect(throws: AccessibilityDTX.invalid) { try await AccessibilityDTX.read(from: FixtureChannel(bytes)) }
        }
    }

    @Test func transitionGetsOneFreshSubscription() async throws {
        let first = FixtureChannel(try AXFixture.stream(changed: true))
        let second = FixtureChannel(try AXFixture.stream())
        let reader = RemoteAXReader { first.isClosed ? second : first }
        #expect(try await reader.read().children.count == 2)
        #expect(first.isClosed && second.isClosed)
    }

    @Test func deadlineAndInvalidationCloseTheConnection() async throws {
        let silent = FixtureChannel(Data())
        let reader = RemoteAXReader(timeout: .milliseconds(40)) { silent }
        await #expect(throws: DeviceError.timedOut("the device's accessibility tree")) { try await reader.read() }
        #expect(silent.isClosed)
        let other = FixtureChannel(Data())
        let pending = RemoteAXReader { other }
        let task = Task { try await pending.read() }
        for _ in 0..<100 where other.sent.isEmpty { try await Task.sleep(for: .milliseconds(5)) }
        await pending.invalidate()
        await #expect(throws: CancellationError.self) { try await task.value }
        #expect(other.isClosed)
        await #expect(throws: CancellationError.self) { try await pending.read() }
    }
}
