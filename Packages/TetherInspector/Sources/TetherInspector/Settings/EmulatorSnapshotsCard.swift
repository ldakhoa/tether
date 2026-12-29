import AppKit
import Observation
import SwiftUI
import TetherCore

/// The Snapshots card of a running Android emulator: the snapshots it has, saving its state as a
/// new one, and loading or deleting one after the person confirms it, since both lose data.
@Observable @MainActor
public final class EmulatorSnapshotsModel {
    @ObservationIgnored private let session: any EmulatorSnapshotSession

    /// The snapshots as last listed, newest first; nil until the first list.
    public private(set) var snapshots: [EmulatorSnapshot]?
    /// The picture each snapshot kept of the screen, by id, once read.
    public private(set) var thumbnails: [String: NSImage] = [:]
    public private(set) var isWorking = false
    /// What the last action did.
    public private(set) var status: String?
    public private(set) var errorMessage: String?

    /// The name typed in the Save Snapshot sheet.
    public var newName = ""

    public init(session: any EmulatorSnapshotSession) {
        self.session = session
    }

    /// Why the typed name cannot be saved, or nil.
    public var newNameProblem: String? {
        let trimmed = newName.trimmingCharacters(in: .whitespacesAndNewlines)
        if let problem = EmulatorSnapshotName.problem(trimmed) { return problem }
        if EmulatorSnapshotName.isTaken(trimmed, in: snapshots ?? []) {
            return "This emulator already has a snapshot named “\(trimmed)”."
        }
        return nil
    }

    public var canSave: Bool { !isWorking && snapshots != nil && newNameProblem == nil }

    /// A name no snapshot has yet, for the sheet to start with: "Snapshot 1", "Snapshot 2"…
    public func suggestName() {
        var number = 1
        while EmulatorSnapshotName.isTaken("Snapshot \(number)", in: snapshots ?? []) { number += 1 }
        newName = "Snapshot \(number)"
    }

    public func refresh() async {
        do {
            let listed = try await session.snapshots()
            snapshots = listed
            errorMessage = nil
            await loadThumbnails(for: listed)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func save() async {
        guard canSave else { return }
        let name = newName.trimmingCharacters(in: .whitespacesAndNewlines)
        await perform(done: "Saved “\(name)”.") {
            try await self.session.saveSnapshot(named: name)
        }
    }

    public func load(_ snapshot: EmulatorSnapshot) async {
        await perform(done: "Loaded “\(snapshot.name)”.") {
            PersonInput.shared.note(self.session.device.id)
            try await self.session.loadSnapshot(named: snapshot.id)
        }
    }

    public func delete(_ snapshot: EmulatorSnapshot) async {
        await perform(done: "Deleted “\(snapshot.name)”.") {
            try await self.session.deleteSnapshot(named: snapshot.id)
        }
        thumbnails[snapshot.id] = nil
    }

    private func perform(done: String, _ action: @escaping () async throws -> Void) async {
        guard !isWorking else { return }
        isWorking = true
        status = nil
        errorMessage = nil
        defer { isWorking = false }
        do {
            try await action()
            status = done
        } catch {
            errorMessage = error.localizedDescription
        }
        await refresh()
    }

    private func loadThumbnails(for snapshots: [EmulatorSnapshot]) async {
        for snapshot in snapshots where thumbnails[snapshot.id] == nil {
            if let data = try? await session.snapshotThumbnail(snapshot), let image = NSImage(data: data) {
                thumbnails[snapshot.id] = image
            }
        }
    }

    /// The line under a snapshot's name: when it was saved, its size, and whether it can load.
    public static func detail(of snapshot: EmulatorSnapshot) -> String {
        var parts: [String] = []
        if let createdAt = snapshot.createdAt {
            parts.append(createdAt.formatted(date: .abbreviated, time: .shortened))
        }
        if let size = snapshot.sizeBytes {
            parts.append(ByteCountFormatter.string(fromByteCount: size, countStyle: .file))
        }
        switch snapshot.status {
        case .loaded: parts.append("Loaded")
        case .incompatible: parts.append("Can’t be loaded")
        case .compatible: break
        }
        return parts.joined(separator: " · ")
    }
}

struct EmulatorSnapshotsCard: View {
    @Bindable var model: EmulatorSnapshotsModel
    @State private var isNaming = false
    @State private var loading: EmulatorSnapshot?
    @State private var deleting: EmulatorSnapshot?

    var body: some View {
        InspectorCard("Snapshots") {
            if let snapshots = model.snapshots {
                if snapshots.isEmpty {
                    Text("No snapshots. Save one to come back to this state later.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.vertical, 12)
                } else {
                    ForEach(snapshots) { snapshot in
                        row(snapshot)
                        RowDivider()
                    }
                }
            } else if model.errorMessage == nil {
                ProgressView()
                    .controlSize(.small)
                    .frame(maxWidth: .infinity, minHeight: 44)
            }
            HStack(alignment: .firstTextBaseline) {
                note
                Spacer(minLength: 8)
                Button("Save Snapshot…") {
                    model.suggestName()
                    isNaming = true
                }
                .disabled(model.isWorking || model.snapshots == nil)
            }
            .controlSize(.small)
            .padding(.vertical, 10)
        }
        .task { await model.refresh() }
        .sheet(isPresented: $isNaming) {
            SaveSnapshotSheet(model: model)
        }
        .confirmationDialog(
            "Load the snapshot “\(loading?.name ?? "")”?",
            isPresented: Binding(get: { loading != nil }, set: { if !$0 { loading = nil } }),
            presenting: loading
        ) { snapshot in
            Button("Load Snapshot", role: .destructive) { Task { await model.load(snapshot) } }
        } message: { _ in
            Text("The emulator goes back to the state it was in when the snapshot was saved. What it runs now is lost unless you save it first.")
        }
        .confirmationDialog(
            "Delete the snapshot “\(deleting?.name ?? "")”?",
            isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
            presenting: deleting
        ) { snapshot in
            Button("Delete Snapshot", role: .destructive) { Task { await model.delete(snapshot) } }
        } message: { _ in
            Text("The snapshot is removed from this Mac. This can’t be undone.")
        }
    }

    private func row(_ snapshot: EmulatorSnapshot) -> some View {
        HStack(spacing: 8) {
            thumbnail(snapshot)
            VStack(alignment: .leading, spacing: 2) {
                Text(snapshot.name)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(EmulatorSnapshotsModel.detail(of: snapshot))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer(minLength: 4)
            Menu {
                Button("Load…") { loading = snapshot }
                    .disabled(!snapshot.canLoad)
                Divider()
                Button("Delete…", role: .destructive) { deleting = snapshot }
            } label: {
                Image(systemName: "ellipsis.circle")
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
            .disabled(model.isWorking)
            .accessibilityLabel("Actions for \(snapshot.name)")
        }
        .padding(.vertical, 6)
        .frame(minHeight: 44)
        .contextMenu {
            Button("Load…") { loading = snapshot }
                .disabled(!snapshot.canLoad || model.isWorking)
            Button("Delete…", role: .destructive) { deleting = snapshot }
                .disabled(model.isWorking)
        }
    }

    @ViewBuilder
    private func thumbnail(_ snapshot: EmulatorSnapshot) -> some View {
        Group {
            if let image = model.thumbnails[snapshot.id] {
                Image(nsImage: image)
                    .resizable()
                    .aspectRatio(contentMode: .fit)
            } else {
                Image(systemName: "camera.viewfinder")
                    .foregroundStyle(.secondary)
            }
        }
        .frame(width: 24, height: 40)
        .clipShape(.rect(cornerRadius: 3))
        .accessibilityHidden(true)
    }

    @ViewBuilder
    private var note: some View {
        if model.isWorking {
            Text("Working…")
                .font(.caption)
                .foregroundStyle(.secondary)
        } else if let problem = model.errorMessage {
            Text(problem)
                .font(.caption)
                .foregroundStyle(.red)
                .fixedSize(horizontal: false, vertical: true)
        } else if let status = model.status {
            Text(status)
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }
}

/// The sheet Save Snapshot… opens: a name, checked as it is typed.
private struct SaveSnapshotSheet: View {
    @Bindable var model: EmulatorSnapshotsModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Save Snapshot")
                .font(.headline)
            Text("Saves everything the emulator holds now, in memory and on its disks, so you can come back to it.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            TextField("Name", text: $model.newName)
                .textFieldStyle(.roundedBorder)
                .onSubmit(save)
            if let problem = model.newNameProblem, !model.newName.isEmpty {
                Text(problem)
                    .font(.caption)
                    .foregroundStyle(.red)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Save", action: save)
                    .keyboardShortcut(.defaultAction)
                    .disabled(!model.canSave)
            }
        }
        .padding(20)
        .frame(width: 340)
    }

    private func save() {
        guard model.canSave else { return }
        dismiss()
        Task { await model.save() }
    }
}
