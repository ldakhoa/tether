import SwiftUI
import TetherTheme

/// A stand-in for Tether's main window, drawn only with theme tokens and stock controls: device
/// sidebar, canvas with a device, and an inspector form.
struct MockWindow: View {
    @State private var selection: String? = "iphone"
    @State private var showsInspector = true

    var body: some View {
        NavigationSplitView {
            MockSidebar(selection: $selection)
                .navigationSplitViewColumnWidth(min: 200, ideal: 220, max: 300)
        } detail: {
            MockCanvas()
                .navigationTitle("iPhone 17 Pro")
                .navigationSubtitle("iOS 26.2 · Simulator")
        }
        .inspector(isPresented: $showsInspector) {
            MockInspector()
                .inspectorColumnWidth(min: 260, ideal: 280, max: 360)
        }
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button("Inspector", systemImage: "sidebar.right") { showsInspector.toggle() }
            }
        }
    }
}

private struct MockSidebar: View {
    @Binding var selection: String?

    var body: some View {
        List(selection: $selection) {
            Section("Simulators") {
                device("iphone", "iPhone 17 Pro", "iOS 26.2", "iphone", state: .success)
                device("ipad", "iPad Air 13-inch", "iPadOS 26.2", "ipad", state: nil)
                device("se", "iPhone SE", "iOS 18.6", "iphone", state: .warning)
            }
            Section("Connected") {
                device("usb", "Test iPhone", "iOS 26.1 · USB", "iphone", state: .success)
                device("wifi", "Spare iPad", "Not Connected", "ipad", state: .error)
            }
        }
        .listStyle(.sidebar)
        .themedSidebar()
    }

    private func device(_ id: String, _ name: String, _ detail: String, _ symbol: String, state: ThemeToken?) -> some View {
        HStack(spacing: 8) {
            Image(systemName: symbol)
                .foregroundStyle(.theme.accent)
                .frame(width: 18)
            VStack(alignment: .leading, spacing: 1) {
                Text(name).foregroundStyle(.theme.primaryText)
                Text(detail).font(.caption).foregroundStyle(.theme.secondaryText)
            }
            Spacer(minLength: 0)
            if let state {
                Circle().fill(.theme(state)).frame(width: 7, height: 7)
            }
        }
        .tag(id)
    }
}

private struct MockCanvas: View {
    var body: some View {
        ZStack(alignment: .bottom) {
            Rectangle().fill(.theme.canvasBackground).ignoresSafeArea()
            DeviceSilhouette(screen: Color(white: 0.96), accent: .blue)
                .padding(.vertical, 56)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            HStack(spacing: 14) {
                Image(systemName: "house")
                Image(systemName: "camera")
                Image(systemName: "rotate.right")
                Image(systemName: "record.circle").foregroundStyle(.theme.error)
            }
            .font(.title3)
            .foregroundStyle(.theme.primaryText)
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            .glassEffect(.regular, in: .capsule)
            .padding(.bottom, 16)
        }
    }
}

private struct MockInspector: View {
    @State private var darkMode = true
    @State private var reduceMotion = false
    @State private var volume = 0.6
    @State private var location = "Cupertino"
    @State private var bundleID = "com.example.Notes"

    var body: some View {
        Form {
            Section("Device") {
                Toggle("Dark Appearance", isOn: $darkMode)
                Toggle("Reduce Motion", isOn: $reduceMotion)
                Slider(value: $volume) { Text("Volume") }
                Picker("Location", selection: $location) {
                    Text("Cupertino").tag("Cupertino")
                    Text("London").tag("London")
                }
            }
            Section("App") {
                TextField("Bundle ID", text: $bundleID)
                LabeledContent("Version") {
                    Text("1.2 (42)").foregroundStyle(.theme.secondaryText)
                }
                HStack {
                    Button("Launch") {}
                    Button("Install App…") {}
                        .buttonStyle(.themeProminent)
                }
            }
            Section("Status") {
                Label("Build succeeded", systemImage: "checkmark.circle.fill").foregroundStyle(.theme.success)
                Label("2 warnings", systemImage: "exclamationmark.triangle.fill").foregroundStyle(.theme.warning)
                Label("Install failed", systemImage: "xmark.octagon.fill").foregroundStyle(.theme.error)
                Text("Logs stream while the app runs.")
                    .font(.callout)
                    .foregroundStyle(.theme.secondaryText)
                Link("Open Documentation", destination: URL(string: "https://example.com")!)
                    .foregroundStyle(.theme.accentText)
            }
        }
        .formStyle(.grouped)
        .themedBackground(.windowBackground)
    }
}
