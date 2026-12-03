import Foundation
import Testing

@testable import TetherPhysical

/// Sanitized `devicectl --json-output` files captured from Xcode 27.2 (devicectl 651.32). Names,
/// identifiers and serial numbers are replaced; shapes and values that matter are kept.
enum Fixture {
    static func data(_ name: String) throws -> Data {
        let url = try #require(Bundle.module.url(forResource: name, withExtension: "json", subdirectory: "Fixtures"))
        return try Data(contentsOf: url)
    }

    static func envelope<Result: Decodable>(_ name: String, as type: Result.Type) throws -> DeviceCtlEnvelope<Result> {
        try JSONDecoder().decode(DeviceCtlEnvelope<Result>.self, from: data(name))
    }

    static func result<Result: Decodable>(_ name: String, as type: Result.Type) throws -> Result {
        try #require(envelope(name, as: type).result)
    }

    static let phoneID = "00000000-0000-0000-0000-00000000A001"
    static let watchID = "00000000-0000-0000-0000-00000000A002"
    static let iPadID = "00000000-0000-0000-0000-00000000A003"
    static let simulatorID = "00000000-0000-0000-0000-00000000B001"
}
