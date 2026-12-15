import AppKit
import SwiftUI
import TetherCore
import UniformTypeIdentifiers

/// The Apps tab: installed apps with launch, terminate, uninstall, app data download and install.
///
/// Give it a model you keep for the session (`init(model:)`), or let it make one (`init(session:)`);
/// with the second form, put `.id(session.device.id)` on the view so a new device gets a new model.
public struct AppsTab: View {
    @State private var model: AppsModel
    private let userDefaultsApp: String?

    /// `userDefaultsApp` is a bundle identifier whose User Defaults sheet opens as soon as the
    /// list has loaded. It is for launch arguments that start the app in a given state.
    public init(model: AppsModel, userDefaultsApp: String? = nil) {
        _model = State(initialValue: model)
        self.userDefaultsApp = userDefaultsApp
    }

    public init(session: any DeviceSession, userDefaultsApp: String? = nil) {
        self.init(model: AppsModel(session: session), userDefaultsApp: userDefaultsApp)
    }

    public var body: some View {
        if model.isSupported {
            AppsContent(model: model, userDefaultsApp: userDefaultsApp)
        } else {
            UnsupportedView(
                title: "Apps Unavailable",
                systemImage: "square.grid.2x2",
                message: "Tether can’t list or manage the apps on \(model.session.device.kindPhrase)."
            )
        }
    }
}

private struct AppsContent: View {
    @Bindable var model: AppsModel
    let userDefaultsApp: String?
    @State private var appToRemove: AppInfo?
    @State private var appToClear: AppInfo?
    @State private var appForNotifications: AppInfo?
    @State private var clearResult: String?
    @State private var appForDataDownload: AppInfo?
    @State private var downloadedData: URL?
    @State private var appForDataReplace: AppInfo?
    @State private var replacement: DataReplacement?
    @State private var isChoosingInstallFile = false
    @State private var isDropTargeted = false
    @State private var defaultsModel: UserDefaultsModel?

    /// A package chosen for an app, waiting for the person to confirm.
    private struct DataReplacement: Identifiable {
        let app: AppInfo
        let package: URL
        var id: String { app.bundleID }
    }

    private static let appleInstallTypes: [UTType] = [
        .applicationBundle,
        Files.type(forExtension: "ipa", conformingTo: .archive),
    ]

    private static let androidInstallTypes: [UTType] = [
        Files.type(forExtension: "apk", conformingTo: .archive),
    ]

    private var installTypes: [UTType] {
        model.isAndroid ? Self.androidInstallTypes : Self.appleInstallTypes
    }

    var body: some View {
        VStack(spacing: 0) {
            controls
            if let message = model.errorMessage {
                ErrorBanner(message: message) { model.errorMessage = nil }
            }
            if let clearResult {
                HStack {
                    CardNote(clearResult)
                    Button("Dismiss", systemImage: "xmark") { self.clearResult = nil }
                        .inspectorIconButtons()
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 4)
            }
            installStatus
            list
            Divider()
            bottomBar
        }
        .task {
            await model.refresh()
            if let id = userDefaultsApp, defaultsModel == nil,
                let app = model.apps.first(where: { $0.bundleID == id })
            {
                defaultsModel = model.userDefaultsModel(for: app)
            }
        }
        .sheet(item: $defaultsModel) { UserDefaultsSheet(model: $0) }
        .sheet(item: $appForNotifications) { app in
            SimulatorLibrarySheet(session: model.session, library: .notifications(app))
        }
        .confirmationDialog(
            "Clear the data of \(appToClear?.name ?? "App")?",
            isPresented: Binding(get: { appToClear != nil }, set: { if !$0 { appToClear = nil } }),
            presenting: appToClear
        ) { app in
            Button("Clear App Data", role: .destructive) {
                clearResult = nil
                Task { clearResult = await model.clearData(app) }
            }
        } message: { app in
            Text("\(app.name) (\(app.bundleID)) will stop and lose its local data on \(model.session.device.name). The app stays installed. This can’t be undone.")
        }
        .fileImporter(
            isPresented: $isChoosingInstallFile,
            allowedContentTypes: installTypes,
            allowsMultipleSelection: true
        ) { result in
            if case .success(let urls) = result { Task { await model.install(from: urls) } }
        }
        .fileImporter(
            isPresented: Binding(
                get: { appForDataDownload != nil },
                set: { if !$0 { appForDataDownload = nil } }
            ),
            allowedContentTypes: [.folder]
        ) { result in
            guard let app = appForDataDownload, case .success(let folder) = result else { return }
            Task {
                let accessing = folder.startAccessingSecurityScopedResource()
                defer { if accessing { folder.stopAccessingSecurityScopedResource() } }
                downloadedData = await model.downloadAppData(app, to: folder)
            }
        }
        .fileDialogMessage(appForDataDownload != nil ? "Choose where to save the app’s data." : "")
        .fileImporter(
            isPresented: Binding(
                get: { appForDataReplace != nil },
                set: { if !$0 { appForDataReplace = nil } }
            ),
            allowedContentTypes: [Files.type(forExtension: "xcappdata", conformingTo: .package), .package, .folder]
        ) { result in
            guard let app = appForDataReplace, case .success(let package) = result else { return }
            Task {
                // Let the chooser finish closing before the confirmation opens.
                await Task.yield()
                replacement = DataReplacement(app: app, package: package)
            }
        }
        .fileDialogDefaultDirectory(appForDataReplace.flatMap { model.replaceStartDirectory(for: $0) })
        .confirmationDialog(
            "Replace the data of \(replacement?.app.name ?? "App")?",
            isPresented: Binding(get: { replacement != nil }, set: { if !$0 { replacement = nil } }),
            presenting: replacement
        ) { replacement in
            Button("Replace", role: .destructive) {
                Task { await model.replaceAppData(replacement.app, with: replacement.package) }
            }
        } message: { _ in
            Text("Its current data on the device is deleted.")
        }
        .confirmationDialog(
            "Uninstall \(appToRemove?.name ?? "App")?",
            isPresented: Binding(get: { appToRemove != nil }, set: { if !$0 { appToRemove = nil } }),
            presenting: appToRemove
        ) { app in
            Button("Uninstall", role: .destructive) {
                Task { await model.uninstall(app) }
            }
        } message: { app in
            Text("\(app.name) and its data will be deleted from \(model.session.device.name).")
        }
        .alert(
            "App Data Downloaded",
            isPresented: Binding(get: { downloadedData != nil }, set: { if !$0 { downloadedData = nil } }),
            presenting: downloadedData
        ) { url in
            Button("Show in Finder") { Files.showInFinder(url) }
            Button("OK", role: .cancel) {}
        } message: { url in
            Text("Saved as \(url.lastPathComponent).")
        }
    }

    /// The filter field, with a pop-up button inside it for which apps to show: four segments
    /// would run past the column.
    private var controls: some View {
        let platform = model.session.device.platform
        return InspectorFilterField(text: $model.searchText) {
            PopUpMenu("Show", selection: $model.filter, valueTitle: model.filter.title(for: platform)) {
                ForEach(AppsModel.Filter.allCases) { Text($0.title(for: platform)).tag($0) }
            }
            .fixedSize()
            .help("Which apps to show")
        }
        .padding(.horizontal, 10)
        .padding(.top, 10)
        .padding(.bottom, 4)
    }

    private var bottomBar: some View {
        HStack(spacing: 2) {
            Button("Add Apps…", systemImage: "plus") { isChoosingInstallFile = true }
                .labelStyle(.titleAndIcon)
                .help(model.isAndroid ? "Install an .apk" : "Install an .app or .ipa")
                .disabled(model.isInstalling)
            Spacer()
            if model.isLoading && model.hasLoaded {
                ProgressView().controlSize(.mini)
            }
            Button("Refresh", systemImage: "arrow.clockwise") {
                Task { await model.refresh() }
            }
            .help("Reload the list of apps")
            .disabled(model.isLoading)
        }
        .inspectorIconButtons()
        .padding(.horizontal, 10)
        .frame(height: 28)
    }

    @ViewBuilder
    private var installStatus: some View {
        switch model.installState {
        case .idle:
            EmptyView()
        case .installing(let name):
            VStack(alignment: .leading, spacing: 4) {
                Text("Installing \(name)…")
                    .font(.callout)
                    .lineLimit(1)
                    .truncationMode(.middle)
                ProgressView()
                    .progressViewStyle(.linear)
                    .controlSize(.small)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
        case .failed(let message):
            ErrorBanner(message: message) { model.dismissInstallError() }
        }
    }

    @ViewBuilder
    private var list: some View {
        let apps = model.visibleApps
        Group {
            if !model.hasLoaded && model.apps.isEmpty {
                ProgressView()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if apps.isEmpty {
                ContentUnavailableView(
                    model.searchText.isEmpty ? "No Apps" : "No Results",
                    systemImage: model.searchText.isEmpty ? "square.grid.2x2" : "magnifyingglass",
                    description: Text(model.searchText.isEmpty
                        ? (model.isAndroid ? "Drop an .apk here to install it." : "Drop an .app or .ipa here to install it.")
                        : "No app matches “\(model.searchText)”.")
                )
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    InspectorCard {
                        LazyVStack(spacing: 0) {
                            ForEach(Array(apps.enumerated()), id: \.element.id) { index, app in
                                if index > 0 { RowDivider() }
                                AppRow(
                                    app: app,
                                    icon: model.icons[app.bundleID],
                                    isBusy: model.busyBundleIDs.contains(app.bundleID)
                                )
                                    .task(id: app.version) { await model.loadIcon(for: app) }
                                    .contentShape(.rect)
                                    .contextMenu { menuItems(for: app) }
                                    .accessibilityActions { menuItems(for: app) }
                            }
                        }
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 6)
                }
            }
        }
        .overlay {
            if isDropTargeted {
                RoundedRectangle(cornerRadius: 8)
                    .strokeBorder(Color.accentColor, lineWidth: 2)
                    .background(Color.accentColor.opacity(0.08), in: .rect(cornerRadius: 8))
                    .overlay {
                        Label("Drop to Install", systemImage: "square.and.arrow.down")
                            .font(.headline)
                            .foregroundStyle(Color.accentColor)
                    }
                    .padding(6)
                    .allowsHitTesting(false)
            }
        }
        .dropDestination(for: URL.self) { urls, _ in
            let installable = urls.filter(model.isInstallable)
            guard !model.isInstalling, !installable.isEmpty else { return false }
            Task { await model.install(from: installable) }
            return true
        } isTargeted: { isDropTargeted = $0 }
    }

    @ViewBuilder
    private func menuItems(for app: AppInfo) -> some View {
        Button("Launch") { Task { await model.launch(app) } }
        Button(model.isAndroid ? "Force Stop" : "Terminate") { Task { await model.terminate(app) } }
        Divider()
        Button(model.isAndroid ? "Copy Package Name" : "Copy Bundle Identifier") { Pasteboard.copy(app.bundleID) }
        if model.canEditUserDefaults(app) {
            Button("User Defaults…") { defaultsModel = model.userDefaultsModel(for: app) }
        }
        if model.session.simulatorUtilities != nil {
            Button("Delivered Notifications…") { appForNotifications = app }
        }
        if model.hasAppDataContainer(app) {
            Menu("App Data Container") {
                Button("Download…") { appForDataDownload = app }
                Button("Replace…") { appForDataReplace = app }
                Divider()
                Button("Show in Finder") {
                    if let url = model.lastDownloads[app.bundleID] { Files.showInFinder(url) }
                }
                .disabled(model.lastDownloads[app.bundleID] == nil)
            }
        }
        if !app.isSystemApp {
            Divider()
            if model.canClearData(app) {
                Button("Clear App Data…", role: .destructive) { appToClear = app }
                    .disabled(model.busyBundleIDs.contains(app.bundleID))
            }
            Button("Uninstall…", role: .destructive) { appToRemove = app }
        }
    }
}

private struct AppRow: View {
    let app: AppInfo
    /// The app's own icon; nil while loading or when the device has none.
    let icon: NSImage?
    let isBusy: Bool

    var body: some View {
        HStack(alignment: .center, spacing: 8) {
            if let icon {
                let side: CGFloat = 20
                let shape = RoundedRectangle(cornerRadius: side * 0.225, style: .continuous)
                Image(nsImage: icon)
                    .resizable()
                    .interpolation(.high)
                    .scaledToFill()
                    .frame(width: side, height: side)
                    .clipShape(shape)
                    .overlay { shape.strokeBorder(.primary.opacity(0.15), lineWidth: 0.5) }
                    .accessibilityHidden(true)
            } else {
                Image(systemName: app.isSystemApp ? "gearshape" : "app")
                    .font(.title3)
                    .foregroundStyle(.primary)
                    .frame(width: 20)
                    .accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 4) {
                    Text(app.name)
                        .lineLimit(1)
                        .truncationMode(.tail)
                    if app.processID != nil {
                        Image(systemName: "circle.fill")
                            .font(.system(size: 6))
                            .foregroundStyle(.green)
                            .help("Running")
                            .accessibilityLabel("Running")
                    }
                }
                Text(app.bundleID)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            Spacer(minLength: 4)
            if isBusy {
                ProgressView().controlSize(.mini)
            } else if let version = app.version {
                Text(version)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
                    .lineLimit(1)
                    .fixedSize()
            }
        }
        .frame(minHeight: 44)
        .accessibilityElement(children: .combine)
    }
}
