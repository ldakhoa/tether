import CoreGraphics
import Foundation
import Testing
@testable import TetherLookin

@Suite struct FrameTests {
    @Test func encodesAndParsesFramesAcrossPartialReads() throws {
        let first = Frame(type: 202, tag: 7, payload: Data("hello".utf8)).encoded()
        let second = Frame(type: 200, tag: 8, payload: Data()).encoded()
        #expect(first.count == 16 + 5)
        #expect([UInt8](first.prefix(4)) == [0, 0, 0, 1])

        var buffer = first.prefix(10)
        #expect(try Frame.parse(&buffer).isEmpty)
        buffer.append(first.dropFirst(10))
        buffer.append(second.prefix(3))
        let frames = try Frame.parse(&buffer)
        #expect(frames.map(\.tag) == [7])
        #expect(frames.first?.payload == Data("hello".utf8))
        buffer.append(second.dropFirst(3))
        #expect(try Frame.parse(&buffer).map(\.type) == [200])
        #expect(buffer.isEmpty)
    }

    @Test func rejectsUnknownFramingVersion() {
        var buffer = Data([0, 0, 0, 2] + [UInt8](repeating: 0, count: 12))
        #expect(throws: (any Error).self) { try Frame.parse(&buffer) }
    }
}

@Suite struct ArchiveTests {
    @Test func readsFoundationValues() throws {
        let data = Payload.archive(
            [
                "text": "héllo", "number": 42, "real": 1.5, "flag": true, "bytes": Data([1, 2, 3]),
                "list": ["a", NSNull()], "rect": NSValue(rect: NSRect(x: 1, y: 2.5, width: 3, height: 4)),
            ] as NSDictionary)
        let root = try KeyedArchiveReader.decode(data)
        #expect(root["text"]?.string == "héllo")
        #expect(root["number"]?.int64 == 42)
        #expect(root["real"]?.double == 1.5)
        #expect(root["flag"]?.bool == true)
        #expect(root["bytes"]?.data == Data([1, 2, 3]))
        #expect(root["list"]?.array?.count == 2)
        #expect(root["list"]?.array?.last?.isNull == true)
        let rect = try #require(root["rect"]?.object)
        #expect(Decode.nsValue(rect) == .rect(CGRect(x: 1, y: 2.5, width: 3, height: 4)))
    }

    @Test func keepsArchivedClassNames() throws {
        let root = try KeyedArchiveReader.decode(Payload.archive(Payload.object(5, ["UILabel", "UIView"])))
        let object = try #require(root.object)
        #expect(object.className == "LookinObject")
        #expect(object["oid"]?.int64 == 5)
        #expect(object["classChainList"]?.array?.compactMap(\.string) == ["UILabel", "UIView"])
    }

    @Test func rejectsGarbage() {
        #expect(throws: (any Error).self) { try KeyedArchiveReader.decode(Data("not a plist".utf8)) }
        #expect(throws: (any Error).self) { try BinaryPlistReader.read(Data("bplist00".utf8)) }
    }

    @Test func writesRequestsUnderLookinClassNames() throws {
        let modification = AttributeModificationObject([
            ("targetOid", .object(NSNumber(value: 31))), ("setterSelector", .object("setText:")),
            ("attrType", .integer(24)), ("value", .object("Hi")),
        ])
        let data = try KeyedArchiveWriter.archive(ConnectionAttachmentObject([("0", .object(modification)), ("1", .integer(0))]))
        let decoded = try KeyedArchiveReader.decode(data)
        let root = try #require(decoded.object)
        #expect(root.className == "LookinConnectionAttachment")
        let inner = try #require(root["0"]?.object)
        #expect(inner.className == "LookinAttributeModification")
        #expect(inner["setterSelector"]?.string == "setText:")
        #expect(inner["targetOid"]?.int64 == 31)
    }
}

@Suite struct DecodingTests {
    @Test func decodesTheHierarchy() throws {
        let info = try KeyedArchiveReader.decode(Payload.archive(Payload.hierarchy()))
        let first = try #require(info["1"]?.array?.first)
        let window = try #require(Decode.node(first))
        #expect(window.className == "UIWindow")
        #expect(window.viewOID == 1)
        #expect(window.layerOID == 2)
        let root = try #require(window.children.first)
        #expect(root.viewController == LookinObjectReference(oid: 10, className: "ViewController"))
        #expect(root.bounds == CGRect(x: 0, y: 50, width: 402, height: 874))
        let label = try #require(root.children.first)
        #expect(label.className == "UILabel")
        #expect(label.isKind(of: "UIView"))
        #expect(label.ivarNames == ["ViewController.titleLabel"])
        #expect(label.frame == CGRect(x: 16, y: 100, width: 200, height: 21))
        #expect(label.backgroundColor?.hex == "#FF0000")
        #expect(root.children.last?.isHidden == true)
    }

    @Test func placesNodesOnScreenAccountingForScrolledBounds() throws {
        let info = try KeyedArchiveReader.decode(Payload.archive(Payload.hierarchy()))
        let windows = (info["1"]?.array ?? []).compactMap { Decode.node($0) }
        let hierarchy = LookinHierarchy(app: LookinApp(device: .simulator("X"), port: 1), windows: windows)
        let placed = hierarchy.flattened()
        #expect(placed.map(\.node.id) == [1, 20, 30, 40])
        #expect(placed.map(\.depth) == [0, 1, 2, 2])
        // The root view's bounds start at y 50, which shifts its subviews up.
        #expect(placed[2].screenFrame == CGRect(x: 16, y: 50, width: 200, height: 21))
        #expect(placed[2].parentID == 20)
        #expect(placed[3].isEffectivelyHidden)
        #expect(hierarchy.node(id: 31)?.viewOID == 30)
    }

    @Test func decodesAttributeGroups() throws {
        let groups = Decode.attributeGroups(try KeyedArchiveReader.decode(Payload.archive(Payload.attributeGroups())))
        let attributes = Dictionary(
            uniqueKeysWithValues: LookinAttributeGroup.attributes(in: groups).map { ($0.identifier, $0) })
        #expect(groups.map(\.identifier) == ["l", "vl", "lb"])
        #expect(attributes["l_f_f"]?.value == .rect(CGRect(x: 16, y: 100, width: 200, height: 21)))
        #expect(attributes["vl_v_h"]?.value == .bool(false))
        #expect(attributes["vl_v_o"]?.value == .number(0.5))
        #expect(attributes["vl_b_b"]?.value == .color(LookinColor(red: 0, green: 0.5, blue: 1)))
        #expect(attributes["lb_t_t"]?.value == .string("Hello"))
        #expect(attributes["lb_t_t"]?.type == .string)
    }

    @Test func readsServerErrors() throws {
        let envelope = try ResponseEnvelope(payload: Payload.response(nil, error: Payload.error(-500, "Object not found")))
        #expect(envelope.error?.code == -500)
        #expect(envelope.error?.message == "Object not found")
        #expect(envelope.protocolVersion == 7)
    }

    @Test func findsSimulatorInPaths() {
        let udid = "2C3B1E2A-0D1F-4B6E-9A8C-1234567890AB"
        let path = "/Users/me/Library/Developer/CoreSimulator/Devices/\(udid)/data/Containers/Bundle/Application/X/App.app/App"
        #expect(ProcessListenerScanner.simulatorUDID(inPath: path) == udid)
        #expect(ProcessListenerScanner.simulatorUDID(inPath: "/Applications/Lookin.app/Contents/MacOS/Lookin") == nil)
        #expect(ProcessListenerScanner.simulatorUDID(inPath: "/x/CoreSimulator/Devices/notauuid/y") == nil)
    }

    @Test func encodesValuesForSetters() throws {
        #expect(try LookinClient.encode(.bool(true), as: .bool) as? NSNumber == NSNumber(value: true))
        #expect(try LookinClient.encode(.number(3), as: .long) as? NSNumber == NSNumber(value: 3))
        #expect(throws: LookinError.self) { try LookinClient.encode(.number(3.5), as: .long) }
        #expect(try LookinClient.encode(.string("x"), as: .string) as? String == "x")
        let color = try LookinClient.encode(.color(LookinColor(red: 1, green: 0, blue: 0)), as: .color) as? [NSNumber]
        #expect(color == [1, 0, 0, 1])
        #expect(throws: LookinError.self) { try LookinClient.encode(.string("x"), as: .affineTransform) }
        let image = try LookinClient.image(Payload.png)
        #expect(image.pixelWidth == 2 && image.pixelHeight == 3)
    }
}
