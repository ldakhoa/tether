import AVFoundation
import SwiftUI
import UIKit
import VisionKit

/// Whether the camera can scan a code now, and if not, why.
enum QRScanAvailability: Equatable {
    case ready
    case needsPermission
    case denied
    case restricted
    /// This device has no camera that can read codes.
    case unsupported
    /// The camera exists but cannot be used now (in use elsewhere, or limited by Screen Time).
    case unavailable

    @MainActor
    static var current: QRScanAvailability {
        guard DataScannerViewController.isSupported else { return .unsupported }
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .notDetermined: return .needsPermission
        case .denied: return .denied
        case .restricted: return .restricted
        default: return DataScannerViewController.isAvailable ? .ready : .unavailable
        }
    }

    /// Asks for the camera when the person presses Scan, and not before.
    @MainActor
    static func askIfNeeded() async {
        if current == .needsPermission { _ = await AVCaptureDevice.requestAccess(for: .video) }
    }

    var title: String {
        switch self {
        case .ready, .needsPermission: "Camera Not Allowed"
        case .denied: "Camera Not Allowed"
        case .restricted: "Camera Restricted"
        case .unsupported: "Can’t Scan Codes"
        case .unavailable: "Camera Unavailable"
        }
    }

    @MainActor
    var reason: String {
        let device = UIDevice.current.model
        return switch self {
        case .ready, .needsPermission, .denied:
            "Tether is not allowed to use the camera. Allow it in the \(device)’s Settings, under Privacy & Security › Camera, or choose the Mac under Macs Nearby and type the code it shows."
        case .restricted:
            "The camera is restricted on this \(device), for example by Screen Time. Choose the Mac under Macs Nearby and type the code it shows instead."
        case .unsupported:
            "This \(device) has no camera that can read codes. Choose the Mac under Macs Nearby and type the code it shows instead."
        case .unavailable:
            "The camera can’t be used right now. Close other apps that use it and try again, or type the code instead."
        }
    }
}

/// Scans the Mac's pairing QR code with the camera, in a sheet with Cancel.
struct QRScannerSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    let onScan: (URL) -> Void
    @State private var availability = QRScanAvailability.current
    @State private var wrongCode = false

    var body: some View {
        NavigationStack {
            Group {
                if availability == .ready {
                    QRScannerView(onScan: onScan, onWrongCode: { wrongCode = true })
                        .ignoresSafeArea(edges: .bottom)
                        .overlay(alignment: .bottom) { instruction }
                } else {
                    ContentUnavailableView {
                        Label(availability.title, systemImage: "camera")
                    } description: {
                        Text(availability.reason)
                    } actions: {
                        if availability == .denied {
                            Button("Open Settings") {
                                if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
                            }
                            .buttonStyle(.glassProminent)
                        }
                    }
                    .accessibilityIdentifier("scannerUnavailable")
                }
            }
            .navigationTitle("Scan the Code on Your Mac")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
            }
            .onReceive(NotificationCenter.default.publisher(for: UIApplication.didBecomeActiveNotification)) { _ in
                // Coming back from Settings with the camera allowed.
                availability = QRScanAvailability.current
            }
        }
        .sensoryFeedback(.warning, trigger: wrongCode) { _, new in new }
    }

    private var instruction: some View {
        Group {
            if wrongCode {
                ProblemLine(text: "That code is not from Tether. Scan the code Tether shows on the Mac, in Settings › Remote.")
            } else {
                Text("Point the camera at the QR code in Tether › Settings › Remote on your Mac.")
            }
        }
        .font(.callout)
        .multilineTextAlignment(.leading)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding()
        .background(.regularMaterial, in: .rect(cornerRadius: 16))
        .padding()
        .accessibilityAddTraits(.updatesFrequently)
    }
}

struct QRScannerView: UIViewControllerRepresentable {
    let onScan: (URL) -> Void
    let onWrongCode: () -> Void

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(
            recognizedDataTypes: [.barcode(symbologies: [.qr])],
            qualityLevel: .balanced,
            isHighlightingEnabled: true
        )
        scanner.delegate = context.coordinator
        try? scanner.startScanning()
        return scanner
    }

    func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(onScan: onScan, onWrongCode: onWrongCode) }

    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        let onScan: (URL) -> Void
        let onWrongCode: () -> Void
        private var done = false

        init(onScan: @escaping (URL) -> Void, onWrongCode: @escaping () -> Void) {
            self.onScan = onScan
            self.onWrongCode = onWrongCode
        }

        func dataScanner(_ dataScanner: DataScannerViewController, didAdd addedItems: [RecognizedItem], allItems: [RecognizedItem]) {
            for item in addedItems {
                guard !done, case .barcode(let barcode) = item, let payload = barcode.payloadStringValue else { continue }
                // Closes on the first good code; says so when a code is someone else's.
                guard let url = URL(string: payload), PairingRequest(url: url) != nil else {
                    onWrongCode()
                    continue
                }
                done = true
                dataScanner.stopScanning()
                onScan(url)
            }
        }
    }
}
