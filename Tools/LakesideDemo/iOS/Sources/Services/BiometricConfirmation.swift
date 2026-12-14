import LocalAuthentication

/// Asks the person to confirm a booking with Face ID or Touch ID, for `-LakesideConfirm
/// biometrics`. There is no passcode fallback: only a match confirms.
enum BiometricConfirmation {
    /// Why a booking was not confirmed; the raw value is what the log line says.
    enum Failure: String, Error, Sendable {
        /// The person or the system closed the prompt.
        case cancelled
        /// The face or finger did not match, and the prompt gave up.
        case failed
        /// No biometrics are enrolled, the device has no sensor, or it has no passcode.
        case unavailable
    }

    /// Shows the system's prompt with `reason` under it; returns nil once the person is confirmed.
    static func confirm(reason: String, cancelTitle: String) async -> Failure? {
        let context = LAContext()
        context.localizedCancelTitle = cancelTitle
        // An empty fallback title hides "Enter Password" after a failed match.
        context.localizedFallbackTitle = ""
        var error: NSError?
        guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error) else {
            return (error as? LAError)?.code == .biometryLockout ? .failed : .unavailable
        }
        do {
            try await context.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, localizedReason: reason)
            return nil
        } catch let error as LAError {
            switch error.code {
            case .authenticationFailed, .biometryLockout: return .failed
            case .biometryNotAvailable, .biometryNotEnrolled, .passcodeNotSet: return .unavailable
            default: return .cancelled
            }
        } catch {
            return .cancelled
        }
    }
}
