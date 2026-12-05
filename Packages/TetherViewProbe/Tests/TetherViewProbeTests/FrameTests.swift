import Foundation
import Testing

@testable import TetherViewProbe

@Suite("Frames")
struct FrameTests {
    @Test("A frame is its body length, its JSON length, the JSON and the attachment, big-endian")
    func layout() {
        let frame = ProbeFrame(json: Data("{}".utf8), attachment: Data([0xAA, 0xBB, 0xCC]))
        #expect([UInt8](frame.encoded()) == [0, 0, 0, 9, 0, 0, 0, 2, 0x7B, 0x7D, 0xAA, 0xBB, 0xCC])
    }

    @Test("Frames read back whole, several in one read")
    func severalInOneRead() throws {
        let first = ProbeFrame(json: Data(#"{"id":1}"#.utf8))
        let second = ProbeFrame(json: Data(#"{"id":2}"#.utf8), attachment: Data(repeating: 7, count: 100))
        var reader = ProbeFrameReader(maximumBodyLength: 1024)
        reader.append(first.encoded() + second.encoded())
        #expect(try reader.next() == first)
        #expect(try reader.next() == second)
        #expect(try reader.next() == nil)
        #expect(reader.pendingByteCount == 0)
    }

    @Test("A frame split at any byte reads back once it is complete")
    func splitAtEveryByte() throws {
        let frame = ProbeFrame(json: Data(#"{"id":3,"result":{}}"#.utf8), attachment: Data([1, 2, 3, 4]))
        let bytes = frame.encoded()
        for cut in 1..<bytes.count {
            var reader = ProbeFrameReader(maximumBodyLength: 1024)
            reader.append(bytes.prefix(cut))
            #expect(try reader.next() == nil)
            reader.append(bytes.dropFirst(cut))
            #expect(try reader.next() == frame)
        }
    }

    @Test("A frame byte by byte")
    func byteByByte() throws {
        let frame = ProbeFrame(json: Data(#"{"id":4}"#.utf8))
        var reader = ProbeFrameReader(maximumBodyLength: 1024)
        var frames: [ProbeFrame] = []
        for byte in frame.encoded() {
            reader.append(Data([byte]))
            if let next = try reader.next() { frames.append(next) }
        }
        #expect(frames == [frame])
    }

    @Test("A body over the limit is refused from its length alone, before it arrives")
    func tooLarge() {
        var reader = ProbeFrameReader(maximumBodyLength: 1000)
        reader.append(Data([0, 0x10, 0, 0]))  // 1 MiB announced, nothing more sent
        #expect(throws: ProbeFrameError.tooLarge(1 << 20, limit: 1000)) { try reader.next() }
    }

    @Test("A body too short for its JSON length field is refused")
    func tooShort() {
        var reader = ProbeFrameReader(maximumBodyLength: 1000)
        reader.append(Data([0, 0, 0, 2, 0, 0]))
        #expect(throws: ProbeFrameError.tooShort) { try reader.next() }
    }

    @Test("A JSON length past the body is refused")
    func jsonLengthOutOfRange() {
        var reader = ProbeFrameReader(maximumBodyLength: 1000)
        reader.append(Data([0, 0, 0, 6, 0, 0, 0, 9, 0x7B, 0x7D]))
        #expect(throws: ProbeFrameError.jsonLengthOutOfRange) { try reader.next() }
    }

    @Test("Requests are JSON with an id, a method and parameters")
    func requestEncoding() throws {
        let request = ProbeRequest(
            id: 7, method: "layerImage", params: ["id": .int(42), "maxPixels": .int(2048), "flag": .bool(true)])
        let frame = try request.frame()
        #expect(frame.attachment.isEmpty)
        let object = try #require(try JSONSerialization.jsonObject(with: frame.json) as? [String: Any])
        #expect(object["id"] as? Int == 7)
        #expect(object["method"] as? String == "layerImage")
        let params = try #require(object["params"] as? [String: Any])
        #expect(params["id"] as? Int == 42)
        #expect(params["maxPixels"] as? Int == 2048)
        #expect(params["flag"] as? Bool == true)
    }

    @Test("A response without an id is malformed")
    func responseWithoutID() {
        #expect(throws: ViewProbeError.self) { try ProbeResponse(frame: ProbeFrame(json: Data(#"{"result":{}}"#.utf8))) }
    }

    @Test("A response carries its error, or a result decoded by type")
    func responses() throws {
        let failed = try ProbeResponse(frame: ProbeFrame(json: ScriptedProbe.error(3, code: "objectNotFound", message: "Gone.")))
        #expect(failed.id == 3)
        #expect(failed.error == ProbeWireError(code: "objectNotFound", message: "Gone.", supported: nil))

        let image = try ProbeResponse(
            frame: ProbeFrame(json: ScriptedProbe.result(4, #"{"format":"png","width":10,"height":20,"scale":2}"#)))
        let wire = try image.result(WireImage.self)
        #expect(wire.width == 10 && wire.height == 20 && wire.scale == 2)
        #expect(throws: ViewProbeError.self) { try image.result(WireHierarchy.self) }
    }
}
