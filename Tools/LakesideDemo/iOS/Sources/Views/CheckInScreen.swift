@preconcurrency import AVFoundation
import SwiftUI

/// Check in: the camera fills the picture's place, and the sheet says what to do until the QR
/// code of the confirmation (`LK-2048`, `Assets/checkin-code.png`) comes into view.
struct CheckInScreen: View {
    let model: DemoModel
    @State private var scanner = CheckInScanner()
    @Environment(\.colorScheme) private var scheme
    @Environment(\.language) private var language

    var body: some View {
        let palette = Palette(scheme)
        HeroScreen(showsBack: true, onBack: model.goBack) { bottomInset in
            CameraHero(scanner: scanner, bottomInset: bottomInset)
        } sheet: {
            VStack(alignment: .leading, spacing: 10) {
                SheetTitle(text: language("Check in"), identifier: "check_in_title")
                if scanner.state == .checkedIn {
                    Label(language("Checked in"), systemImage: "checkmark.circle.fill")
                        .font(.body.weight(.semibold))
                        .foregroundStyle(palette.successInk)
                        .accessibilityIdentifier("check_in_status")
                        .transition(.opacity)
                } else {
                    Text(language("Point the camera at the code on your confirmation."))
                        .font(.body)
                        .foregroundStyle(palette.caption)
                        .accessibilityIdentifier("check_in_hint")
                        .transition(.opacity)
                }
            }
            .animation(.smooth(duration: 0.3), value: scanner.state)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .task { await scanner.start() }
        .onDisappear { scanner.stop() }
    }
}

/// The live preview with a viewfinder, or why there is none.
struct CameraHero: View {
    let scanner: CheckInScanner
    var bottomInset: CGFloat
    @Environment(\.language) private var language

    var body: some View {
        ZStack {
            Color(hex: 0x0c0d10)
            switch scanner.state {
            case .scanning, .checkedIn:
                CameraPreview(session: scanner.camera.session)
            case .asking:
                EmptyView()
            case .denied:
                CameraMessage(systemImage: "video.slash.fill", text: language("Camera access is off"))
            case .noCamera:
                CameraMessage(systemImage: "video.slash.fill", text: language("This device has no camera"))
            }
            if scanner.state == .scanning || scanner.state == .checkedIn {
                Viewfinder(isDone: scanner.state == .checkedIn)
                    .padding(.bottom, bottomInset)
            }
        }
        .overlay(alignment: .top) {
            // Keeps Back and the status bar readable over a bright picture.
            LinearGradient(colors: [Color.black.opacity(0.45), .clear], startPoint: .top, endPoint: .bottom)
                .frame(height: 140)
                .allowsHitTesting(false)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilityLabel)
        .accessibilityIdentifier("check_in_camera")
    }

    private var accessibilityLabel: String {
        switch scanner.state {
        case .asking: language("Camera")
        case .scanning: language("Camera preview")
        case .checkedIn: language("Camera preview, code read")
        case .denied: language("Camera access is off")
        case .noCamera: language("This device has no camera")
        }
    }
}

struct CameraMessage: View {
    let systemImage: String
    let text: String

    var body: some View {
        VStack(spacing: 10) {
            Image(systemName: systemImage).font(.system(size: 34, weight: .medium))
            Text(text).font(.subheadline.weight(.medium))
        }
        .foregroundStyle(.white.opacity(0.75))
    }
}

/// Four corners framing where the code goes; they turn green once it is read.
struct Viewfinder: View {
    var isDone: Bool

    var body: some View {
        ViewfinderCorners()
            .stroke(isDone ? Color(hex: 0x4fd99a) : .white, style: StrokeStyle(lineWidth: 5, lineCap: .round, lineJoin: .round))
            .frame(width: 230, height: 230)
            .shadow(color: .black.opacity(0.25), radius: 6)
            .overlay {
                if isDone {
                    Image(systemName: "checkmark.circle.fill")
                        .font(.system(size: 64, weight: .semibold))
                        .symbolRenderingMode(.palette)
                        .foregroundStyle(.white, Color(hex: 0x029256))
                        .transition(.scale.combined(with: .opacity))
                }
            }
            .animation(.snappy, value: isDone)
    }
}

struct ViewfinderCorners: Shape {
    func path(in rect: CGRect) -> Path {
        let length = min(rect.width, rect.height) * 0.22
        let radius: CGFloat = 18
        var path = Path()
        for corner in 0..<4 {
            let x = corner % 2 == 0 ? rect.minX : rect.maxX
            let y = corner < 2 ? rect.minY : rect.maxY
            let dx: CGFloat = corner % 2 == 0 ? 1 : -1
            let dy: CGFloat = corner < 2 ? 1 : -1
            path.move(to: CGPoint(x: x, y: y + dy * length))
            path.addLine(to: CGPoint(x: x, y: y + dy * radius))
            path.addQuadCurve(to: CGPoint(x: x + dx * radius, y: y), control: CGPoint(x: x, y: y))
            path.addLine(to: CGPoint(x: x + dx * length, y: y))
        }
        return path
    }
}

/// The capture session's own preview layer.
struct CameraPreview: UIViewRepresentable {
    let session: AVCaptureSession

    func makeUIView(context: Context) -> PreviewView {
        let view = PreviewView()
        view.previewLayer.session = session
        view.previewLayer.videoGravity = .resizeAspectFill
        return view
    }

    func updateUIView(_ view: PreviewView, context: Context) {}

    final class PreviewView: UIView {
        override static var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }

        var previewLayer: AVCaptureVideoPreviewLayer {
            // swiftlint:disable:next force_cast
            layer as! AVCaptureVideoPreviewLayer
        }
    }
}
