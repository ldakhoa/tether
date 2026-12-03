import AppTrackingTransparency
import AVFoundation
import Contacts
import CoreBluetooth
import CoreLocation
import EventKit
import LocalAuthentication
import MediaPlayer
import Network
import Photos
import Speech
import SwiftUI
import UserNotifications

/// One button per prompt, with a label beside it that shows the permission's state as
/// "<name>: <state>" (accessibility identifier `status-<name>`). The buttons have the identifiers
/// `request-<name>`. Launching with `-request <name>` presses that button once the app is up.
@main
struct PromptsFixtureApp: App {
    @State private var model = FixtureModel()

    var body: some Scene {
        WindowGroup {
            ContentView(model: model)
                .onOpenURL { model.openedURL = $0.absoluteString }
        }
    }
}

enum Permission: String, CaseIterable, Identifiable {
    case location, notifications, camera, microphone, photos, photosAdd, contacts, calendars, reminders
    case tracking, localNetwork, bluetooth, speech, mediaLibrary, faceID
    var id: String { rawValue }
}

@MainActor
@Observable
final class FixtureModel {
    var states: [Permission: String] = [:]
    var appAlertResult = "none"
    var openedURL = "none"
    var showTwoButtonAlert = false
    var showThreeButtonAlert = false
    var showActionSheet = false

    private let locationManager = CLLocationManager()
    private var bluetooth: CBCentralManager?
    private var browser: NWBrowser?
    private var localNetworkState = "notRequested"
    private var faceIDResult = "notRequested"

    init() {
        refresh()
        Task { @MainActor [weak self] in
            while let self {
                try? await Task.sleep(for: .milliseconds(500))
                self.refresh()
            }
        }
    }

    func refresh() {
        states[.location] = Self.name(locationManager.authorizationStatus)
        states[.camera] = Self.name(AVCaptureDevice.authorizationStatus(for: .video))
        states[.microphone] = Self.name(AVAudioApplication.shared.recordPermission)
        states[.photos] = Self.name(PHPhotoLibrary.authorizationStatus(for: .readWrite))
        states[.photosAdd] = Self.name(PHPhotoLibrary.authorizationStatus(for: .addOnly))
        states[.contacts] = Self.name(CNContactStore.authorizationStatus(for: .contacts))
        states[.calendars] = Self.name(EKEventStore.authorizationStatus(for: .event))
        states[.reminders] = Self.name(EKEventStore.authorizationStatus(for: .reminder))
        states[.tracking] = Self.name(ATTrackingManager.trackingAuthorizationStatus)
        states[.localNetwork] = localNetworkState
        states[.bluetooth] = Self.name(CBManager.authorization)
        states[.speech] = Self.name(SFSpeechRecognizer.authorizationStatus())
        states[.mediaLibrary] = Self.name(MPMediaLibrary.authorizationStatus())
        states[.faceID] = faceIDResult
        Task { @MainActor in
            let settings = await UNUserNotificationCenter.current().notificationSettings()
            states[.notifications] = Self.name(settings.authorizationStatus)
        }
    }

    func request(_ permission: Permission) {
        switch permission {
        case .location:
            locationManager.requestWhenInUseAuthorization()
        case .notifications:
            Task { _ = try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge]); refresh() }
        case .camera:
            Task { _ = await AVCaptureDevice.requestAccess(for: .video); refresh() }
        case .microphone:
            Task { _ = await AVAudioApplication.requestRecordPermission(); refresh() }
        case .photos:
            Task { _ = await PHPhotoLibrary.requestAuthorization(for: .readWrite); refresh() }
        case .photosAdd:
            Task { _ = await PHPhotoLibrary.requestAuthorization(for: .addOnly); refresh() }
        case .contacts:
            Task { _ = try? await CNContactStore().requestAccess(for: .contacts); refresh() }
        case .calendars:
            Task { _ = try? await EKEventStore().requestFullAccessToEvents(); refresh() }
        case .reminders:
            Task { _ = try? await EKEventStore().requestFullAccessToReminders(); refresh() }
        case .tracking:
            Task { _ = await ATTrackingManager.requestTrackingAuthorization(); refresh() }
        case .localNetwork:
            startBrowsing()
        case .bluetooth:
            bluetooth = CBCentralManager(delegate: nil, queue: nil)
        case .speech:
            Task {
                _ = await withCheckedContinuation { continuation in
                    SFSpeechRecognizer.requestAuthorization { @Sendable status in continuation.resume(returning: status) }
                }
                refresh()
            }
        case .mediaLibrary:
            Task {
                _ = await withCheckedContinuation { continuation in
                    MPMediaLibrary.requestAuthorization { @Sendable status in continuation.resume(returning: status) }
                }
                refresh()
            }
        case .faceID:
            authenticate()
        }
    }

    private func startBrowsing() {
        browser?.cancel()
        let browser = NWBrowser(for: .bonjour(type: "_tetherfixture._tcp", domain: nil), using: .tcp)
        browser.stateUpdateHandler = { [weak self] state in
            let text: String
            switch state {
            case .ready: text = "ready"
            case .failed(let error): text = "failed \(error)"
            case .waiting(let error): text = "waiting \(error)"
            case .cancelled: text = "cancelled"
            case .setup: text = "setup"
            @unknown default: text = "unknown"
            }
            Task { @MainActor in self?.localNetworkState = text }
        }
        browser.start(queue: .main)
        self.browser = browser
        localNetworkState = "browsing"
    }

    private func authenticate() {
        let context = LAContext()
        var error: NSError?
        guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error) else {
            faceIDResult = "unavailable \(error?.code ?? 0)"
            return
        }
        faceIDResult = "asking"
        Task {
            do {
                let ok = try await context.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, localizedReason: "Unlock the fixture")
                faceIDResult = ok ? "succeeded" : "failed"
            } catch {
                faceIDResult = "error \((error as NSError).code)"
            }
        }
    }

    static func name(_ status: CLAuthorizationStatus) -> String {
        switch status {
        case .notDetermined: "notDetermined"
        case .restricted: "restricted"
        case .denied: "denied"
        case .authorizedAlways: "always"
        case .authorizedWhenInUse: "whenInUse"
        @unknown default: "unknown"
        }
    }

    static func name(_ status: AVAuthorizationStatus) -> String {
        switch status {
        case .notDetermined: "notDetermined"
        case .restricted: "restricted"
        case .denied: "denied"
        case .authorized: "authorized"
        @unknown default: "unknown"
        }
    }

    static func name(_ status: AVAudioApplication.recordPermission) -> String {
        switch status {
        case .undetermined: "notDetermined"
        case .denied: "denied"
        case .granted: "authorized"
        @unknown default: "unknown"
        }
    }

    static func name(_ status: PHAuthorizationStatus) -> String {
        switch status {
        case .notDetermined: "notDetermined"
        case .restricted: "restricted"
        case .denied: "denied"
        case .authorized: "authorized"
        case .limited: "limited"
        @unknown default: "unknown"
        }
    }

    static func name(_ status: CNAuthorizationStatus) -> String {
        switch status {
        case .notDetermined: "notDetermined"
        case .restricted: "restricted"
        case .denied: "denied"
        case .authorized: "authorized"
        case .limited: "limited"
        @unknown default: "unknown"
        }
    }

    static func name(_ status: EKAuthorizationStatus) -> String {
        switch status {
        case .notDetermined: "notDetermined"
        case .restricted: "restricted"
        case .denied: "denied"
        case .fullAccess: "authorized"
        case .writeOnly: "writeOnly"
        @unknown default: "unknown"
        }
    }

    static func name(_ status: ATTrackingManager.AuthorizationStatus) -> String {
        switch status {
        case .notDetermined: "notDetermined"
        case .restricted: "restricted"
        case .denied: "denied"
        case .authorized: "authorized"
        @unknown default: "unknown"
        }
    }

    static func name(_ status: CBManagerAuthorization) -> String {
        switch status {
        case .notDetermined: "notDetermined"
        case .restricted: "restricted"
        case .denied: "denied"
        case .allowedAlways: "authorized"
        @unknown default: "unknown"
        }
    }

    static func name(_ status: SFSpeechRecognizerAuthorizationStatus) -> String {
        switch status {
        case .notDetermined: "notDetermined"
        case .restricted: "restricted"
        case .denied: "denied"
        case .authorized: "authorized"
        @unknown default: "unknown"
        }
    }

    static func name(_ status: MPMediaLibraryAuthorizationStatus) -> String {
        switch status {
        case .notDetermined: "notDetermined"
        case .restricted: "restricted"
        case .denied: "denied"
        case .authorized: "authorized"
        @unknown default: "unknown"
        }
    }

    static func name(_ status: UNAuthorizationStatus) -> String {
        switch status {
        case .notDetermined: "notDetermined"
        case .denied: "denied"
        case .authorized: "authorized"
        case .provisional: "provisional"
        case .ephemeral: "ephemeral"
        @unknown default: "unknown"
        }
    }
}

struct ContentView: View {
    @Bindable var model: FixtureModel
    @State private var pressedFromLaunch = false

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text("Prompts Fixture").font(.headline).padding(.bottom, 4)
            ForEach(Permission.allCases) { permission in
                HStack {
                    Button(permission.rawValue) { model.request(permission) }
                        .accessibilityIdentifier("request-\(permission.rawValue)")
                        .frame(width: 130, alignment: .leading)
                    Text("\(permission.rawValue): \(model.states[permission] ?? "?")")
                        .accessibilityIdentifier("status-\(permission.rawValue)")
                }
                .frame(height: 30)
            }
            HStack {
                Button("alert2") { model.showTwoButtonAlert = true }.accessibilityIdentifier("request-alert2")
                Button("alert3") { model.showThreeButtonAlert = true }.accessibilityIdentifier("request-alert3")
                Button("sheet") { model.showActionSheet = true }.accessibilityIdentifier("request-sheet")
            }
            .frame(height: 30)
            Text("appAlert: \(model.appAlertResult)").accessibilityIdentifier("status-appAlert")
            Text("openedURL: \(model.openedURL)").accessibilityIdentifier("status-openedURL")
        }
        .font(.footnote)
        .padding(.horizontal)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .alert("Delete Draft?", isPresented: $model.showTwoButtonAlert) {
            Button("Delete", role: .destructive) { model.appAlertResult = "Delete" }
            Button("Cancel", role: .cancel) { model.appAlertResult = "Cancel" }
        } message: {
            Text("This draft will be removed from this device.")
        }
        .alert("Save Changes?", isPresented: $model.showThreeButtonAlert) {
            Button("Save") { model.appAlertResult = "Save" }
            Button("Don't Save", role: .destructive) { model.appAlertResult = "Don't Save" }
            Button("Cancel", role: .cancel) { model.appAlertResult = "Cancel" }
        } message: {
            Text("Your changes will be lost if you don't save them.")
        }
        .confirmationDialog("Share Photo", isPresented: $model.showActionSheet, titleVisibility: .visible) {
            Button("Copy Link") { model.appAlertResult = "Copy Link" }
            Button("Email") { model.appAlertResult = "Email" }
            Button("Cancel", role: .cancel) { model.appAlertResult = "Cancel" }
        }
        .task {
            guard !pressedFromLaunch else { return }
            pressedFromLaunch = true
            let arguments = ProcessInfo.processInfo.arguments
            if let index = arguments.firstIndex(of: "-request"), index + 1 < arguments.count,
               let permission = Permission(rawValue: arguments[index + 1]) {
                try? await Task.sleep(for: .seconds(1))
                model.request(permission)
            }
        }
    }
}
