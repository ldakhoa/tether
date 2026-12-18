import TetherAndroid
import TetherCore

/// What `tether serve --android-only` says as it starts when the Android SDK it was pointed at
/// cannot run emulators: the first thing missing, or the SDK it uses instead of the one named, and
/// where to see the rest. The Mac still serves what it can, so this is a warning, never a reason
/// to stop.
enum DaemonAndroidNotice {
    static func notice(
        options: DaemonOptions,
        availability: [(backend: String, availability: BackendAvailability)],
        ignoredSetting: @autoclosure () -> String? = AndroidSDK.ignoredSetting()
    ) -> String? {
        guard options.androidOnly, !options.demo else { return nil }
        let doctor = "Run tether-fleet doctor android to see everything Android needs on this Mac."
        for (_, state) in availability {
            guard case .unavailable(let reason, let recovery) = state else { continue }
            return "\(reason)\(recovery.map { " \($0)" } ?? "") \(doctor)"
        }
        return ignoredSetting().map { "\($0) \(doctor)" }
    }
}
