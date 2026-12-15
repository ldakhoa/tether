import SwiftUI
import TetherCore
import UniformTypeIdentifiers

struct SimulatorLibraryCard: View {
    let session: any DeviceSession
    @State private var showingContacts = false
    @State private var clearingPhotos = false
    @State private var operation = UtilityOperation()

    var body: some View {
        InspectorCard("Simulator Data") {
            InspectorRow("Contacts", systemImage: "person.crop.rectangle.stack") {
                Button("Manage…") { showingContacts = true }
                    .accessibilityLabel("Manage Contacts")
                    .help("View, import or clear simulator contacts")
            }
            RowDivider()
            InspectorRow("Photo Library", systemImage: "photo.on.rectangle") {
                Button("Clear…", role: .destructive) { clearingPhotos = true }
                    .accessibilityLabel("Clear Photo Library")
                    .disabled(operation.isRunning)
            }
            UtilityFeedback(operation: operation)
        }
        .controlSize(.small)
        .sheet(isPresented: $showingContacts) {
            SimulatorLibrarySheet(session: session, library: .contacts)
        }
        .confirmationDialog("Clear the photo library on \(session.device.name)?", isPresented: $clearingPhotos) {
            Button("Clear Photo Library", role: .destructive) {
                Task {
                    await operation.run {
                        let reply = try await session.utility("photos_clear")
                        return try LibraryClearResult.message(from: reply)
                    }
                }
            }
        } message: {
            Text("All photos and videos on this simulator, including hidden items, will be deleted. Photos may keep them in Recently Deleted.")
        }
    }
}

struct LibraryClearResult: Decodable {
    let cleared: Int
    let note: String?

    static func message(from reply: String) throws -> String {
        let result = try JSONDecoder().decode(Self.self, from: Data(reply.utf8))
        let summary = result.cleared == 1 ? "Cleared 1 item." : "Cleared \(result.cleared) items."
        return [summary, result.note].compactMap { $0 }.joined(separator: " ")
    }
}

/// Capture the target when opening the sheet. A change of the selected app must never redirect
/// a pending request to clear notifications.
enum SimulatorLibrary: Equatable {
    case contacts
    case notifications(AppInfo)

    var title: String { self == .contacts ? "Contacts" : "Delivered Notifications" }
    var action: String { self == .contacts ? "contacts" : "notifications" }

    var app: AppInfo? {
        if case .notifications(let app) = self { return app }
        return nil
    }

    struct Row: Identifiable {
        let id: String
        let title: String
        let detail: String
        var date: Date?
    }

    private struct Contacts: Decodable {
        struct Contact: Decodable {
            let id, givenName, familyName, organization: String
            let phones, emails: [String]
        }
        let contacts: [Contact]
    }

    private struct Notifications: Decodable {
        struct Notification: Decodable {
            let id, title, subtitle, body: String
            let date: Date
        }
        let bundleId: String
        let notifications: [Notification]
    }

    func rows(from reply: String) throws -> [Row] {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        decoder.dateDecodingStrategy = .iso8601
        let data = Data(reply.utf8)
        switch self {
        case .contacts:
            return try decoder.decode(Contacts.self, from: data).contacts.map { contact in
                let name = [contact.givenName, contact.familyName].filter { !$0.isEmpty }.joined(separator: " ")
                var fields = [name, contact.organization] + contact.phones + contact.emails
                fields.removeAll(where: \.isEmpty)
                let title = fields.isEmpty ? "Unnamed Contact" : fields.removeFirst()
                return Row(id: contact.id, title: title, detail: fields.joined(separator: "\n"))
            }.sorted { $0.title.localizedStandardCompare($1.title) == .orderedAscending }
        case .notifications(let app):
            let result = try decoder.decode(Notifications.self, from: data)
            guard result.bundleId == app.bundleID else {
                throw DeviceError.operationFailed("The simulator returned notifications for a different app.")
            }
            return result.notifications.sorted { $0.date > $1.date }.map { item in
                Row(id: item.id, title: item.title.isEmpty ? app.name : item.title,
                    detail: [item.subtitle, item.body].filter { !$0.isEmpty }.joined(separator: "\n"), date: item.date)
            }
        }
    }

    func list(on session: any DeviceSession) async throws -> [Row] {
        let reply = try await session.utility("\(action)_list", bundleID: app?.bundleID)
        return try rows(from: reply)
    }

    func clear(on session: any DeviceSession) async throws -> String {
        let reply = try await session.utility("\(action)_clear", bundleID: app?.bundleID)
        return try LibraryClearResult.message(from: reply)
    }
}

struct SimulatorLibrarySheet: View {
    let session: any DeviceSession
    let library: SimulatorLibrary
    @Environment(\.dismiss) private var dismiss
    @State private var operation = UtilityOperation()
    @State private var rows: [SimulatorLibrary.Row]?
    @State private var search = ""
    @State private var choosingFile = false
    @State private var clearing = false
    @State private var changing = false

    private var matches: [SimulatorLibrary.Row] {
        let all = rows ?? []
        let query = search.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return all }
        return all.filter { $0.title.localizedStandardContains(query) || $0.detail.localizedStandardContains(query) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(library.title).font(.headline)
                    Text([library.app?.name, session.device.name].compactMap { $0 }.joined(separator: " · "))
                        .lineLimit(1)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("Refresh", systemImage: "arrow.clockwise") { Task { await refresh() } }
                    .labelStyle(.iconOnly)
                    .help("Reload \(library.title)")
                    .disabled(operation.isRunning)
            }
            InspectorFilterField("Filter \(library.title)", text: $search)
            contents
            UtilityFeedback(operation: operation)
            HStack {
                if library == .contacts {
                    Button("Import vCard…") { choosingFile = true }
                        .disabled(operation.isRunning)
                }
                Button("Clear All…", role: .destructive) { clearing = true }
                    .disabled(operation.isRunning || rows?.isEmpty != false)
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.defaultAction)
                    .disabled(changing)
            }
        }
        .padding(20)
        .frame(width: 480, height: 480)
        .interactiveDismissDisabled(changing)
        .task { await refresh() }
        .fileImporter(isPresented: $choosingFile, allowedContentTypes: [.vCard]) { result in
            switch result {
            case .success(let url):
                Task {
                    let accessing = url.startAccessingSecurityScopedResource()
                    defer { if accessing { url.stopAccessingSecurityScopedResource() } }
                    await refresh { try await session.utility("contacts_import", value: url.path) }
                }
            case .failure(let error):
                operation.error = describe(error)
            }
        }
        .fileDialogMessage("Import all contacts from a vCard (.vcf) into \(session.device.name).")
        .fileDialogConfirmationLabel("Import")
        .confirmationDialog("Clear all \(library.title.lowercased())?", isPresented: $clearing) {
            Button("Clear All", role: .destructive) {
                Task { await refresh { try await library.clear(on: session) } }
            }
        } message: {
            if let app = library.app {
                Text("All delivered notifications for \(app.name) (\(app.bundleID)) on \(session.device.name) will be removed, including those hidden by the filter.")
            } else {
                Text("All contacts on \(session.device.name) will be deleted, including those hidden by the filter. This can’t be undone.")
            }
        }
    }

    @ViewBuilder private var contents: some View {
        if let rows, rows.isEmpty {
            ContentUnavailableView("No \(library.title)", systemImage: library == .contacts ? "person.2" : "bell")
        } else if rows == nil && operation.error != nil {
            ContentUnavailableView("Couldn’t Load \(library.title)", systemImage: "exclamationmark.triangle",
                                   description: Text("Click Refresh to try again."))
        } else if rows == nil {
            Spacer()
        } else if matches.isEmpty {
            ContentUnavailableView.search(text: search)
        } else {
            List(matches) { row in
                VStack(alignment: .leading, spacing: 4) {
                    HStack(alignment: .firstTextBaseline) {
                        Text(row.title).fontWeight(.medium)
                        Spacer()
                        if let date = row.date {
                            Text(date.formatted(date: .abbreviated, time: .shortened))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                    if !row.detail.isEmpty {
                        Text(row.detail).foregroundStyle(.secondary)
                    }
                }
                .textSelection(.enabled)
                .padding(.vertical, 4)
            }
            .listStyle(.inset)
        }
    }

    private func refresh(after change: (() async throws -> String)? = nil) async {
        await operation.run {
            changing = change != nil
            defer { changing = false }
            let message = try await change?()
            rows = nil
            do {
                rows = try await library.list(on: session)
            } catch {
                guard let message else { throw error }
                throw DeviceError.operationFailed("\(message) Couldn’t refresh the list. \(describe(error))")
            }
            return message
        }
    }
}
