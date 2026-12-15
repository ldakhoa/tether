/// Android device settings and package operations available through an Android session.
public protocol AndroidUtilities: Sendable {
    func androidUtility(action: String, value: String?, bundleID: String?) async throws -> String
}
