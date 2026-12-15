import Observation
import SwiftUI
import TetherCore

extension DeviceSession {
    var simulatorUtilities: (any SimulatorUtilities)? {
        guard device.kind == .simulator, device.platform == .iOS || device.platform == .iPadOS else { return nil }
        return self as? any SimulatorUtilities
    }

    var androidUtilities: (any AndroidUtilities)? {
        guard device.platform == .android else { return nil }
        return self as? any AndroidUtilities
    }

    var supportsUtilities: Bool { simulatorUtilities != nil || androidUtilities != nil }

    /// Both platforms can change the time zone and clear an installed app's data.
    func utility(_ action: String, value: String? = nil, bundleID: String? = nil) async throws -> String {
        if let simulatorUtilities {
            return try await simulatorUtilities.simulatorUtility(action: action, value: value, bundleID: bundleID)
        }
        if let androidUtilities {
            return try await androidUtilities.androidUtility(action: action, value: value, bundleID: bundleID)
        }
        throw DeviceError.unsupported(action)
    }
}

/// One operation at a time for the related commands in a card. A command has no persistent
/// switch value unless the device can report it. Show its actual reply below the controls.
@MainActor @Observable
final class UtilityOperation {
    private(set) var isRunning = false
    private(set) var result: String?
    var error: String?

    func run(_ perform: () async throws -> String?) async {
        guard !isRunning else { return }
        isRunning = true
        result = nil
        error = nil
        defer { isRunning = false }
        do {
            result = try await perform()
        } catch is CancellationError {
        } catch {
            self.error = describe(error)
        }
    }
}

struct UtilityFeedback: View {
    let operation: UtilityOperation

    var body: some View {
        if operation.isRunning {
            ProgressView().controlSize(.small)
                .frame(maxWidth: .infinity)
                .padding(.bottom, 8)
        } else if let error = operation.error {
            ErrorBanner(message: error) { operation.error = nil }
                .padding(.horizontal, -10)
        } else if let result = operation.result {
            CardNote(result)
                .padding(.bottom, 8)
                .onAppear { AccessibilityNotification.Announcement(result).post() }
        }
    }
}
