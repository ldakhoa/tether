import AppKit
import SwiftUI
import TetherCore
import TetherTheme

/// Shows the approval at the front of the queue in its own floating panel, so it appears even
/// when the main window is closed.
@MainActor
final class ApprovalPanelController: NSObject, NSWindowDelegate {
    private let center: ApprovalCenter
    private let deviceName: (DeviceID) -> String?
    private var panel: NSPanel?

    init(center: ApprovalCenter, deviceName: @escaping (DeviceID) -> String?) {
        self.center = center
        self.deviceName = deviceName
    }

    func present(_ request: ApprovalRequest?) {
        guard request != nil else {
            panel?.orderOut(nil)
            return
        }
        let panel = panel ?? makePanel()
        self.panel = panel
        // Size from the content once per request; letting the hosting view drive the window
        // size feeds back through the titlebar's safe area and loops Auto Layout.
        if let view = panel.contentView {
            view.layoutSubtreeIfNeeded()
            panel.setContentSize(view.fittingSize)
        }
        if !panel.isVisible { panel.center() }
        // Above other apps' windows without activating Tether or taking the keyboard from what
        // the person is doing; a click on the panel answers it without activating the app.
        panel.orderFrontRegardless()
    }

    private func makePanel() -> NSPanel {
        let view = ApprovalView(center: center, deviceName: deviceName)
        let root = AppDelegate.themes.map { AnyView(view.tetherTheme($0, tintsControls: false)) } ?? AnyView(view)
        let hosting = NSHostingController(rootView: root)
        hosting.sizingOptions = []
        // Non-activating from the start: the style cannot be added reliably after creation.
        let panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 460, height: 160),
            styleMask: [.titled, .closable, .nonactivatingPanel],
            backing: .buffered,
            defer: true
        )
        panel.contentViewController = hosting
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        panel.titleVisibility = .hidden
        panel.titlebarAppearsTransparent = true
        panel.isMovableByWindowBackground = true
        panel.level = .floating
        panel.hidesOnDeactivate = false
        panel.isReleasedWhenClosed = false
        panel.title = "Agent Request"
        panel.delegate = self
        return panel
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        // Closing the prompt is an answer too.
        center.resolveCurrent(with: .deny)
        return center.current == nil
    }
}

struct ApprovalView: View {
    let center: ApprovalCenter
    let deviceName: (DeviceID) -> String?

    var body: some View {
        if let request = center.current {
            VStack(alignment: .leading, spacing: 14) {
                HStack(alignment: .top, spacing: 12) {
                    Image(systemName: "hand.raised.fill")
                        .font(.system(size: 26))
                        .foregroundStyle(.theme.accent)
                        .frame(width: 34)
                    VStack(alignment: .leading, spacing: 6) {
                        Text(request.title)
                            .font(.headline)
                            .fixedSize(horizontal: false, vertical: true)
                        if let detail = request.detail {
                            Text(detail)
                                .foregroundStyle(.theme.secondaryText)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        requester(request)
                            .font(.caption)
                            .foregroundStyle(.theme.secondaryText)
                            .padding(.top, 2)
                    }
                }
                HStack {
                    if center.pendingCount > 1 {
                        Text("\(center.pendingCount - 1) more waiting")
                            .font(.caption)
                            .foregroundStyle(.theme.secondaryText)
                    } else if request.erasesData {
                        Text("Asked every time")
                            .font(.caption)
                            .foregroundStyle(.theme.secondaryText)
                            .help("Tether always asks before an agent erases data. Allowing it once does not allow the next time.")
                    }
                    Spacer()
                    Button("Deny", role: .cancel) { center.resolveCurrent(with: .deny) }
                        .keyboardShortcut(.cancelAction)
                    // Data-erasing actions are asked every time, so there is nothing to remember.
                    if !request.erasesData {
                        Menu("Allow") {
                            Button("For This Session") { center.resolveCurrent(with: .allowForSession) }
                            if center.policy.canAlwaysAllow(request) {
                                Button("Always for \(request.client.name)") { center.resolveCurrent(with: .allowAlways) }
                            }
                        }
                        .menuStyle(.button)
                        .fixedSize()
                    }
                    Button("Allow Once") { center.resolveCurrent(with: .allowOnce) }
                        .buttonStyle(.themeProminent)
                }
                .controlSize(.large)
            }
            .padding([.horizontal, .bottom], 20)
            .padding(.top, 4)
            .frame(width: 460)
            .id(request.id)
        } else {
            Color.clear.frame(width: 460, height: 1)
        }
    }

    private func requester(_ request: ApprovalRequest) -> Text {
        var parts = ["\(request.client.name) · \(request.tool)"]
        if let id = request.deviceID {
            parts.append(deviceName(id) ?? id.rawValue)
        }
        return Text(parts.joined(separator: " · "))
    }
}
