// Notes Demo: a small made-up iOS app for the landing page's video, where an agent signs in
// through Tether and the notes list appears. Nothing in it is real: no network, no storage, and
// any non-empty email and password sign in. `build.sh` compiles it without an Xcode project.
//
// Launch it with `-SignedIn YES` to start on the notes. On a wide screen (an iPad, or an iPhone
// Duo's open inner screen) the notes list becomes a sidebar beside the open note.

import SwiftUI

@main
struct NotesDemoApp: App {
    var body: some Scene {
        WindowGroup {
            RootView()
        }
    }
}

struct RootView: View {
    @State private var isSignedIn = UserDefaults.standard.bool(forKey: "SignedIn")

    var body: some View {
        ZStack {
            if isSignedIn {
                NotesListView()
                    .transition(.move(edge: .trailing).combined(with: .opacity))
            } else {
                SignInView {
                    withAnimation(.smooth(duration: 0.45)) { isSignedIn = true }
                }
                .transition(.move(edge: .leading).combined(with: .opacity))
            }
        }
        .tint(.orange)
    }
}

// MARK: - Sign in

struct SignInView: View {
    var onSignIn: () -> Void

    @State private var email = ""
    @State private var password = ""
    @State private var isSigningIn = false
    @FocusState private var focus: Field?

    private enum Field { case email, password }

    private var canSignIn: Bool {
        !email.trimmingCharacters(in: .whitespaces).isEmpty && !password.isEmpty && !isSigningIn
    }

    var body: some View {
        ScrollView {
            VStack(spacing: 28) {
                header
                fields
                VStack(spacing: 16) {
                    Button(action: signIn) {
                        ZStack {
                            Text("Sign In").opacity(isSigningIn ? 0 : 1)
                            if isSigningIn { ProgressView().tint(.white) }
                        }
                        .font(.headline)
                        .frame(maxWidth: .infinity, minHeight: 30)
                    }
                    .buttonStyle(.borderedProminent)
                    .buttonBorderShape(.capsule)
                    .controlSize(.large)
                    .disabled(!canSignIn)
                    .accessibilityLabel("Sign In")

                    Button("Forgot password?") {}
                        .font(.subheadline)
                }
            }
            .padding(.horizontal, 28)
            .padding(.top, 72)
            .padding(.bottom, 24)
        }
        .scrollBounceBehavior(.basedOnSize)
        .background(Color(.systemGroupedBackground))
    }

    private var header: some View {
        VStack(spacing: 14) {
            Image(systemName: "note.text")
                .font(.system(size: 38, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: 76, height: 76)
                .background(
                    LinearGradient(colors: [.yellow, .orange], startPoint: .top, endPoint: .bottom),
                    in: .rect(cornerRadius: 18, style: .continuous)
                )
                .shadow(color: .orange.opacity(0.25), radius: 10, y: 4)
                .accessibilityHidden(true)
            VStack(spacing: 6) {
                Text("Welcome back")
                    .font(.largeTitle.bold())
                Text("Sign in to sync your notes")
                    .font(.body)
                    .foregroundStyle(.secondary)
            }
        }
    }

    private var fields: some View {
        VStack(spacing: 0) {
            TextField("Email", text: $email)
                .textContentType(.emailAddress)
                .keyboardType(.emailAddress)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.next)
                .focused($focus, equals: .email)
                .onSubmit { focus = .password }
                .padding(.horizontal, 16)
                .frame(minHeight: 50)
                .accessibilityLabel("Email")
            Divider().padding(.leading, 16)
            SecureField("Password", text: $password)
                .textContentType(.password)
                .submitLabel(.go)
                .focused($focus, equals: .password)
                .onSubmit(signIn)
                .padding(.horizontal, 16)
                .frame(minHeight: 50)
                .accessibilityLabel("Password")
        }
        .background(Color(.secondarySystemGroupedBackground), in: .rect(cornerRadius: 14, style: .continuous))
    }

    private func signIn() {
        guard canSignIn else { return }
        focus = nil
        isSigningIn = true
        Task {
            try? await Task.sleep(for: .milliseconds(700))
            onSignIn()
        }
    }
}

// MARK: - Notes

struct Note: Identifiable, Hashable {
    let id: Int
    var title: String
    var preview: String
    var date: String
    var body: String
}

enum SampleNotes {
    static let pinned = [
        Note(id: 1, title: "Groceries", preview: "Oat milk, lemons, basil, sourdough", date: "9:41 AM",
             body: "Oat milk\nLemons\nBasil\nSourdough\nTomatoes for Sunday\nCoffee beans"),
    ]
    static let recent = [
        Note(id: 2, title: "Trip ideas", preview: "Lisbon in spring, take the coast train", date: "Yesterday",
             body: "Lisbon in spring: take the coast train to Cascais, sunset at the viewpoint, pastries in Belém.\n\nPorto for two days after, then home."),
        Note(id: 3, title: "Book club", preview: "Chapters 4–6 for Thursday", date: "Monday",
             body: "Chapters 4–6 for Thursday.\n\nQuestions: why does the narrator leave the city? What changes after the storm?"),
        Note(id: 4, title: "Meeting notes", preview: "Ship the onboarding flow by Friday", date: "Sunday",
             body: "Ship the onboarding flow by Friday.\n\n• Final copy for the welcome screen\n• Test on the small phones\n• Release notes draft"),
        Note(id: 5, title: "Weekend plans", preview: "Farmers market, then the long hike", date: "Saturday",
             body: "Farmers market in the morning, then the long hike up to the lake. Pack lunch and a jacket."),
        Note(id: 6, title: "Gift ideas", preview: "Watercolor set, a good teapot", date: "11/28/26",
             body: "Watercolor set\nA good teapot\nThe hiking guide with the blue cover"),
    ]
    static var all: [Note] { pinned + recent }
}

struct NotesListView: View {
    @State private var search = ""
    @State private var selection: Note.ID?
    @State private var columns = NavigationSplitViewVisibility.all

    var body: some View {
        NavigationSplitView(columnVisibility: $columns) {
            List(selection: $selection) {
                Section("Pinned") {
                    ForEach(SampleNotes.pinned) { NoteRow(note: $0).tag($0.id) }
                }
                Section("Previous 7 Days") {
                    ForEach(SampleNotes.recent) { NoteRow(note: $0).tag($0.id) }
                }
            }
            .listStyle(.insetGrouped)
            .navigationTitle("Notes")
            .searchable(text: $search)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("More", systemImage: "ellipsis") {}
                }
                ToolbarSpacer(.flexible, placement: .bottomBar)
                ToolbarItem(placement: .status) {
                    Text("\(SampleNotes.all.count) Notes")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize()
                }
                ToolbarSpacer(.flexible, placement: .bottomBar)
                ToolbarItem(placement: .bottomBar) {
                    Button("New Note", systemImage: "square.and.pencil") {}
                }
            }
        } detail: {
            if let note = SampleNotes.all.first(where: { $0.id == selection }) {
                NoteDetailView(note: note)
            } else {
                ContentUnavailableView("No Note Selected", systemImage: "note.text",
                                       description: Text("Choose a note from the list."))
            }
        }
        .navigationSplitViewStyle(.balanced)
    }
}

struct NoteRow: View {
    var note: Note

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(note.title)
                .font(.headline)
            HStack(spacing: 6) {
                Text(note.date)
                Text(note.preview)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            .font(.subheadline)
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
    }
}

struct NoteDetailView: View {
    var note: Note

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Text(note.date)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity)
                Text(note.title)
                    .font(.title.bold())
                Text(note.body)
                    .font(.body)
                    .lineSpacing(4)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button("Share", systemImage: "square.and.arrow.up") {}
            }
        }
    }
}
