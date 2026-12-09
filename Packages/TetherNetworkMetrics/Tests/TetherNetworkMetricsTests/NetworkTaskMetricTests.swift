import Foundation
import XCTest
@testable import TetherNetworkMetrics

final class NetworkTaskMetricTests: XCTestCase {
    func testLogFields() throws {
        let metric = NetworkTaskMetric(
            method: "POST", status: 201, durationMilliseconds: 12,
            requestBytes: 100, responseBytes: 200, endpoint: "catalog.list"
        )
        let data = try JSONEncoder().encode(metric)
        let fields = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        XCTAssertEqual(Set(fields.keys), ["method", "status", "durationMilliseconds", "requestBytes", "responseBytes", "endpoint"])

        let decoded = try XCTUnwrap(NetworkTaskMetric.decode(logMessage: String(decoding: data, as: UTF8.self)))
        XCTAssertEqual(decoded.method, "POST")
        XCTAssertEqual(decoded.status, 201)
        XCTAssertEqual(decoded.durationMilliseconds, 12)
        XCTAssertEqual(decoded.requestBytes, 100)
        XCTAssertEqual(decoded.responseBytes, 200)
        XCTAssertEqual(decoded.endpoint, "catalog.list")
    }

    func testMissingStatusAndEndpoint() throws {
        let decoded = try XCTUnwrap(NetworkTaskMetric.decode(
            logMessage: #"{"method":"GET","durationMilliseconds":0,"requestBytes":0,"responseBytes":0}"#
        ))
        XCTAssertNil(decoded.status)
        XCTAssertNil(decoded.endpoint)
    }

    func testInvalidFieldsAreRejected() {
        XCTAssertNil(NetworkTaskMetric.decode(
            logMessage: #"{"method":"GET","durationMilliseconds":0,"requestBytes":0,"responseBytes":0,"endpoint":"/users/42?token=abc"}"#
        ))
        XCTAssertNil(NetworkTaskMetric.decode(
            logMessage: #"{"method":"GET","durationMilliseconds":0,"requestBytes":-1,"responseBytes":0}"#
        ))
        XCTAssertNil(NetworkTaskMetric.decode(
            logMessage: #"{"method":"GET /users","durationMilliseconds":0,"requestBytes":0,"responseBytes":0}"#
        ))
    }
}
