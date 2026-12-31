import CoreImage
import CoreImage.CIFilterBuiltins
import SwiftUI
import TetherCore

/// The three steps that put a phone on the proxy and make it trust Tether's certificate, each
/// ticked off as the proxy sees it work.
struct NetworkSetupGuide: View {
    let model: NetworkModel

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            if let message = model.errorMessage {
                ErrorBanner(message: message) { model.errorMessage = nil }
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text("Send \(model.session.device.name)’s traffic through this Mac and let it trust Tether’s certificate. Each step is ticked off when Tether sees it work.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    if model.status.certificateTrust == .rejected {
                        Label {
                            Text("The phone refused Tether’s certificate. Finish steps 2 and 3. Apps that pin their own certificates can’t be read even then.")
                                .fixedSize(horizontal: false, vertical: true)
                        } icon: {
                            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange)
                        }
                        .font(.callout)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(8)
                        .background(.orange.opacity(0.12), in: .rect(cornerRadius: 6))
                    }
                    ForEach(Array(model.setupSteps.enumerated()), id: \.element.id) { index, step in
                        SetupStepCard(
                            number: index + 1,
                            step: step,
                            status: model.status,
                            platform: model.session.device.platform
                        )
                    }
                    if !model.needsSetup || !model.requests.isEmpty {
                        Button("Show Requests") { model.hideSetupGuide() }
                            .frame(maxWidth: .infinity)
                    }
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 10)
            }
        }
    }

    private var header: some View {
        HStack(spacing: 6) {
            Text("Phone Setup")
                .font(.headline)
            Spacer()
            Group {
                Button("Requests", systemImage: "list.bullet") { model.hideSetupGuide() }
                    .help("Show the requests")
                CaptureButton(model: model)
            }
            .labelStyle(.iconOnly)
            .buttonStyle(.borderless)
        }
        .controlSize(.small)
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
    }
}

private struct SetupStepCard: View {
    let number: Int
    let step: NetworkModel.SetupStep
    let status: NetworkCaptureStatus
    let platform: DevicePlatform

    private var isAndroid: Bool { platform == .android }

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            marker
            VStack(alignment: .leading, spacing: 8) {
                Text(title)
                    .font(.callout.weight(.semibold))
                content
                    .font(.callout)
                    .fixedSize(horizontal: false, vertical: true)
                progress
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(10)
        .background(.fill.quaternary, in: .rect(cornerRadius: 12))
        .opacity(step.state == .pending ? 0.75 : 1)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Step \(number): \(title), \(stateDescription)")
    }

    private var title: String {
        switch step.kind {
        case .proxy: "Use This Mac as the Proxy"
        case .installCertificate: "Install the Certificate"
        case .trustCertificate: "Trust the Certificate"
        }
    }

    private var stateDescription: String {
        switch step.state {
        case .done: "done"
        case .current: "next"
        case .pending: "not done yet"
        case .warning: "refused"
        }
    }

    @ViewBuilder
    private var marker: some View {
        switch step.state {
        case .done:
            Image(systemName: "checkmark.circle.fill")
                .font(.title3)
                .foregroundStyle(.green)
        case .warning:
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.title3)
                .foregroundStyle(.orange)
        case .current, .pending:
            Text(String(number))
                .font(.callout.weight(.semibold).monospacedDigit())
                .foregroundStyle(step.state == .current ? Color.white : Color.secondary)
                .frame(width: 20, height: 20)
                .background(step.state == .current ? AnyShapeStyle(.tint) : AnyShapeStyle(.fill.tertiary), in: .circle)
        }
    }

    @ViewBuilder
    private var content: some View {
        switch step.kind {
        case .proxy:
            VStack(alignment: .leading, spacing: 6) {
                Text(isAndroid
                    ? "Put the device on the same Wi-Fi as this Mac. Then open Settings › Network & internet › Internet, tap the gear next to the network, tap the edit pencil › Advanced options › Proxy › Manual and enter:"
                    : "Put the phone on the same Wi-Fi as this Mac. Then open Settings › Wi-Fi, tap ⓘ next to the network, choose Configure Proxy › Manual and enter:")
                CopyableValue(label: isAndroid ? "Host" : "Server", value: status.proxyHost ?? "—")
                CopyableValue(label: "Port", value: status.proxyPort.map(String.init) ?? "—")
                if let credentials = status.proxyCredentials {
                    Text(isAndroid
                        ? "When an app asks for the proxy’s username and password, enter:"
                        : "Turn on Authentication below them and enter:")
                    CopyableValue(label: "Username", value: credentials.user)
                    CopyableValue(label: "Password", value: credentials.password)
                    Text("Without the password, other devices on the network can’t use the proxy. It is new each time capture starts.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
        case .installCertificate:
            VStack(alignment: .leading, spacing: 6) {
                Text(isAndroid
                    ? "In Chrome on the device, open this address to download the certificate:"
                    : "In Safari on the phone, open this address and allow the download:")
                if let url = status.certificateDownloadURL {
                    CopyableValue(label: nil, value: url.absoluteString)
                    QRCodeView(text: url.absoluteString)
                        .frame(maxWidth: .infinity)
                } else {
                    Text("The address appears once capture has started.")
                        .foregroundStyle(.secondary)
                }
                Text(isAndroid
                    ? "Then open Settings › Security & privacy › Encryption & credentials › Install a certificate › CA certificate and select the downloaded file."
                    : "Then install the profile in Settings › General › VPN & Device Management.")
            }
        case .trustCertificate:
            VStack(alignment: .leading, spacing: 6) {
                Text(isAndroid
                    ? "Once installed as a user CA, Chrome and debug apps configured to trust user certificates will use Tether’s certificate."
                    : "Open Settings › General › About › Certificate Trust Settings and turn on full trust for Tether’s certificate.")
                if step.state == .warning {
                    Text(isAndroid
                        ? "The device refused the certificate so far."
                        : "The phone refused the certificate so far.")
                        .font(.caption)
                        .foregroundStyle(.orange)
                }
            }
        }
    }

    @ViewBuilder
    private var progress: some View {
        switch step.state {
        case .done:
            Text(step.kind == .proxy ? "Traffic is arriving." : "HTTPS traffic is being read.")
                .font(.caption)
                .foregroundStyle(.green)
        case .current:
            HStack(spacing: 6) {
                ProgressView().controlSize(.mini)
                Text(step.kind == .proxy ? "Waiting for traffic…" : "Waiting for an HTTPS request…")
            }
            .font(.caption)
            .foregroundStyle(.secondary)
        case .pending, .warning:
            EmptyView()
        }
    }
}

/// "Server  192.168.1.20  [copy]": a value to type on the phone, with a copy button.
private struct CopyableValue: View {
    let label: String?
    let value: String

    var body: some View {
        HStack(spacing: 6) {
            if let label {
                Text(label)
                    .foregroundStyle(.secondary)
                    .frame(width: 60, alignment: .leading)
            }
            Text(value)
                .font(.callout.monospaced())
                .textSelection(.enabled)
                // A value to type stays on one line: wrapped, it would show a hyphen that is not in it.
                .lineLimit(label == nil ? 2 : 1)
                .minimumScaleFactor(label == nil ? 1 : 0.8)
                .truncationMode(.middle)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button("Copy \(label ?? "Address")", systemImage: "doc.on.doc") { Pasteboard.copy(value) }
                .labelStyle(.iconOnly)
                .buttonStyle(.borderless)
                .controlSize(.small)
                .help("Copy")
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 5)
        .background(.background.opacity(0.6), in: .rect(cornerRadius: 6))
    }
}

/// A QR code of `text`, black on white so a phone camera reads it in either appearance.
private struct QRCodeView: View {
    let image: CGImage?
    let text: String

    init(text: String) {
        self.text = text
        image = Self.makeImage(text)
    }

    var body: some View {
        if let image {
            Image(decorative: image, scale: 1)
                .interpolation(.none)
                .resizable()
                .frame(width: 120, height: 120)
                .padding(6)
                .background(.white, in: .rect(cornerRadius: 6))
                .accessibilityLabel("QR code for \(text)")
        }
    }

    private static func makeImage(_ text: String) -> CGImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage else { return nil }
        return CIContext().createCGImage(output, from: output.extent)
    }
}
