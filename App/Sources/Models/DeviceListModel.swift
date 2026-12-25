import AppKit
import Foundation
import Observation
import TetherCore
import TetherSimulator

struct BackendStatus: Identifiable, Equatable, Sendable {
    let name: String
    let availability: BackendAvailability
    var id: String { name }

    /// Backends whose absence is normal: a Mac without the Android SDK is not missing anything,
    /// so the sidebar does not offer to install it. By display name, which is what the registry
    /// reports.
    static let quietWhenUnavailable: Set<String> = ["Android Emulators", "Android Devices"]

    var isQuietWhenUnavailable: Bool { Self.quietWhenUnavailable.contains(name) }
}

@MainActor
@Observable
final class DeviceListModel {
    private(set) var devices: [DeviceDescriptor] = []
    private(set) var sections: [DeviceSection] = []
    private(set) var backends: [BackendStatus] = []
    private(set) var hasLoaded = false
    /// Devices this window asked to boot or shut down and that have not settled yet.
    private(set) var transitioning: Set<DeviceID> = []
    var selection: DeviceID? {
        didSet {
            if selection != nil { pinsEmptySelection = false }
            // Choosing a device by hand forgets the one from the last launch.
            if !isApplying { rememberedSelection = nil }
            if selection != oldValue, let selection, selection != .noDevicesRow {
                store?.set(selection.rawValue, forKey: Keys.selection)
            }
        }
    }
    /// Keeps the selection empty when the list changes, until something is selected.
    private var pinsEmptySelection = false

    /// Selects nothing, and keeps it that way as the list changes until a device is chosen.
    func clearSelection() {
        selection = nil
        pinsEmptySelection = true
    }
    /// A device to select by name once it is listed, from a launch argument.
    private var pendingSelectionName: String?
    var errorMessage: String?
    /// The sidebar's filter text.
    var filterText = "" {
        didSet { store?.set(filterText, forKey: Keys.filter) }
    }
    /// Stored only once it changes: reading the default at launch must not save it, or a later
    /// change of the default would never reach anyone who had opened the app before.
    var sortOrder = DeviceSortOrder.recent {
        didSet {
            guard sortOrder != oldValue else { return }
            store?.set(sortOrder.rawValue, forKey: Keys.sort)
        }
    }
    var groupFilter = DeviceGroupFilter.all {
        didSet { store?.set(groupFilter.rawValue, forKey: Keys.groups) }
    }
    /// When each device was last seen running, here or (for a simulator) anywhere on this Mac.
    /// The Recent sort order reads it. Selecting a device does not count, so walking the list
    /// with the arrow keys never reorders it.
    private(set) var lastUsed: [DeviceID: Date] = [:]
    /// Sidebar sections the person collapsed, by `DeviceGroup.sectionKey` or
    /// `SidebarArrangement.unavailableKey`.
    var collapsedSections: Set<String> = [] {
        didSet { store?.set(collapsedSections.sorted(), forKey: Keys.collapsed) }
    }
    /// The device a Rename… menu command asked the sidebar to rename.
    var renameRequest: DeviceID?
    /// The device whose Edit… or Duplicate… sheet the sidebar shows (asked by its context menu,
    /// or by a demo launch argument).
    var emulatorSheetRequest: EmulatorSheetRequest?
    /// The platform a File ▸ New Simulator command asked the sidebar to create a device for.
    var createRequest: DevicePlatform?
    /// What each backend that can create devices offers. Empty until loaded.
    private(set) var catalogs: [BackendCatalog] = []
    /// The simulators and emulators the person removed from the list (`Preferences.hiddenDevices`).
    private(set) var hiddenIDs: Set<DeviceID> = [] {
        didSet { store?.set(hiddenIDs.map(\.rawValue).sorted(), forKey: Preferences.hiddenDevices) }
    }

    private let registry: DeviceRegistry
    /// Keeps the selection, filter, sort order and collapsed sections between launches. Nil in
    /// the demo and under tests, which always start the same way.
    @ObservationIgnored private let store: UserDefaults?
    /// The device selected when the app last quit, selected again once it is listed.
    @ObservationIgnored private var rememberedSelection: DeviceID?
    @ObservationIgnored private var isApplying = false

    enum Keys {
        static let selection = "SidebarSelection"
        static let filter = "SidebarFilter"
        /// Not "SidebarSort": early builds saved their default (by name) under that key at every
        /// launch, so a value there says nothing about what the person chose.
        static let sort = "SidebarSortOrder"
        static let groups = "SidebarGroups"
        static let collapsed = "SidebarCollapsedSections"
        /// Device ID to when it was last seen running, as seconds since the reference date.
        static let lastUsed = "SidebarLastUsed"
    }

    /// How each simulator was last restarted as Slim or Full Simulator, here or in the browser
    /// page: slim (true) or full. A simulator not in it starts as
    /// `Preferences.startSimulatorsSlim` says. Kept in `SimulatorSlimChoices`, which the
    /// simulator backend reads at every start, and read from there each time.
    var slimChoices: [DeviceID: Bool] {
        store == nil ? keptSlimChoices : SimulatorSlimChoices(store: store).all
    }

    /// The choices of a model without preferences (the demo, some tests), kept for its lifetime.
    @ObservationIgnored private var keptSlimChoices: [DeviceID: Bool] = [:]

    private func setSlimChoice(_ slim: Bool?, for id: DeviceID) {
        if store == nil {
            keptSlimChoices[id] = slim
        } else {
            SimulatorSlimChoices(store: store).set(slim, for: id)
        }
    }

    /// When a device was last used outside the app, if that can be told. Nil in the demo and
    /// under tests.
    @ObservationIgnored private let usedElsewhere: @Sendable (DeviceDescriptor) -> Date?

    init(
        registry: DeviceRegistry, store: UserDefaults? = LaunchOptions.current.usesDemo ? nil : .standard,
        usedElsewhere: (@Sendable (DeviceDescriptor) -> Date?)? = nil
    ) {
        self.registry = registry
        self.store = store
        if let usedElsewhere {
            self.usedElsewhere = usedElsewhere
        } else if store == nil {
            self.usedElsewhere = { _ in nil }
        } else {
            self.usedElsewhere = { SimulatorRecency.lastChange(of: $0) }
        }
        guard let store else { return }
        let used = store.dictionary(forKey: Keys.lastUsed) as? [String: Double] ?? [:]
        lastUsed = Dictionary(uniqueKeysWithValues: used.map { (DeviceID(rawValue: $0.key), Date(timeIntervalSinceReferenceDate: $0.value)) })
        rememberedSelection = store.string(forKey: Keys.selection).map(DeviceID.init(rawValue:))
        filterText = store.string(forKey: Keys.filter) ?? ""
        sortOrder = store.string(forKey: Keys.sort).flatMap(DeviceSortOrder.init(rawValue:)) ?? .recent
        groupFilter = store.string(forKey: Keys.groups).flatMap(DeviceGroupFilter.init(rawValue:)) ?? .all
        collapsedSections = Set(store.stringArray(forKey: Keys.collapsed) ?? [])
        hiddenIDs = Set((store.stringArray(forKey: Preferences.hiddenDevices) ?? []).map(DeviceID.init(rawValue:)))
    }

    /// The sections as the sidebar shows them: filtered, sorted, unavailable devices apart.
    var arrangement: SidebarArrangement {
        SidebarArrangement.arrange(sections, query: filterText, groups: groupFilter, order: sortOrder, lastUsed: lastUsed)
    }

    var selectedDevice: DeviceDescriptor? {
        guard let selection else { return nil }
        return devices.first { $0.id == selection }
    }

    /// The sections narrowed by the filter field.
    var filteredSections: [DeviceSection] {
        DeviceFilter.filter(sections, query: filterText)
    }

    var bootedDevices: [DeviceDescriptor] {
        sections.flatMap(\.devices).filter(\.isBooted)
    }

    var unavailableBackends: [BackendStatus] {
        backends.filter {
            guard case .unavailable = $0.availability else { return false }
            return !$0.isQuietWhenUnavailable
        }
    }

    func device(_ id: DeviceID) -> DeviceDescriptor? {
        devices.first { $0.id == id }
    }

    // MARK: Removing devices from the list

    /// The devices the sidebar lists: all but the removed ones, except that a removed device
    /// that is running (an agent or the person started it) shows until it shuts down.
    var listedDevices: [DeviceDescriptor] {
        devices.filter { !hiddenIDs.contains($0.id) || Self.isRunning($0) }
    }

    /// The removed devices this Mac still has, by name, for Settings ▸ Simulators.
    var hiddenDevices: [DeviceDescriptor] {
        devices.filter { hiddenIDs.contains($0.id) }
            .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    /// Simulators and emulators can be removed; real devices come and go with their cable.
    func canHide(_ device: DeviceDescriptor) -> Bool {
        device.kind != .physical && !hiddenIDs.contains(device.id)
    }

    /// Whether Unpair… is offered for the device: a real iPhone or iPad this Mac trusts.
    func canUnpair(_ device: DeviceDescriptor) -> Bool {
        device.canBeUnpaired
    }

    /// Removes the device from the list without deleting it.
    func hide(_ id: DeviceID) {
        guard let device = device(id), device.kind != .physical else { return }
        hiddenIDs.insert(id)
        sections = DeviceSection.sections(for: listedDevices)
        if selection == id, !listedDevices.contains(where: { $0.id == id }) {
            selection = bootedDevices.first?.id ?? sections.first?.devices.first?.id
        }
    }

    /// Puts a removed device back in the list.
    func restore(_ id: DeviceID) {
        guard hiddenIDs.remove(id) != nil else { return }
        sections = DeviceSection.sections(for: listedDevices)
    }

    private static func isRunning(_ device: DeviceDescriptor) -> Bool {
        switch device.state {
        case .booting, .booted, .shuttingDown: true
        case .shutdown, .unavailable: false
        }
    }

    func apply(_ devices: [DeviceDescriptor]) {
        isApplying = true
        defer { isApplying = false }
        // Only simulators and emulators can be deleted from under a review. A physical device
        // that drops off the list is more often a loose cable, and what the person has marked on
        // it stays until they close it.
        let listed = Set(devices.map(\.id))
        if hasLoaded, onDevicesVanished != nil {
            for device in self.devices where device.kind != .physical {
                // Keep the last confirmed identity across a console-only listing.
                if missingDevices[device.id] == nil { missingDevices[device.id] = device }
            }
        }
        self.devices = devices
        forgetListedVanished(devices)
        let checking = Set(vanishedChecks.values.flatMap(\.ids))
        let missing = missingDevices.values.filter { !checking.contains($0.id) && !listed.contains($0.id) }
        noteUse(of: devices)
        sections = DeviceSection.sections(for: listedDevices)
        hasLoaded = true
        if !missing.isEmpty { confirmVanished(missing) }
        if let name = pendingSelectionName {
            // Wait for the named device: backends list their devices at different times, and
            // picking another one meanwhile would open a session on it.
            guard let match = devices.first(where: { $0.name == name }) else { return }
            pendingSelectionName = nil
            selection = match.id
            return
        }
        if pinsEmptySelection { return }
        if let remembered = rememberedSelection, device(remembered) != nil {
            rememberedSelection = nil
            selection = remembered
            return
        }
        if selection == nil || (selection != .noDevicesRow && device(selection!) == nil) {
            selection = bootedDevices.first?.id ?? sections.first?.devices.first?.id
        }
    }

    /// A running device was used now; a stopped simulator was used when it last changed on disk.
    /// Times only move forward, and a running device's is rewritten at most once a minute.
    func noteUse(of devices: [DeviceDescriptor], now: Date = .now) {
        var used = lastUsed
        for device in devices {
            let known = used[device.id]
            if device.isBooted {
                if known.map({ now.timeIntervalSince($0) > 60 }) ?? true { used[device.id] = now }
            } else if let elsewhere = usedElsewhere(device), known.map({ elsewhere > $0 }) ?? true {
                used[device.id] = elsewhere
            }
        }
        guard used != lastUsed else { return }
        lastUsed = used
        store?.set(
            Dictionary(uniqueKeysWithValues: used.map { ($0.key.rawValue, $0.value.timeIntervalSinceReferenceDate) }),
            forKey: Keys.lastUsed)
    }

    /// The whole list in the Recent order, whatever order the sidebar shows, for remote control's
    /// clients. A list can reach them before `apply` has seen it, so its use is noted first.
    func inRecentOrder(_ devices: [DeviceDescriptor], now: Date = .now) -> [DeviceDescriptor] {
        if devices != self.devices { noteUse(of: devices.filter { $0.backendID != FleetUSBDevices.backendID }, now: now) }
        return SidebarArrangement.recentOrder(of: devices, lastUsed: lastUsed)
    }

    /// What a launch argument asked to select instead of the first running device.
    enum LaunchSelection: Equatable {
        case device(named: String)
        case nothing
    }

    /// Call before the first list arrives.
    func selectAtLaunch(_ choice: LaunchSelection) {
        switch choice {
        case .device(let name):
            pendingSelectionName = name
            // The argument replaces the device remembered from the last launch, which would
            // otherwise take the selection back at the next list.
            rememberedSelection = nil
            if hasLoaded { apply(devices) }
        case .nothing:
            pendingSelectionName = nil
            selection = nil
            pinsEmptySelection = true
        }
    }

    func refreshAvailability() async {
        backends = await registry.availability().map { BackendStatus(name: $0.backend, availability: $0.availability) }
    }

    func reload() async {
        await refreshAvailability()
        apply(await registry.refresh())
    }

    func isTransitioning(_ id: DeviceID) -> Bool {
        if transitioning.contains(id) { return true }
        guard let state = device(id)?.state else { return false }
        return state == .booting || state == .shuttingDown
    }

    /// Whether `id` starts slim: as the person last restarted it, or as the setting says.
    func startsSlim(_ id: DeviceID) -> Bool {
        slimChoices[id] ?? (store ?? .standard).bool(forKey: Preferences.startSimulatorsSlim)
    }

    /// Starts a device, slim when `startsSlim` says so.
    func boot(_ id: DeviceID, slim: Bool? = nil) {
        let options = BootOptions(slim: slim ?? startsSlim(id))
        perform(on: id, failure: "Could not start the device") { try await $0.boot(id, options: options) }
    }

    /// Starts a stopped Android emulator without the state it saved when it last shut down.
    func coldBoot(_ id: DeviceID) {
        perform(on: id, failure: "Could not start the emulator") { try await $0.boot(id, options: BootOptions(coldBoot: true)) }
    }

    /// Whether the context menu offers Cold Boot and Wipe Data…: for an Android emulator Tether
    /// manages, while it is stopped.
    func isManagedEmulator(_ device: DeviceDescriptor) -> Bool {
        device.kind == .emulator && device.platform == .android && canManage(device)
    }

    /// An emulator's settings for Edit…, read from its files.
    func emulatorConfiguration(_ id: DeviceID) async throws -> EmulatorConfiguration {
        try await registry.emulatorConfiguration(id)
    }

    /// Saves Edit…'s settings for the emulator's next start; the reason when it can't.
    func configureEmulator(_ id: DeviceID, _ configuration: EmulatorConfiguration) async -> String? {
        guard !transitioning.contains(id) else { return "\(device(id)?.name ?? "The emulator") is busy; try again in a moment." }
        transitioning.insert(id)
        defer { transitioning.remove(id) }
        do {
            try await registry.configureEmulator(id, configuration)
            // Show the new name at once instead of waiting for the registry's next update.
            apply(await registry.devices())
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    /// Copies a stopped virtual device under `name` and selects the copy. Android reports progress.
    func duplicateDevice(_ id: DeviceID, name: String, progress: @escaping @Sendable (Double) -> Void) async -> String? {
        guard let device = device(id), device.kind != .physical else { return "This device can’t be duplicated." }
        guard device.state == .shutdown, !transitioning.contains(id) else { return "Shut down \(device.name) before duplicating it." }
        transitioning.insert(id)
        defer { transitioning.remove(id) }
        do {
            let copy = if device.kind == .simulator {
                try await registry.cloneSimulator(id, name: name)
            } else {
                try await registry.duplicateDevice(id, name: name, progress: progress)
            }
            apply(await registry.devices())
            selection = copy.id
            return nil
        } catch is CancellationError {
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    /// A device may have started while the confirmation was open. Check again before closing its session.
    func wipeData(_ id: DeviceID) {
        guard let device = device(id), device.kind != .physical else { return }
        let failure = device.kind == .simulator ? "Could not erase the simulator" : "Could not wipe the emulator"
        guard device.state == .shutdown else {
            errorMessage = "\(failure). Shut down \(device.name) first."
            return
        }
        perform(on: id, failure: failure) { registry in
            if device.kind == .simulator {
                try await registry.eraseSimulator(id)
            } else {
                try await registry.wipeDeviceData(id)
            }
        }
    }

    func shutdown(_ id: DeviceID) {
        perform(on: id, failure: "Could not shut down the device") { try await $0.shutdown(id) }
    }

    /// Shuts the device down and starts it again, slim when `startsSlim` says so.
    func restart(_ id: DeviceID, slim: Bool? = nil) {
        let options = BootOptions(slim: slim ?? startsSlim(id), slimChoice: slim)
        perform(on: id, failure: "Could not restart the device") { registry in
            try await registry.shutdown(id)
            try await registry.boot(id, options: options)
        }
    }

    /// Restart as Slim (or Full) Simulator: restarts the simulator that way and remembers the
    /// choice, so it starts that way from now on.
    func restart(_ id: DeviceID, choosingSlim slim: Bool) {
        guard !transitioning.contains(id) else { return }
        setSlimChoice(slim, for: id)
        restart(id, slim: slim)
    }

    // MARK: Shared caches

    /// A shared-cache build this window started, by runtime ID, while it runs or after it failed.
    /// A build started anywhere else (the browser page, the `tether` command, an agent) shows
    /// through `DeviceDescriptor.sharedCacheBuilding` instead.
    enum SharedCacheBuild: Equatable {
        case building
        case failed(String)
    }

    private(set) var sharedCacheBuilds: [String: SharedCacheBuild] = [:]

    /// Builds the shared cache of the device's runtime, then reads the devices again so their
    /// Info tabs show the new status. A second request for the same runtime does nothing while
    /// the first runs.
    func buildSharedCache(for device: DeviceDescriptor) {
        guard let runtimeID = device.runtimeID, sharedCacheBuilds[runtimeID] != .building else { return }
        sharedCacheBuilds[runtimeID] = .building
        let registry = registry
        Task {
            do {
                _ = try await registry.buildSharedCache(runtimeID: runtimeID)
                sharedCacheBuilds[runtimeID] = nil
            } catch {
                sharedCacheBuilds[runtimeID] = .failed(error.localizedDescription)
            }
            apply(await registry.refresh())
        }
    }

    // MARK: Creating and removing devices

    func loadCatalogs() async {
        catalogs = await registry.catalogs()
    }

    /// True when the device's backend can create, rename and delete devices.
    func canManage(_ device: DeviceDescriptor) -> Bool {
        catalogs.contains { $0.backendID == device.backendID }
    }

    var canCreateDevices: Bool { !catalogs.isEmpty }

    func createDevice(backendID: String, name: String, templateID: String, runtimeID: String) async -> String? {
        do {
            let device = try await registry.createDevice(backendID: backendID, name: name, templateID: templateID, runtimeID: runtimeID)
            selection = device.id
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    func rename(_ id: DeviceID, to name: String) {
        perform(on: id, failure: "Could not rename the device") { try await $0.renameDevice(id, to: name) }
    }

    @ObservationIgnored var onDeviceDeleted: (@MainActor @Sendable (DeviceID) -> Void)?
    /// Called with the simulators and emulators that two listings in a row no longer show,
    /// however they went: deleted from the sidebar or by an agent, or removed in Simulator.
    /// Physical devices are never reported, since a cable that is pulled and plugged back is
    /// not a device that is gone.
    @ObservationIgnored var onDevicesVanished: (@MainActor @Sendable (Set<DeviceID>) -> Void)?
    /// A confirmation under way: its task, and the devices it still takes for missing.
    private struct VanishedCheck {
        var task: Task<Void, Never>
        var ids: Set<DeviceID>
    }
    @ObservationIgnored private var vanishedChecks: [UInt: VanishedCheck] = [:]
    /// Keep the original backend and identity until the device returns or its removal is
    /// confirmed. An unavailable confirmation is retried on the next inventory update.
    @ObservationIgnored private var missingDevices: [DeviceID: DeviceDescriptor] = [:]
    @ObservationIgnored private var vanishedCheckCount: UInt = 0

    /// A list can come up short while one backend is slow or fails, and the registry merges
    /// what each backend last said. So a device counts as gone only if every list since the short
    /// one lacked it too, and so does a listing that starts after that list, which cannot be the
    /// one it came from. A list that shows the device again (`apply`) takes it out of the checks
    /// still waiting, so a draft opened after it came back is safe too.
    private func confirmVanished(_ missing: [DeviceDescriptor]) {
        guard onDevicesVanished != nil else { return }
        let registry = registry
        vanishedCheckCount += 1
        let key = vanishedCheckCount
        vanishedChecks[key] = VanishedCheck(
            task: Task { [weak self] in
                let confirmed = await registry.confirmedMissing(missing)
                guard let self, let check = self.vanishedChecks.removeValue(forKey: key) else { return }
                let gone = check.ids.intersection(confirmed)
                for id in gone { self.missingDevices[id] = nil }
                if !gone.isEmpty { self.onDevicesVanished?(gone) }
            },
            ids: Set(missing.map(\.id))
        )
    }

    /// A replacement can be visible before a single short list arrives. A reused
    /// name must not carry the old device's frozen screens or element references.
    private func forgetListedVanished(_ listed: [DeviceDescriptor]) {
        var replaced: Set<DeviceID> = []
        for device in listed {
            guard let old = missingDevices.removeValue(forKey: device.id) else { continue }
            if old.kind != device.kind || old.backendID != device.backendID {
                replaced.insert(device.id)
            } else if let current = device.emulatorGeneration {
                // A formerly unidentified guest cannot prove it was this one.
                if old.emulatorGeneration != current { replaced.insert(device.id) }
            } else if old.emulatorGeneration != nil {
                missingDevices[device.id] = old
            }
        }
        if !replaced.isEmpty { onDevicesVanished?(replaced) }
        guard !vanishedChecks.isEmpty else { return }
        let listedIDs = Set(listed.map(\.id))
        for key in vanishedChecks.keys { vanishedChecks[key]?.ids.subtract(listedIDs) }
    }

    /// How many listings that confirm a device is gone are still under way. For tests.
    var openVanishedChecks: Int { vanishedChecks.count }

    /// Waits for the listings that confirm whether a device is gone. For tests.
    func finishVanishedChecks() async {
        for check in vanishedChecks.values.map(\.task) { await check.value }
    }

    func delete(_ id: DeviceID) {
        setSlimChoice(nil, for: id)
        perform(on: id, failure: "Could not delete the device") { [onDeviceDeleted] registry in
            try await registry.deleteDevice(id)
            await onDeviceDeleted?(id)
        }
    }

    /// Whether the context menu offers Show in Finder: for Android emulators, whose AVD folder
    /// holds their disk images, snapshots and settings.
    func offersShowInFinder(_ device: DeviceDescriptor) -> Bool {
        device.kind == .emulator && canManage(device)
    }

    /// Shows the device's folder in Finder (`revealInFinder`), or says why there is none.
    func showInFinder(_ id: DeviceID) {
        let registry = registry
        let name = device(id)?.name ?? id.rawValue
        Task {
            if let folder = await registry.deviceFolder(id) {
                revealInFinder(folder)
            } else {
                errorMessage = "Could not show \(name) in Finder: Tether does not know where its files are."
            }
        }
    }

    /// Opens a Finder window with the folder selected. Tests replace it.
    @ObservationIgnored var revealInFinder: @MainActor (URL) -> Void = { NSWorkspace.shared.activateFileViewerSelecting([$0]) }

    /// Makes this Mac stop trusting a real iPhone or iPad. The caller closes the device's mirror
    /// first (`AppModel.unpairDevice`); the registry closes its session before the call. Throws
    /// the reason when the device cannot be unpaired, or when devicectl fails.
    func unpairDevice(_ id: DeviceID) async throws {
        guard let device = device(id) else { throw DeviceError.deviceNotFound(id.rawValue) }
        if let refusal = device.unpairRefusal { throw DeviceError.operationFailed(refusal) }
        guard !transitioning.contains(id) else {
            throw DeviceError.operationFailed("\(device.name) is busy; try again in a moment.")
        }
        transitioning.insert(id)
        defer { transitioning.remove(id) }
        try await registry.unpairDevice(id)
        // The registry listed the devices again after unpairing.
        apply(await registry.devices())
    }

    /// Asks a real iPhone or iPad to trust this Mac, which waits for the person to tap Trust.
    func pair(_ id: DeviceID) {
        guard let device = device(id), device.canBePaired else { return }
        guard !transitioning.contains(id) else { return }
        transitioning.insert(id)
        Task {
            defer { transitioning.remove(id) }
            do {
                try await registry.pairDevice(id)
                apply(await registry.devices())
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }

    private func perform(
        on id: DeviceID,
        failure: String,
        _ operation: @escaping @Sendable (DeviceRegistry) async throws -> Void
    ) {
        guard !transitioning.contains(id) else { return }
        transitioning.insert(id)
        let registry = registry
        Task {
            do {
                try await operation(registry)
            } catch {
                errorMessage = "\(failure): \(error.localizedDescription)"
            }
            transitioning.remove(id)
        }
    }
}

/// Which of the emulator sheets the sidebar shows, and for which emulator.
struct EmulatorSheetRequest: Equatable, Identifiable {
    enum Sheet: String {
        case edit, duplicate
        /// The demo's picture of the device's context menu, for snapshots (`-DemoEmulatorSheet`).
        case menu
    }

    var sheet: Sheet
    var device: DeviceID

    var id: String { "\(sheet.rawValue) \(device.rawValue)" }
}

extension DeviceDescriptor {
    /// A simulator whose runtime Tether can start slim (`SimulatorSlimBoot`); others start full
    /// whatever is asked.
    var canStartSlim: Bool {
        kind == .simulator && SimulatorSlimBoot.supports(platform: platform.rawValue, runtimeVersion: osVersion)
    }
}
