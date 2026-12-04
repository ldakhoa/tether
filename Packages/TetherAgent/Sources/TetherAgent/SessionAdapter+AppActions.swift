import Foundation
import TetherCore
internal import TetherCoreFFI

// The app-actions half of `FfiSessionHost`: `TetherCore.AppActionsSession`'s push notification,
// permission, status bar and keychain calls. A session that is not an `AppActionsSession`, or
// whose `appActions` leaves the action out, throws the same `unsupported` error a missing
// capability does; the core turns that into a sentence that names the device.
//
// Enum-like values cross as the raw values both sides share (see `FfiStatusBarOverride`).

extension SessionAdapter {
    func sendPushNotification(payload: Data, bundleId: String) async throws {
        let actions = try appActions(.pushNotifications, "sending push notifications")
        try await bridging { try await actions.sendPushNotification(payload, to: bundleId) }
    }

    func changePermission(change: String, service: String, bundleId: String?) async throws {
        let actions = try appActions(.permissions, "changing permissions")
        guard let change = PermissionChange(rawValue: change) else {
            throw FfiDeviceError.OperationFailed(message: "\"\(change)\" is not a way to change a permission.")
        }
        guard let service = PrivacyService(rawValue: service) else {
            throw FfiDeviceError.OperationFailed(message: "\"\(service)\" is not a service whose permission can be changed.")
        }
        try await bridging { try await actions.changePermission(change, of: service, for: bundleId) }
    }

    func setStatusBarOverride(statusBar: FfiStatusBarOverride?) async throws {
        let actions = try appActions(.statusBar, "overriding the status bar")
        let override = try statusBar.map(StatusBarOverride.init)
        try await bridging { try await actions.setStatusBarOverride(override) }
    }

    func resetKeychain() async throws {
        let actions = try appActions(.keychainReset, "resetting the keychain")
        try await bridging { try await actions.resetKeychain() }
    }

    /// The session as an `AppActionsSession`, when it can do `kind`.
    private func appActions(_ kind: AppActionKinds, _ operation: String) throws -> any AppActionsSession {
        guard let actions = session as? any AppActionsSession, actions.appActions.contains(kind) else {
            throw FfiDeviceError.Unsupported(operation: operation)
        }
        return actions
    }
}

// MARK: Conversions

extension StatusBarOverride {
    /// Reads the raw values the core sends; one this side does not know is refused, not dropped.
    init(_ value: FfiStatusBarOverride) throws {
        func parse<T: RawRepresentable>(_ raw: String?, _ what: String) throws -> T?
        where T.RawValue == String {
            guard let raw else { return nil }
            guard let parsed = T(rawValue: raw) else {
                throw FfiDeviceError.OperationFailed(message: "\"\(raw)\" is not a \(what) this device knows.")
            }
            return parsed
        }
        self.init(
            time: value.time,
            dataNetwork: try parse(value.dataNetwork, "data network"),
            wifiMode: try parse(value.wifiMode, "Wi-Fi mode"),
            wifiBars: value.wifiBars.map(Int.init),
            cellularMode: try parse(value.cellularMode, "cellular mode"),
            cellularBars: value.cellularBars.map(Int.init),
            operatorName: value.operatorName,
            batteryState: try parse(value.batteryState, "battery state"),
            batteryLevel: value.batteryLevel.map(Int.init)
        )
    }
}
