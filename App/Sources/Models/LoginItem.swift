import Foundation
import Observation
import ServiceManagement

/// Whether Tether opens when the person logs in, as macOS reports it.
enum LoginItemStatus: Equatable, Sendable {
    case enabled
    case disabled
    /// Registered, but the person has to allow it in System Settings ▸ General ▸ Login Items.
    case requiresApproval
    /// macOS cannot find the app to register (it runs from a disk image or a build folder).
    case notFound
}

/// Registers the app as a login item. The live one is `SMAppService.mainApp`; the demo and tests
/// use `FakeLoginItemService`, which never registers anything.
@MainActor
protocol LoginItemService: AnyObject {
    var status: LoginItemStatus { get }
    func register() throws
    func unregister() throws
    /// Opens System Settings ▸ General ▸ Login Items.
    func openSystemSettings()
}

@MainActor
final class SystemLoginItemService: LoginItemService {
    private var service: SMAppService { .mainApp }

    var status: LoginItemStatus {
        switch service.status {
        case .enabled: .enabled
        case .requiresApproval: .requiresApproval
        case .notFound: .notFound
        case .notRegistered: .disabled
        @unknown default: .disabled
        }
    }

    func register() throws { try service.register() }
    func unregister() throws { try service.unregister() }
    func openSystemSettings() { SMAppService.openSystemSettingsLoginItems() }
}

/// A login item that lives in memory, for the demo and tests.
@MainActor
final class FakeLoginItemService: LoginItemService {
    var status: LoginItemStatus
    /// Set to make `register()` report approval needed, as macOS does when the person turned the
    /// app off in Login Items before.
    var registersAsRequiringApproval = false
    var failure: (any Error)?
    private(set) var openedSystemSettings = 0

    init(status: LoginItemStatus = .disabled) {
        self.status = status
    }

    func register() throws {
        if let failure { throw failure }
        status = registersAsRequiringApproval ? .requiresApproval : .enabled
    }

    func unregister() throws {
        if let failure { throw failure }
        status = .disabled
    }

    func openSystemSettings() { openedSystemSettings += 1 }
}

/// Settings ▸ General ▸ Open at Login: the switch and what macOS says about it. Read again each
/// time the pane shows, because the person can change it in System Settings.
@MainActor
@Observable
final class LoginItemModel {
    private(set) var status: LoginItemStatus
    /// Why the last change failed, until the next one.
    private(set) var errorMessage: String?
    @ObservationIgnored private let service: any LoginItemService

    init(service: any LoginItemService) {
        self.service = service
        status = service.status
    }

    /// The switch is on when the app is registered, approved or not.
    var isOn: Bool { status == .enabled || status == .requiresApproval }

    var needsApproval: Bool { status == .requiresApproval }

    func refresh() {
        status = service.status
    }

    func setOn(_ on: Bool) {
        do {
            if on { try service.register() } else { try service.unregister() }
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
        refresh()
    }

    func openSystemSettings() {
        service.openSystemSettings()
    }
}
