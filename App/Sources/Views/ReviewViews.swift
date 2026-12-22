import AppKit
import ImageIO
import SwiftUI
import TetherCore
import TetherTheme

// MARK: Agent Review Banner

/// Shown over the mirror when an agent called `request_review` and is waiting for the person to
/// approve the screen or send annotated notes.
struct ReviewAgentBanner: View {
    let request: ReviewRequest
    let noteCount: Int
    let isSubmitting: Bool
    let onApprove: () -> Void
    let onSend: () -> Void
    let onDecline: () -> Void
    let onStartAnnotating: (() -> Void)?
    @Environment(\.theme) private var theme

    var body: some View {
        HStack(alignment: .center, spacing: 10) {
            ZStack {
                Circle()
                    .fill(theme.color(.accent))
                    .frame(width: 24, height: 24)
                Image(systemName: "sparkle")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(theme.color(.onAccent))
            }
            .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 2) {
                Text("\(request.client?.name ?? "Agent") is waiting for your review")
                    .font(.callout.weight(.semibold))
                    .lineLimit(1)
                Text("“\(request.message)”")
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            HStack(spacing: 6) {
                if let onStartAnnotating {
                    Button("Annotate", action: onStartAnnotating)
                        .controlSize(.small)
                }
                Button("Approve", action: onApprove)
                    .controlSize(.small)
                    .disabled(isSubmitting)
                if noteCount > 0 {
                    Button(noteCount == 1 ? "Send 1 Note" : "Send \(noteCount) Notes", action: onSend)
                        .buttonStyle(.themeProminent)
                        .controlSize(.small)
                        .disabled(isSubmitting)
                }
                Menu {
                    Button("Decline Review", role: .destructive, action: onDecline)
                } label: {
                    Image(systemName: "ellipsis")
                        .frame(width: 20, height: 20)
                }
                .menuStyle(.borderlessButton)
                .menuIndicator(.hidden)
                .fixedSize()
                .help("More Review Actions")
                .disabled(isSubmitting)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .frame(maxWidth: 540)
        .glassEffect(.regular.tint(theme.color(.accent).opacity(0.18)), in: .rect(cornerRadius: 14))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(request.client?.name ?? "Agent") is waiting for your review. \(request.message)")
    }
}

// MARK: Markup Floating Toolbar

/// Markup-style tool palette shown while annotating a frozen mirror screen.
struct ReviewFloatingToolbar: View {
    @Bindable var session: ReviewSessionModel
    let onDone: () -> Void
    var onSave: (() -> Void)? = nil
    @State private var showsColorPicker = false
    @Environment(\.theme) private var theme

    var body: some View {
        GlassEffectContainer(spacing: 8) {
            HStack(spacing: 8) {
                GlassCapsule {
                    ForEach(ReviewDrawingTool.allCases) { tool in
                        Button {
                            session.tool = tool
                            session.addingShapeToNoteID = nil
                        } label: {
                            Label(tool.title, systemImage: tool.systemImage)
                        }
                        .buttonStyle(CapsuleIconButtonStyle(isOn: session.tool == tool))
                        .help(tool.helpTitle)
                    }
                }

                GlassCapsule {
                    Button {
                        showsColorPicker.toggle()
                    } label: {
                        Circle()
                            .fill(Color(nsColor: ReviewColorPreset.nsColor(for: session.strokeColor)))
                            .frame(width: 13, height: 13)
                            .overlay(Circle().strokeBorder(.white.opacity(0.6), lineWidth: 1.5))
                            .frame(width: 30, height: 30)
                    }
                    .buttonStyle(.plain)
                    .help("Annotation Color")
                    .popover(isPresented: $showsColorPicker, arrowEdge: .bottom) {
                        HStack(spacing: 8) {
                            ForEach(ReviewColorPreset.all) { preset in
                                Button {
                                    session.strokeColor = preset.hex
                                    showsColorPicker = false
                                } label: {
                                    Circle()
                                        .fill(Color(nsColor: ReviewColorPreset.nsColor(for: preset.hex)))
                                        .frame(width: 20, height: 20)
                                        .overlay {
                                            if session.strokeColor == preset.hex {
                                                Circle().strokeBorder(.white, lineWidth: 2)
                                            }
                                        }
                                }
                                .buttonStyle(.plain)
                                .help(preset.title)
                            }
                        }
                        .padding(10)
                    }

                    Button {
                        session.snapToElements.toggle()
                        if !session.snapToElements { session.setHoveredElement(nil) }
                    } label: {
                        Label("Snap to Elements", systemImage: "viewfinder")
                    }
                    .buttonStyle(CapsuleIconButtonStyle(isOn: session.snapToElements))
                    .help(session.snapToElements ? "Snap to Elements (S · On)" : "Snap to Elements (S · Off)")

                    Button {
                        session.undo()
                    } label: {
                        Label("Undo", systemImage: "arrow.uturn.backward")
                    }
                    .buttonStyle(CapsuleIconButtonStyle())
                    .disabled(!session.canUndo)
                    .help("Undo (⌘Z)")

                    Button {
                        if let selected = session.selectedNoteID {
                            session.deleteNote(selected)
                        }
                    } label: {
                        Label("Delete Note", systemImage: "trash")
                    }
                    .buttonStyle(CapsuleIconButtonStyle())
                    .disabled(session.selectedNoteID == nil)
                    .help("Delete Selected Note (⌫)")
                }

                if let editID = session.editingReviewID {
                    Button("Cancel", action: onDone)
                        .buttonStyle(.plain)
                        .font(.callout.weight(.medium))
                        .padding(.horizontal, 12)
                        .frame(height: 36)
                        .glassEffect(.regular, in: .capsule)
                        .help("Discard Edits (Esc)")

                    if let onSave {
                        Button(session.isSubmitting ? "Saving…" : "Save", action: onSave)
                            .buttonStyle(.plain)
                            .font(.callout.weight(.semibold))
                            .foregroundStyle(theme.color(.onAccent))
                            .padding(.horizontal, 14)
                            .frame(height: 36)
                            .background(Capsule().fill(theme.color(.accent)))
                            .opacity(session.notes.isEmpty || session.isSubmitting ? 0.45 : 1)
                            .disabled(session.notes.isEmpty || session.isSubmitting)
                            .help("Save Changes to \(editID)")
                    }
                } else {
                    Button("Done", action: onDone)
                        .buttonStyle(.plain)
                        .font(.callout.weight(.medium))
                        .padding(.horizontal, 12)
                        .frame(height: 36)
                        .glassEffect(.regular, in: .capsule)
                        .help("Exit Review Mode (Esc)")
                }
            }
        }
        .fixedSize()
    }
}

// MARK: Bottom Screen Strip

/// Bottom bar while in Review mode: thumbnails of captured screens, `+ Add Screen`, and
/// `Resume Live` (so the person can navigate the device and capture additional screens).
struct ReviewScreenStrip: View {
    let session: ReviewSessionModel
    let isCapturing: Bool
    let canUseLiveDevice: Bool
    let onAddScreen: () -> Void
    let onResumeLive: () -> Void
    let onReturnToReview: () -> Void
    @Environment(\.theme) private var theme

    var body: some View {
        GlassEffectContainer(spacing: 8) {
            if session.isNavigatingLive {
                HStack(spacing: 8) {
                    HStack(spacing: 6) {
                        Circle().fill(theme.color(.success)).frame(width: 7, height: 7)
                        Text("Live — navigate to another screen")
                            .font(.callout)
                    }
                    .padding(.leading, 10)
                    Button {
                        onAddScreen()
                    } label: {
                        if isCapturing {
                            ProgressView().controlSize(.small)
                        } else {
                            Label("Capture Screen", systemImage: "camera.viewfinder")
                        }
                    }
                    .buttonStyle(.themeProminent)
                    .controlSize(.small)
                    .disabled(isCapturing || !canUseLiveDevice)
                    Button("Back to Review", action: onReturnToReview)
                        .controlSize(.small)
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 6)
                .glassEffect(.regular, in: .capsule)
            } else {
                HStack(spacing: 8) {
                    ForEach(session.screens) { screen in
                        ReviewScreenThumb(
                            screen: screen,
                            isSelected: screen.index == session.activeScreenIndex,
                            noteCount: session.noteCount(onScreen: screen.index)
                        ) {
                            session.selectScreen(screen.index)
                        }
                    }

                    Button {
                        onAddScreen()
                    } label: {
                        HStack(spacing: 4) {
                            Image(systemName: "plus")
                            Text("Add Screen")
                        }
                        .font(.caption.weight(.medium))
                        .padding(.horizontal, 9)
                        .frame(height: 30)
                        .background(RoundedRectangle(cornerRadius: 7).strokeBorder(.secondary.opacity(0.45), style: StrokeStyle(lineWidth: 1, dash: [3, 2])))
                    }
                    .buttonStyle(.plain)
                    .disabled(isCapturing || !canUseLiveDevice)
                    .help(canUseLiveDevice ? "Navigate the device live and freeze another screen in this review" : "The original device is unavailable")

                    Divider().frame(height: 22)

                    Button(action: onResumeLive) {
                        HStack(spacing: 5) {
                            Circle().fill(theme.color(.success)).frame(width: 7, height: 7)
                            Text("Resume Live")
                                .font(.callout.weight(.medium))
                        }
                        .padding(.horizontal, 8)
                        .frame(height: 30)
                    }
                    .buttonStyle(.plain)
                    .disabled(!canUseLiveDevice)
                    .help(canUseLiveDevice ? "Temporarily resume live control of the device" : "The original device is unavailable")
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .glassEffect(.regular, in: .capsule)
            }
        }
        .fixedSize()
    }
}

private struct ReviewScreenThumb: View {
    let screen: CapturedReviewScreen
    let isSelected: Bool
    let noteCount: Int
    let action: () -> Void
    @Environment(\.theme) private var theme

    var body: some View {
        Button(action: action) {
            ZStack(alignment: .topTrailing) {
                Image(decorative: screen.image, scale: 1)
                    .resizable()
                    .aspectRatio(contentMode: .fill)
                    .frame(width: 24, height: 42)
                    .clipShape(.rect(cornerRadius: 5))
                    .overlay {
                        RoundedRectangle(cornerRadius: 5)
                            .strokeBorder(
                                isSelected ? theme.color(.accent) : theme.color(.strongSeparator),
                                lineWidth: isSelected ? 2 : 1
                            )
                    }
                if noteCount > 0 {
                    Text("\(noteCount)")
                        .font(.system(size: 8.5, weight: .bold))
                        .foregroundStyle(theme.color(.onAccent))
                        .padding(.horizontal, 4)
                        .frame(minWidth: 14, minHeight: 14)
                        .background(Capsule().fill(theme.color(.accent)))
                        .offset(x: 5, y: -5)
                }
            }
        }
        .buttonStyle(.plain)
        .help(screen.title.map { "Screen \(screen.index) · \($0)" } ?? "Screen \(screen.index)")
    }
}

// MARK: Inline Note Editor Card

/// Compact floating editor card shown immediately after drawing a shape or clicking an element so
/// the person can pick Bug/Change/Question and type the note without changing modes.
struct ReviewNoteEditorCard: View {
    let session: ReviewSessionModel
    let noteID: UUID
    @FocusState private var isFieldFocused: Bool
    @Environment(\.theme) private var theme

    var body: some View {
        if let note = session.notes.first(where: { $0.id == noteID }) {
            let textBinding = Binding<String>(
                get: { session.notes.first(where: { $0.id == noteID })?.text ?? "" },
                set: { newValue in session.updateNote(noteID) { $0.text = newValue } }
            )
            let kindBinding = Binding<ReviewNoteKind>(
                get: { session.notes.first(where: { $0.id == noteID })?.kind ?? .change },
                set: { newValue in session.updateNote(noteID) { $0.kind = newValue } }
            )
            let otherNotes = session.notes.filter { $0.id != noteID }

            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    NoteNumberBadge(number: note.number, color: note.primaryColor)
                    Picker("Kind", selection: kindBinding) {
                        ForEach(ReviewNoteKind.allCases) { kind in
                            Text(kind.title).tag(kind)
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .controlSize(.small)
                }

                TextField("Describe the change, bug, or question…", text: textBinding, axis: .vertical)
                    .textFieldStyle(.roundedBorder)
                    .lineLimit(2...5)
                    .focused($isFieldFocused)
                    .onSubmit {
                        session.editingNoteID = nil
                    }

                if !note.elements.isEmpty {
                    FlowChipStack(elements: note.elements) { elementID in
                        session.removeElement(elementID, from: noteID)
                    }
                }

                if !note.linkedNotes.isEmpty {
                    HStack(spacing: 4) {
                        Text("Linked:")
                            .font(.caption2)
                            .foregroundStyle(.theme.secondaryText)
                        ForEach(note.linkedNotes, id: \.self) { num in
                            Text("#\(num)")
                                .font(.caption2.monospaced().weight(.semibold))
                                .foregroundStyle(theme.color(.accentText))
                                .padding(.horizontal, 5)
                                .padding(.vertical, 1)
                                .background(Capsule().fill(theme.color(.selection)))
                        }
                    }
                }

                HStack(spacing: 8) {
                    Button {
                        session.addingShapeToNoteID = noteID
                        session.editingNoteID = nil
                        if session.tool == .select { session.tool = .rect }
                    } label: {
                        Label("Add Region", systemImage: "plus.rectangle")
                    }
                    .buttonStyle(.borderless)
                    .controlSize(.small)
                    .help("Draw another box or arrow attached to this same note")

                    if !otherNotes.isEmpty {
                        Menu("Link…") {
                            ForEach(otherNotes) { other in
                                let linked = note.linkedNotes.contains(other.number)
                                Button {
                                    session.toggleLink(from: noteID, to: other.number)
                                } label: {
                                    Label(
                                        "#\(other.number) \(other.text.isEmpty ? other.kind.title : String(other.text.prefix(24)))",
                                        systemImage: linked ? "checkmark" : "link"
                                    )
                                }
                            }
                        }
                        .menuStyle(.borderlessButton)
                        .controlSize(.small)
                        .fixedSize()
                    }

                    Spacer(minLength: 4)

                    Button(role: .destructive) {
                        session.deleteNote(noteID)
                    } label: {
                        Image(systemName: "trash")
                    }
                    .buttonStyle(.borderless)
                    .controlSize(.small)
                    .help("Delete Note")

                    Button("Save") {
                        session.editingNoteID = nil
                    }
                    .buttonStyle(.themeProminent)
                    .controlSize(.small)
                }
            }
            .padding(10)
            .frame(width: 268)
            .tint(theme.color(.accent))
            .glassEffect(.regular, in: .rect(cornerRadius: 12))
            .shadow(color: .black.opacity(0.28), radius: 14, y: 6)
            .onAppear { isFieldFocused = true }
        }
    }
}

// MARK: Inspector Tab — Review

/// The inspector's Review tab: shows notes for the active review session (with context toggles and
/// Save / Copy as Prompt), or saved reviews with Before/After crop verification when not drawing.
struct ReviewInspectorPane: View {
    let device: DeviceDescriptor?
    let window: WindowState
    @Environment(AppModel.self) private var model

    var body: some View {
        if let device {
            let mirror = device.isBooted ? model.mirror(for: device) : nil
            let active = model.reviews.session(for: device.id)
            if let active {
                ActiveReviewInspector(session: active, device: device, mirror: mirror)
                    .disabled(active.isSubmitting || model.reviews.capturingDevices.contains(device.id))
            } else {
                SavedReviewsInspector(device: device, mirror: mirror)
            }
        } else {
            ContentUnavailableView("No Device Selected", systemImage: "pencil.and.outline")
        }
    }
}

private struct ActiveReviewInspector: View {
    @Bindable var session: ReviewSessionModel
    let device: DeviceDescriptor
    let mirror: MirrorModel?
    @Environment(AppModel.self) private var model

    var body: some View {
        let submission = session.submission
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline) {
                    Text(session.editingReviewID.map { "Edit \($0)" } ?? "Review")
                        .font(.headline)
                    Spacer()
                    let n = session.notes.count
                    let s = session.screens.count
                    Text("\(n) \(n == 1 ? "note" : "notes") · \(s) \(s == 1 ? "screen" : "screens")")
                        .font(.caption)
                        .foregroundStyle(.theme.secondaryText)
                }
                if let req = session.request {
                    TimelineView(.periodic(from: req.createdAt, by: 1)) { ctx in
                        HStack(spacing: 5) {
                            Image(systemName: "sparkle")
                                .font(.caption2)
                                .foregroundStyle(.theme.accent)
                            Text("Asked by \(req.client?.name ?? "Agent") · \(RecordButton.elapsed(from: req.createdAt, to: ctx.date))")
                                .font(.caption)
                                .foregroundStyle(.theme.secondaryText)
                        }
                    }
                }
                if let targetID = session.addingShapeToNoteID,
                   let target = session.notes.first(where: { $0.id == targetID }) {
                    HStack(spacing: 6) {
                        Text("Drawing extra region for #\(target.number)")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.theme.accent)
                        Spacer()
                        Button("Cancel") { session.addingShapeToNoteID = nil }
                            .buttonStyle(.borderless)
                            .controlSize(.mini)
                    }
                    .padding(.top, 2)
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 10)
            .padding(.bottom, 6)

            if session.notes.isEmpty {
                VStack(spacing: 8) {
                    Image(systemName: "hand.draw")
                        .font(.title2)
                        .foregroundStyle(.theme.secondaryText)
                    Text("Click an element or drag on the frozen screen to add a note.")
                        .font(.callout)
                        .foregroundStyle(.theme.secondaryText)
                        .multilineTextAlignment(.center)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .padding(.horizontal, 20)
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(session.screens) { screen in
                            let screenNotes = session.notes.filter { $0.screenIndex == screen.index }
                            if !screenNotes.isEmpty {
                                let title = screen.title.map { "Screen \(screen.index) · \($0)" } ?? "Screen \(screen.index)"
                                InspectorSectionLabel(title: title)
                                VStack(spacing: 6) {
                                    ForEach(screenNotes) { note in
                                        DraftNoteRow(
                                            note: note,
                                            isSelected: session.selectedNoteID == note.id,
                                            onSelect: {
                                                // Single click selects (so ⌫ deletes right away);
                                                // clicking the already-selected note opens its editor.
                                                let alreadySelected = session.selectedNoteID == note.id
                                                session.selectNote(note.id, openEditor: alreadySelected)
                                            },
                                            onEdit: {
                                                session.selectNote(note.id, openEditor: true)
                                            },
                                            onDelete: {
                                                session.deleteNote(note.id)
                                            },
                                            onAddRegion: {
                                                session.selectNote(note.id)
                                                session.addingShapeToNoteID = note.id
                                                if session.tool == .select { session.tool = .rect }
                                            }
                                        )
                                    }
                                }
                            }
                        }
                    }
                    .padding(.horizontal, 12)
                    .padding(.bottom, 12)
                }
            }

            if session.selectedNoteID != nil && session.editingNoteID == nil {
                HStack(spacing: 6) {
                    Text("⌫ Delete · ⏎ Edit · V/R/A/D/T Tools")
                        .font(.caption2)
                        .foregroundStyle(.theme.secondaryText)
                    Spacer()
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 5)
            }

            Divider()

            VStack(alignment: .leading, spacing: 8) {
                Text("Send with each note")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.theme.secondaryText)
                ContextToggleGrid(options: $session.context)

                if let error = session.errorMessage {
                    Text(error)
                        .font(.caption)
                        .foregroundStyle(.theme.error)
                        .fixedSize(horizontal: false, vertical: true)
                }

                // Editing an existing saved review shows Cancel + Save Changes; new user-initiated
                // reviews show Copy Prompt + Save N Notes.
                if session.editingReviewID != nil {
                    HStack(spacing: 8) {
                        Button("Cancel") {
                            model.reviews.closeReview(session)
                        }
                        .controlSize(.small)
                        .disabled(session.isSubmitting)

                        Spacer(minLength: 0)

                        Button(session.isSubmitting ? "Saving…" : "Save Changes") {
                            Task {
                                _ = await model.reviews.submit(
                                    submission,
                                    mirror: mirror,
                                    networkCapture: model.environment.networkCapture
                                )
                            }
                        }
                        .buttonStyle(.themeProminent)
                        .controlSize(.small)
                        .disabled(session.notes.isEmpty || session.isSubmitting)
                    }
                } else {
                    HStack(spacing: 8) {
                        Button {
                            Task {
                                await model.reviews.copySessionAsPrompt(
                                    submission,
                                    mirror: mirror,
                                    networkCapture: model.environment.networkCapture
                                )
                            }
                        } label: {
                            Label("Copy Prompt", systemImage: "doc.on.doc")
                        }
                        .controlSize(.small)
                        .disabled(session.notes.isEmpty || session.isSubmitting)

                        Spacer(minLength: 0)

                        if session.request == nil {
                            Button(session.notes.isEmpty ? "Save" : "Save \(session.notes.count) \(session.notes.count == 1 ? "Note" : "Notes")") {
                                Task {
                                    _ = await model.reviews.submit(
                                        submission,
                                        mirror: mirror,
                                        networkCapture: model.environment.networkCapture
                                    )
                                }
                            }
                            .buttonStyle(.themeProminent)
                            .controlSize(.small)
                            .disabled(session.notes.isEmpty || session.isSubmitting)
                        }
                    }
                }
            }
            .padding(12)
        }
    }
}

private struct DraftNoteRow: View {
    let note: DraftReviewNote
    let isSelected: Bool
    let onSelect: () -> Void
    let onEdit: () -> Void
    let onDelete: () -> Void
    let onAddRegion: () -> Void
    @Environment(\.theme) private var theme
    @State private var isHovering = false

    private var secondaryColor: Color {
        isSelected ? theme.secondaryTextOnSelection : theme.color(.secondaryText)
    }

    private var cardFill: Color {
        if isSelected { return theme.color(.selection) }
        if isHovering { return theme.color(.pressedFill) }
        return theme.color(.hoverFill)
    }

    var body: some View {
        let showActions = isSelected || isHovering
        Button(action: onSelect) {
            HStack(alignment: .top, spacing: 8) {
                NoteNumberBadge(number: note.number, color: note.primaryColor)
                    .padding(.top, 1.5)
                VStack(alignment: .leading, spacing: 4) {
                    // Fixed 20pt header height and trailing reserve keep row height 100% constant
                    // on hover so moving the pointer never causes vertical jitter.
                    HStack(spacing: 5) {
                        NoteKindPill(kind: note.kind)
                        if note.shapes.count > 1 {
                            Text("\(note.shapes.count) regions")
                                .font(.caption2)
                                .foregroundStyle(secondaryColor)
                        } else if case .text = note.shapes.first {
                            Text("Text")
                                .font(.caption2)
                                .foregroundStyle(secondaryColor)
                        }
                        Spacer(minLength: 44)
                    }
                    .frame(height: 20)

                    Text(note.text.isEmpty ? "Click again or press ⏎ to add note…" : note.text)
                        .font(.callout)
                        .foregroundStyle(note.text.isEmpty ? secondaryColor : theme.color(.primaryText))
                        .lineLimit(3)
                        .multilineTextAlignment(.leading)
                    if !note.elements.isEmpty {
                        FlowChipStack(elements: note.elements, onRemove: nil)
                    }
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 9)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background {
                RoundedRectangle(cornerRadius: 11, style: .continuous)
                    .fill(cardFill)
            }
            .overlay {
                RoundedRectangle(cornerRadius: 11, style: .continuous)
                    .strokeBorder(
                        isSelected ? theme.color(.accent).opacity(0.65) : .clear,
                        lineWidth: 1.25
                    )
            }
            .contentShape(.rect(cornerRadius: 11, style: .continuous))
        }
        .buttonStyle(.plain)
        .overlay(alignment: .topTrailing) {
            // Sibling buttons (never nested inside the row Button, never changing row layout).
            HStack(spacing: 2) {
                Button(action: onEdit) {
                    Image(systemName: "pencil")
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(secondaryColor)
                        .frame(width: 20, height: 20)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .help("Edit Note (⏎)")

                Button(role: .destructive, action: onDelete) {
                    Image(systemName: "trash")
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(secondaryColor)
                        .frame(width: 20, height: 20)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .help("Delete Note (⌫)")
            }
            .padding(.top, 9)
            .padding(.trailing, 8)
            .opacity(showActions ? 1 : 0)
            .allowsHitTesting(showActions)
        }
        .onHover { isHovering = $0 }
        .contextMenu {
            Button("Edit Note", action: onEdit)
            Button("Add Another Region", action: onAddRegion)
            Divider()
            Button("Delete Note", role: .destructive, action: onDelete)
        }
    }
}

// MARK: Window-scoped Review Mode keyboard shortcuts

/// Captures Review Mode single-key shortcuts (`V`, `R`, `A`, `D`, `T`, `S`, `⌫`, `⏎`, `⌘Z`, `Esc`)
/// reliably whether focus is on the mirror canvas, the floating toolbar, or the Review inspector
/// sidebar, without stealing keys while a text field is actively being edited.
struct ReviewKeyMonitorModifier: ViewModifier {
    let session: ReviewSessionModel?
    let onExit: () -> Void
    @State private var monitor: Any?

    func body(content: Content) -> some View {
        content
            .onAppear { syncMonitor() }
            .onChange(of: session.map(ObjectIdentifier.init)) { syncMonitor() }
            .onChange(of: session?.isNavigatingLive ?? true) { syncMonitor() }
            .onDisappear { removeMonitor() }
    }

    private func syncMonitor() {
        removeMonitor()
        guard let session, !session.isNavigatingLive else { return }
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak session] event in
            guard let session, !session.isNavigatingLive else { return event }
            let isTextFieldFocused = (event.window?.firstResponder is NSTextView)
            let handled = session.handleShortcut(
                characters: event.charactersIgnoringModifiers,
                keyCode: event.keyCode,
                modifiers: event.modifierFlags,
                isEditingTextField: isTextFieldFocused,
                onExit: onExit
            )
            return handled ? nil : event
        }
    }

    private func removeMonitor() {
        if let monitor {
            NSEvent.removeMonitor(monitor)
            self.monitor = nil
        }
    }
}

extension View {
    func reviewKeyShortcuts(session: ReviewSessionModel?, onExit: @escaping () -> Void) -> some View {
        modifier(ReviewKeyMonitorModifier(session: session, onExit: onExit))
    }
}

private enum ReviewListFilter: String, CaseIterable, Identifiable {
    case all = "All"
    case open = "Open"
    var id: String { rawValue }
}

private struct SavedReviewsInspector: View {
    let device: DeviceDescriptor
    let mirror: MirrorModel?
    @Environment(AppModel.self) private var model

    var body: some View {
        Group {
            if let selected = model.reviews.selectedReview(for: device.id) {
                SavedReviewDetailView(review: selected, deviceID: device.id, mirror: mirror)
            } else {
                SavedReviewsListView(device: device, mirror: mirror)
            }
        }
        .task(id: device.id) {
            await model.reviews.reloadSavedReviews()
        }
    }
}

/// Master list of saved visual reviews for the selected device: visual cards with marked screen
/// thumbnails, preview text, status chips, quick hover actions (Edit / Copy / Delete), and filter.
private struct SavedReviewsListView: View {
    let device: DeviceDescriptor
    let mirror: MirrorModel?
    @Environment(AppModel.self) private var model
    @Environment(\.theme) private var theme
    @State private var filter: ReviewListFilter = .all

    var body: some View {
        let summaries = model.reviews.reviews(for: device.id)
        let isCapturing = model.reviews.capturingDevices.contains(device.id)
        let visible = filter == .open ? summaries.filter { $0.openNotes > 0 } : summaries

        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 6) {
                Text("Reviews")
                    .font(.headline)
                if !summaries.isEmpty {
                    Text("\(summaries.count)")
                        .font(.caption2.monospacedDigit().weight(.semibold))
                        .foregroundStyle(theme.color(.secondaryText))
                        .padding(.horizontal, 5.5)
                        .padding(.vertical, 1)
                        .background(Capsule().fill(theme.color(.controlFill)))
                }
                Spacer()
                Button {
                    guard let mirror else { return }
                    Task { await model.reviews.startReview(for: mirror) }
                } label: {
                    if isCapturing {
                        ProgressView().controlSize(.small)
                    } else {
                        Label("New", systemImage: "pencil.and.outline")
                    }
                }
                .buttonStyle(.themeProminent)
                .controlSize(.small)
                .disabled(mirror?.canCaptureScreen != true || isCapturing)
                .help("Freeze the screen and start a new review (⇧⌘A)")
            }
            .padding(.horizontal, 12)
            .padding(.top, 10)
            .padding(.bottom, 8)

            if summaries.count > 1 {
                Picker("Filter", selection: $filter) {
                    ForEach(ReviewListFilter.allCases) { option in
                        Text(option.rawValue).tag(option)
                    }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .controlSize(.small)
                .padding(.horizontal, 12)
                .padding(.bottom, 8)
            }

            if summaries.isEmpty {
                ContentUnavailableView {
                    Label("No Reviews Yet", systemImage: "pencil.and.outline")
                } description: {
                    Text("Click New (⇧⌘A) to freeze the screen and mark changes for your agent, or let an agent call request_review.")
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if visible.isEmpty {
                ContentUnavailableView {
                    Label("No Open Reviews", systemImage: "checkmark.seal")
                } description: {
                    Text("All notes across your saved reviews are addressed.")
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 6) {
                        ForEach(visible) { summary in
                            ReviewSummaryCard(
                                summary: summary,
                                canEdit: mirror != nil,
                                onOpen: {
                                    Task { await model.reviews.selectSavedReview(summary.version, for: device.id) }
                                },
                                onEdit: {
                                    Task { _ = await model.reviews.editSavedReview(summary.version, for: device.id) }
                                },
                                onCopy: {
                                    Task { await model.reviews.copyAsPrompt(version: summary.version, mirror: mirror) }
                                },
                                onDelete: {
                                    Task { await model.reviews.deleteSavedReview(summary.version, deviceID: device.id) }
                                }
                            )
                        }
                    }
                    .padding(.horizontal, 12)
                    .padding(.bottom, 16)
                }
            }
        }
    }
}

private struct ReviewSummaryCard: View {
    let summary: ReviewSummaryRecord
    let canEdit: Bool
    let onOpen: () -> Void
    let onEdit: () -> Void
    let onCopy: () -> Void
    let onDelete: () -> Void
    @Environment(\.theme) private var theme
    @State private var isHovering = false

    private var titleText: String {
        if let prompt = summary.prompt?.trimmingCharacters(in: .whitespacesAndNewlines), !prompt.isEmpty {
            return prompt
        }
        if let preview = summary.previewText?.trimmingCharacters(in: .whitespacesAndNewlines), !preview.isEmpty {
            return preview
        }
        return "Review \(summary.id)"
    }

    private var timestamp: String {
        ReviewTimestamp.relative(summary.updatedAt.isEmpty ? summary.createdAt : summary.updatedAt)
    }

    var body: some View {
        Button(action: onOpen) {
            HStack(alignment: .top, spacing: 9) {
                ZStack(alignment: .bottomTrailing) {
                    Group {
                        if let file = summary.firstScreenFile {
                            ReviewThumbnailView(
                                version: summary.version,
                                filename: file,
                                maxPixelSize: 120
                            )
                        } else {
                            ZStack {
                                theme.color(.controlFill)
                                Image(systemName: "photo")
                                    .font(.caption)
                                    .foregroundStyle(theme.color(.secondaryText))
                            }
                        }
                    }
                    .frame(width: 34, height: 60)
                    .clipShape(.rect(cornerRadius: 6, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 6, style: .continuous)
                            .strokeBorder(theme.color(.strongSeparator), lineWidth: 1)
                    }

                    if summary.screenCount > 1 {
                        Text("+\(summary.screenCount - 1)")
                            .font(.system(size: 8.5, weight: .bold).monospacedDigit())
                            .foregroundStyle(theme.color(.onAccent))
                            .padding(.horizontal, 3.5)
                            .padding(.vertical, 0.5)
                            .background(Capsule().fill(theme.color(.accent)))
                            .offset(x: 3, y: 3)
                    }
                }
                .padding(.top, 1)

                VStack(alignment: .leading, spacing: 4) {
                    // Fixed 18pt top row + trailing reserve keeps height 100% constant on hover.
                    HStack(spacing: 4) {
                        Text(summary.id)
                            .font(.caption.monospaced().weight(.semibold))
                            .foregroundStyle(theme.color(.accentText))
                        if !timestamp.isEmpty {
                            Text("·")
                                .font(.caption2)
                                .foregroundStyle(theme.color(.secondaryText))
                            Text(timestamp)
                                .font(.caption2)
                                .foregroundStyle(theme.color(.secondaryText))
                                .lineLimit(1)
                        }
                        Spacer(minLength: 60)
                    }
                    .frame(height: 18)

                    Text(titleText)
                        .font(.callout.weight(.medium))
                        .foregroundStyle(theme.color(.primaryText))
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)

                    HStack(spacing: 5) {
                        ReviewSummaryStatusStrip(summary: summary)
                        Spacer(minLength: 14)
                    }
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 9)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background {
                RoundedRectangle(cornerRadius: 11, style: .continuous)
                    .fill(isHovering ? theme.color(.pressedFill) : theme.color(.hoverFill))
            }
            .overlay {
                RoundedRectangle(cornerRadius: 11, style: .continuous)
                    .strokeBorder(
                        isHovering ? theme.color(.strongSeparator) : .clear,
                        lineWidth: 1
                    )
            }
            .contentShape(.rect(cornerRadius: 11, style: .continuous))
        }
        .buttonStyle(.plain)
        .overlay(alignment: .bottomTrailing) {
            Image(systemName: "chevron.right")
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(theme.color(.secondaryText).opacity(isHovering ? 0.9 : 0.45))
                .padding(.trailing, 10)
                .padding(.bottom, 10)
                .allowsHitTesting(false)
        }
        .overlay(alignment: .topTrailing) {
            HStack(spacing: 2) {
                Button(action: onEdit) {
                    Image(systemName: "pencil")
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(theme.color(.secondaryText))
                        .frame(width: 20, height: 20)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .disabled(!canEdit)
                .opacity(canEdit ? 1 : 0.35)
                .help(canEdit ? "Edit Annotations" : "Boot the device to edit annotations")

                Button(action: onCopy) {
                    Image(systemName: "doc.on.doc")
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(theme.color(.secondaryText))
                        .frame(width: 20, height: 20)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .help("Copy Prompt")

                Button(role: .destructive, action: onDelete) {
                    Image(systemName: "trash")
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(theme.color(.secondaryText))
                        .frame(width: 20, height: 20)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .help("Delete Review")
            }
            .padding(.top, 8)
            .padding(.trailing, 8)
            .opacity(isHovering ? 1 : 0)
            .allowsHitTesting(isHovering)
        }
        .onHover { isHovering = $0 }
        .contextMenu {
            Button("Open Review", action: onOpen)
            Button("Edit Annotations", action: onEdit)
                .disabled(!canEdit)
            Button("Copy Prompt", action: onCopy)
            Divider()
            Button("Delete Review", role: .destructive, action: onDelete)
        }
    }
}

private struct ReviewSummaryStatusStrip: View {
    let summary: ReviewSummaryRecord
    @Environment(\.theme) private var theme

    var body: some View {
        if summary.outcome == .approved && summary.noteCount == 0 {
            statusChip("Approved", color: theme.color(.success))
        } else if summary.noteCount == 0 {
            statusChip("No notes", color: theme.color(.secondaryText))
        } else {
            if summary.openNotes > 0 {
                statusChip("\(summary.openNotes) open", color: theme.color(.warning))
            }
            if summary.resolvedNotes > 0 {
                statusChip("\(summary.resolvedNotes) to check", color: theme.color(.accentText))
            }
            if summary.openNotes == 0 && summary.resolvedNotes == 0 && summary.acceptedNotes > 0 {
                statusChip("Accepted", color: theme.color(.success))
            }
            if summary.noteCount != summary.openNotes || summary.resolvedNotes > 0 || summary.acceptedNotes > 0 {
                Text("\(summary.noteCount) total")
                    .font(.caption2)
                    .foregroundStyle(theme.color(.secondaryText))
            }
        }
    }

    private func statusChip(_ label: String, color: Color) -> some View {
        Text(label)
            .font(.system(size: 9.5, weight: .semibold))
            .foregroundStyle(color)
            .padding(.horizontal, 5)
            .padding(.vertical, 1)
            .background(RoundedRectangle(cornerRadius: 4).fill(color.opacity(0.16)))
    }
}

private struct SavedReviewDetailView: View {
    let review: ReviewRecord
    let deviceID: DeviceID
    let mirror: MirrorModel?
    @Environment(AppModel.self) private var model
    @Environment(\.theme) private var theme
    @State private var copied = false

    private func triggerCopyPrompt() {
        Task {
            await model.reviews.copyAsPrompt(version: review.version, mirror: mirror)
            copied = true
            try? await Task.sleep(for: .milliseconds(1600))
            copied = false
        }
    }

    var body: some View {
        let canEdit = mirror != nil && !review.screens.isEmpty
        let timestamp = ReviewTimestamp.relative(review.updatedAt.isEmpty ? review.createdAt : review.updatedAt)
        let resolved = review.resolvedNoteCount + review.acceptedNoteCount
        let statusLine = review.notes.isEmpty && review.outcome == .approved
            ? "Approved"
            : "\(resolved)/\(review.notes.count) addressed"

        VStack(alignment: .leading, spacing: 0) {
            // Native Tether detail header bar: Back on left; Edit and Delete cleanly separated on right.
            HStack(spacing: 8) {
                Button {
                    model.reviews.clearSelectedReview(for: deviceID)
                } label: {
                    Label("Reviews", systemImage: "chevron.left")
                }
                .buttonStyle(.borderless)
                .help("Back to all reviews")

                Spacer(minLength: 4)

                Button {
                    model.reviews.editSavedReview(review, for: deviceID)
                } label: {
                    Label("Edit", systemImage: "pencil")
                }
                .disabled(!canEdit)
                .help(canEdit ? "Reopen this review on the mirror to edit annotations" : "Boot the device to edit annotations")

                Button(role: .destructive) {
                    Task { await model.reviews.deleteSavedReview(review.version, deviceID: deviceID) }
                } label: {
                    Image(systemName: "trash")
                        .frame(width: 22, height: 22)
                        .contentShape(.rect)
                }
                .buttonStyle(.borderless)
                .foregroundStyle(.theme.secondaryText)
                .help("Delete Review")
            }
            .controlSize(.small)
            .padding(.horizontal, 10)
            .padding(.top, 10)
            .padding(.bottom, 8)

            Divider()

            ScrollView {
                VStack(alignment: .leading, spacing: 8) {
                    InspectorCard {
                        if review.screens.count == 1, let screen = review.screens.first {
                            HStack(alignment: .top, spacing: 10) {
                                SavedScreenPreviewButton(
                                    version: review.version,
                                    screen: screen,
                                    noteCount: review.notes.filter { $0.screenIndex == screen.index }.count,
                                    canEdit: canEdit,
                                    showsCaption: false
                                ) {
                                    model.reviews.editSavedReview(
                                        review,
                                        for: deviceID,
                                        initialScreenIndex: screen.index
                                    )
                                }

                                VStack(alignment: .leading, spacing: 4) {
                                    HStack(alignment: .firstTextBaseline, spacing: 5) {
                                        Text("Review \(review.id)")
                                            .font(.callout.weight(.semibold))
                                        if !timestamp.isEmpty {
                                            Text("· \(timestamp)")
                                                .font(.caption2)
                                                .foregroundStyle(.theme.secondaryText)
                                                .lineLimit(1)
                                        }
                                    }

                                    Text(statusLine)
                                        .font(.caption)
                                        .foregroundStyle(.theme.secondaryText)

                                    if let prompt = review.prompt, !prompt.isEmpty {
                                        Text("“\(prompt)”")
                                            .font(.caption)
                                            .foregroundStyle(.theme.secondaryText)
                                            .lineLimit(2)
                                            .fixedSize(horizontal: false, vertical: true)
                                    }

                                    Spacer(minLength: 4)

                                    copyPromptButton
                                }
                                .frame(maxWidth: .infinity, minHeight: 92, alignment: .leading)
                            }
                            .padding(.vertical, 9)
                        } else {
                            VStack(alignment: .leading, spacing: 8) {
                                HStack(alignment: .firstTextBaseline, spacing: 6) {
                                    Text("Review \(review.id)")
                                        .font(.callout.weight(.semibold))
                                    if !timestamp.isEmpty {
                                        Text(timestamp)
                                            .font(.caption2)
                                            .foregroundStyle(.theme.secondaryText)
                                    }
                                    Spacer()
                                    Text(statusLine)
                                        .font(.caption)
                                        .foregroundStyle(.theme.secondaryText)
                                }
                                if let prompt = review.prompt, !prompt.isEmpty {
                                    Text("“\(prompt)”")
                                        .font(.caption)
                                        .foregroundStyle(.theme.secondaryText)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                                if !review.screens.isEmpty {
                                    ScrollView(.horizontal, showsIndicators: false) {
                                        HStack(spacing: 8) {
                                            ForEach(review.screens) { screen in
                                                SavedScreenPreviewButton(
                                                    version: review.version,
                                                    screen: screen,
                                                    noteCount: review.notes.filter { $0.screenIndex == screen.index }.count,
                                                    canEdit: canEdit
                                                ) {
                                                    model.reviews.editSavedReview(
                                                        review,
                                                        for: deviceID,
                                                        initialScreenIndex: screen.index
                                                    )
                                                }
                                            }
                                        }
                                        .padding(.vertical, 2)
                                    }
                                }
                                copyPromptButton
                            }
                            .padding(.vertical, 9)
                        }
                    }

                    if review.notes.isEmpty {
                        InspectorCard {
                            Text(review.outcome == .approved ? "Approved with no notes." : "No notes recorded.")
                                .font(.callout)
                                .foregroundStyle(.theme.secondaryText)
                                .padding(.vertical, 10)
                        }
                    } else {
                        ForEach(review.notes) { note in
                            SavedNoteCard(
                                version: review.version,
                                note: note,
                                deviceID: deviceID,
                                canEdit: canEdit,
                                onEdit: {
                                    model.reviews.editSavedReview(
                                        review,
                                        for: deviceID,
                                        initialNoteNumber: note.number
                                    )
                                }
                            )
                        }
                    }
                }
                .padding(.horizontal, 12)
                .padding(.top, 10)
                .padding(.bottom, 16)
            }
        }
    }

    private var copyPromptButton: some View {
        Button(action: triggerCopyPrompt) {
            Label(copied ? "Copied" : "Copy Prompt", systemImage: copied ? "checkmark" : "doc.on.doc")
                .foregroundStyle(copied ? theme.color(.success) : theme.color(.primaryText))
        }
        .controlSize(.small)
        .help("Copy review as Markdown prompt for Claude Code, T3, or Cursor")
    }
}

private struct SavedScreenPreviewButton: View {
    let version: ReviewVersion
    let screen: ReviewScreen
    let noteCount: Int
    let canEdit: Bool
    var showsCaption: Bool = true
    let action: () -> Void
    @Environment(\.theme) private var theme
    @State private var isHovering = false

    var body: some View {
        Button(action: action) {
            VStack(spacing: 3) {
                ZStack {
                    ReviewThumbnailView(
                        version: version,
                        filename: screen.markedImageFile ?? screen.imageFile,
                        maxPixelSize: 200
                    )
                    .frame(width: 52, height: 92)
                    .clipShape(.rect(cornerRadius: 7, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 7, style: .continuous)
                            .strokeBorder(
                                isHovering && canEdit ? theme.color(.accent) : theme.color(.strongSeparator),
                                lineWidth: isHovering && canEdit ? 1.5 : 1
                            )
                    }

                    if canEdit {
                        ZStack {
                            RoundedRectangle(cornerRadius: 7, style: .continuous)
                                .fill(.black.opacity(0.45))
                            Label("Edit", systemImage: "pencil")
                                .font(.system(size: 9.5, weight: .semibold))
                                .foregroundStyle(.white)
                                .labelStyle(.titleAndIcon)
                        }
                        .frame(width: 52, height: 92)
                        .opacity(isHovering ? 1 : 0)
                    }
                }

                if showsCaption {
                    Text(noteCount > 0 ? "Screen \(screen.index) · \(noteCount)" : "Screen \(screen.index)")
                        .font(.system(size: 9.5))
                        .foregroundStyle(theme.color(.secondaryText))
                        .lineLimit(1)
                }
            }
        }
        .buttonStyle(.plain)
        .disabled(!canEdit)
        .onHover { isHovering = $0 }
        .help(canEdit ? "Click to edit annotations on Screen \(screen.index)" : "Screen \(screen.index)")
    }
}

/// One saved note card with Before/After cropped images when resolved, Accept / Reopen actions,
/// and a zero-jitter hover Edit button to jump straight into editing that note on the mirror.
private struct SavedNoteCard: View {
    let version: ReviewVersion
    let note: ReviewNote
    let deviceID: DeviceID
    let canEdit: Bool
    let onEdit: () -> Void
    @Environment(AppModel.self) private var model
    @Environment(\.theme) private var theme
    @State private var isReopening = false
    @State private var reopenComment = ""
    @State private var isHovering = false

    var body: some View {
        InspectorCard {
            VStack(alignment: .leading, spacing: 6) {
                HStack(alignment: .top, spacing: 8) {
                    NoteNumberBadge(number: note.number, color: note.shapes.first?.color ?? ReviewAnnotationShape.defaultColor)
                        .padding(.top, 1)
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(spacing: 5) {
                            NoteKindPill(kind: note.kind)
                            NoteStatusPill(status: note.status)
                            Spacer(minLength: 24)
                        }
                        .frame(height: 18)
                        if !note.text.isEmpty {
                            Text(note.text)
                                .font(.callout)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        if !note.elements.isEmpty {
                            FlowChipStack(elements: note.elements, onRemove: nil)
                        }
                    }
                    Spacer(minLength: 0)
                }

                if let resolution = note.resolution {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("\(resolution.resolvedBy ?? "Agent"): \(resolution.summary)")
                            .font(.caption)
                            .foregroundStyle(.theme.secondaryText)
                            .fixedSize(horizontal: false, vertical: true)

                        // Before / After crops side by side when available.
                        if note.cropFile != nil || resolution.afterCropFile != nil {
                            HStack(alignment: .top, spacing: 6) {
                                if let before = note.cropFile {
                                    CropPreviewTile(
                                        label: "Before",
                                        version: version,
                                        filename: before
                                    )
                                }
                                if let after = resolution.afterCropFile {
                                    Image(systemName: "arrow.right")
                                        .font(.caption2)
                                        .foregroundStyle(.theme.secondaryText)
                                        .padding(.top, 24)
                                    CropPreviewTile(
                                        label: "After",
                                        version: version,
                                        filename: after
                                    )
                                }
                            }
                            .padding(.top, 2)
                        }
                    }
                    .padding(.leading, 25)
                }

                if note.status == .resolved || note.status == .needsUser {
                    if isReopening {
                        VStack(alignment: .leading, spacing: 6) {
                            TextField("What still needs fixing?", text: $reopenComment)
                                .textFieldStyle(.roundedBorder)
                                .controlSize(.small)
                            HStack {
                                Button("Cancel") {
                                    isReopening = false
                                    reopenComment = ""
                                }
                                .controlSize(.small)
                                Spacer()
                                Button("Reopen") {
                                    let comment = reopenComment
                                    isReopening = false
                                    reopenComment = ""
                                    Task {
                                        await model.reviews.reopenNote(
                                            version: version, note: note.number, comment: comment, deviceID: deviceID
                                        )
                                    }
                                }
                                .buttonStyle(.themeProminent)
                                .controlSize(.small)
                            }
                        }
                        .padding(.leading, 25)
                    } else {
                        HStack(spacing: 6) {
                            Spacer()
                            Button("Reopen…") { isReopening = true }
                                .controlSize(.small)
                            Button(note.status == .needsUser ? "I’m Done" : "Accept") {
                                Task {
                                    await model.reviews.acceptNote(
                                        version: version, note: note.number, deviceID: deviceID
                                    )
                                }
                            }
                            .buttonStyle(.themeProminent)
                            .controlSize(.small)
                        }
                    }
                }
            }
            .padding(.vertical, 9)
        }
        .overlay(alignment: .topTrailing) {
            if canEdit {
                Button(action: onEdit) {
                    Image(systemName: "pencil")
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(theme.color(.secondaryText))
                        .frame(width: 22, height: 22)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .padding(.top, 7)
                .padding(.trailing, 8)
                .opacity(isHovering ? 1 : 0)
                .allowsHitTesting(isHovering)
                .help("Edit Note #\(note.number) on Mirror")
            }
        }
        .onHover { isHovering = $0 }
    }
}

private struct CropPreviewTile: View {
    let label: String
    let version: ReviewVersion
    let filename: String
    @Environment(\.theme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label)
                .font(.caption2)
                .foregroundStyle(.theme.secondaryText)
            ReviewThumbnailView(
                version: version,
                filename: filename,
                maxPixelSize: 240,
                contentMode: .fit
            )
            .frame(maxWidth: 100, maxHeight: 72)
            .clipShape(.rect(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(theme.color(.strongSeparator)))
        }
    }
}

/// A reused review number or a second save within the same second gets a fresh thumbnail.
private struct ReviewThumbnailView: View {
    let version: ReviewVersion
    let filename: String
    let maxPixelSize: Int
    var contentMode: ContentMode = .fill
    @Environment(AppModel.self) private var model
    @Environment(\.theme) private var theme
    private struct Key: Hashable {
        let version: ReviewVersion
        let filename: String
        let maxPixelSize: Int
    }
    @State private var thumbnail: (key: Key, image: NSImage)?

    var body: some View {
        let key = Key(version: version, filename: filename, maxPixelSize: maxPixelSize)
        Group {
            if let thumbnail, thumbnail.key == key {
                Image(nsImage: thumbnail.image)
                    .resizable()
                    .aspectRatio(contentMode: contentMode)
            } else {
                ZStack {
                    theme.color(.controlFill)
                    Image(systemName: "photo")
                        .font(.caption)
                        .foregroundStyle(theme.color(.secondaryText))
                }
            }
        }
        .task(id: key) {
            guard !Task.isCancelled else { return }
            thumbnail = Self.decodeThumbnail(
                data: model.reviews.imageData(version: version, filename: filename),
                maxPixelSize: maxPixelSize
            ).map { (key, $0) }
        }
    }

    private static func decodeThumbnail(data: Data?, maxPixelSize: Int) -> NSImage? {
        guard let data, !data.isEmpty,
              let source = CGImageSourceCreateWithData(data as CFData, nil)
        else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceThumbnailMaxPixelSize: maxPixelSize,
            kCGImageSourceCreateThumbnailWithTransform: true,
        ]
        guard let cgImage = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
            return NSImage(data: data)
        }
        return NSImage(cgImage: cgImage, size: NSSize(width: cgImage.width, height: cgImage.height))
    }
}

private enum ReviewTimestamp {
    private static let withFraction = Date.ISO8601FormatStyle(includingFractionalSeconds: true)
    private static let withoutFraction = Date.ISO8601FormatStyle(includingFractionalSeconds: false)

    static func relative(_ iso: String) -> String {
        guard !iso.isEmpty,
              let date = (try? withFraction.parse(iso)) ?? (try? withoutFraction.parse(iso))
        else { return "" }
        let delta = Date().timeIntervalSince(date)
        if delta < 45 { return "Just now" }
        if delta < 3600 { return "\(Int(delta / 60))m ago" }
        if delta < 86_400 { return "\(Int(delta / 3600))h ago" }
        return date.formatted(.dateTime.month(.abbreviated).day())
    }
}

// MARK: Shared small UI components

struct NoteNumberBadge: View {
    let number: Int
    var color: String = ReviewAnnotationShape.defaultColor

    var body: some View {
        Text("\(number)")
            .font(.system(size: 10, weight: .bold))
            .foregroundStyle(.white)
            .frame(width: 17, height: 17)
            .background(Circle().fill(Color(nsColor: ReviewColorPreset.nsColor(for: color))))
    }
}

struct NoteKindPill: View {
    let kind: ReviewNoteKind
    @Environment(\.theme) private var theme

    private var tint: Color {
        switch kind {
        case .bug: theme.color(.error)
        case .change: theme.color(.warning)
        case .question: theme.color(.accentText)
        }
    }

    var body: some View {
        Text(kind.title)
            .font(.system(size: 9.5, weight: .semibold))
            .foregroundStyle(tint)
            .padding(.horizontal, 5)
            .padding(.vertical, 1)
            .background(RoundedRectangle(cornerRadius: 4).fill(tint.opacity(0.16)))
    }
}

struct NoteStatusPill: View {
    let status: ReviewNoteStatus
    @Environment(\.theme) private var theme

    var body: some View {
        let (label, color): (String, Color) = switch status {
        case .open: ("Open", theme.color(.secondaryText))
        case .resolved: ("To check", theme.color(.accentText))
        case .accepted: ("Accepted", theme.color(.success))
        case .needsUser: ("Needs you", theme.color(.warning))
        }
        Text(label)
            .font(.system(size: 9.5, weight: .semibold))
            .foregroundStyle(color)
            .padding(.horizontal, 5)
            .padding(.vertical, 1)
            .background(RoundedRectangle(cornerRadius: 4).fill(color.opacity(0.16)))
    }
}

private struct FlowChipStack: View {
    let elements: [ReviewElementAnchor]
    let onRemove: ((String) -> Void)?
    @Environment(\.theme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            ForEach(elements) { element in
                HStack(spacing: 4) {
                    Text(element.chipTitle)
                        .font(.system(size: 9.5, design: .monospaced))
                        .foregroundStyle(theme.color(.primaryText))
                        .lineLimit(1)
                        .truncationMode(.tail)
                    if let onRemove {
                        Button {
                            onRemove(element.id)
                        } label: {
                            Image(systemName: "xmark")
                                .font(.system(size: 8, weight: .bold))
                                .foregroundStyle(theme.color(.secondaryText))
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.horizontal, 5)
                .padding(.vertical, 2)
                .background(RoundedRectangle(cornerRadius: 4).fill(theme.color(.controlFill)))
            }
        }
    }
}

private struct ContextToggleGrid: View {
    @Binding var options: ReviewContextOptions

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                toggleChip("Screenshot", isOn: $options.includeScreenshot)
                toggleChip("Crops", isOn: $options.includeCrops)
                toggleChip("Elements", isOn: $options.includeElements)
            }
            HStack(spacing: 6) {
                toggleChip("Network 10 s", isOn: $options.includeNetwork)
                toggleChip("Logs", isOn: $options.includeLogs)
            }
        }
    }

    private func toggleChip(_ title: String, isOn: Binding<Bool>) -> some View {
        Toggle(isOn: isOn) {
            Text(title)
                .font(.caption2)
        }
        .toggleStyle(.checkbox)
        .controlSize(.mini)
    }
}
