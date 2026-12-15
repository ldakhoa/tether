import Foundation
import Testing
@testable import TetherPhysical

@Suite struct SplitViewDriverWireTests {
    @Test func onlySplitViewRequestsAskTheDriverForAllVisibleWindowBounds() throws {
        let ordinary = DriverWire.Tree(bundleID: nil, candidates: ["com.example.app"])
        let ordinaryData = try JSONEncoder().encode(ordinary)
        #expect(!String(decoding: ordinaryData, as: UTF8.self).contains("includeWindows"))
        #expect(try JSONDecoder().decode(DriverWire.Tree.self, from: ordinaryData).includeWindows == nil)

        let split = DriverWire.Tree(bundleID: "com.apple.springboard", candidates: ["com.example.app"], includeWindows: true)
        let encoded = try JSONEncoder().encode(split)
        #expect(try JSONDecoder().decode(DriverWire.Tree.self, from: encoded) == split)
    }
}
