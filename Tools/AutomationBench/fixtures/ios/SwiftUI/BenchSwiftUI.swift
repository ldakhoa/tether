import SwiftUI

/// The benchmark fixture in SwiftUI: a scroll view of group boxes, a navigation stack, lists, a
/// sheet and a text field. See `Tools/AutomationBench/README.md` for the contract every fixture
/// shares (control identifiers, strings and the event log).
@main
struct BenchSwiftUIApp: App {
    init() { BenchLog.launch() }
    var body: some Scene {
        WindowGroup { RootView() }
    }
}

@MainActor
final class Model: ObservableObject {
    @Published var status = "Ready"
    @Published var flag = false
    @Published var slideRight = false
    @Published var sheetOpen = false
    @Published var note = ""
    @Published var path: [Route] = []
    @Published var listStatus = "No row picked"
    @Published var dupStatus = "No edit"
    @Published var orderStatus = "Not picked"
    @Published var order = Bench.names
    private var laterCount = 0
    private var movedCount = 0

    func applyNow() {
        let n = BenchLog.tap("btn_now")
        status = Bench.now(n)
        BenchLog.state("btn_now", ["status": status])
    }

    func applyLater() {
        let n = BenchLog.tap("btn_later")
        laterCount = n
        DispatchQueue.main.asyncAfter(deadline: .now() + Bench.delayedUpdate) { [self] in
            status = Bench.later(n)
            BenchLog.state("btn_later", ["status": status])
        }
    }

    func setFlag(_ on: Bool) {
        BenchLog.tap("sw_flag")
        status = Bench.flag(on)
        BenchLog.state("sw_flag", ["status": status, "value": on])
    }

    func slide() {
        let n = BenchLog.tap("btn_moving")
        movedCount = n
        withAnimation(.easeInOut(duration: 0.3)) { slideRight.toggle() }
        status = Bench.moved(n)
        BenchLog.state("btn_moving", ["status": status, "right": slideRight])
    }

    func pickRow(_ i: Int) {
        BenchLog.tap("row_\(i)")
        listStatus = Bench.pickedRow(i)
        BenchLog.state("row_\(i)", ["status": listStatus])
    }

    func edit(_ k: Int) {
        BenchLog.tap("dup_\(k)")
        dupStatus = Bench.edited(k)
        BenchLog.state("dup_\(k)", ["status": dupStatus])
    }

    func reverse() {
        BenchLog.tap("btn_shuffle")
        order.reverse()
        BenchLog.state("btn_shuffle", ["order": order])
    }

    func pickItem(_ name: String) {
        BenchLog.tap("item_\(name)")
        orderStatus = Bench.picked(name)
        BenchLog.state("item_\(name)", ["status": orderStatus, "order": order])
    }

    func finishSheet() {
        BenchLog.tap("btn_sheet_done")
        sheetOpen = false
        status = Bench.note(note)
        BenchLog.state("btn_sheet_done", ["status": status])
        BenchLog.screen("home")
    }
}

enum Route: Hashable { case details, list, dups, reorder, tabs, bottomBar }

struct RootView: View {
    @StateObject private var model = Model()

    var body: some View {
        NavigationStack(path: $model.path) {
            ScrollView {
                VStack(spacing: 14) {
                    GroupBox("Status") {
                        VStack(alignment: .leading) {
                            Text(model.status).accessibilityIdentifier("status")
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                    GroupBox("Actions") {
                        VStack(spacing: 8) {
                            HStack {
                                Button("Apply now") { model.applyNow() }
                                    .accessibilityIdentifier("btn_now")
                                Spacer()
                                Button("Apply later") { model.applyLater() }
                                    .accessibilityIdentifier("btn_later")
                            }
                            Toggle("Notifications", isOn: Binding(get: { model.flag }, set: { model.flag = $0; model.setFlag($0) }))
                                .accessibilityIdentifier("sw_flag")
                            Button("Slide") { model.slide() }
                                .accessibilityIdentifier("btn_moving")
                                .frame(maxWidth: .infinity, alignment: model.slideRight ? .trailing : .leading)
                        }
                    }
                    GroupBox("Screens") {
                        VStack(alignment: .leading, spacing: 8) {
                            NavButton("Open details", id: "nav_details") { go(.details, "details") }
                            NavButton("Open list", id: "nav_list") { go(.list, "list") }
                            NavButton("Duplicates", id: "nav_dups") { go(.dups, "dups") }
                            NavButton("Reorder", id: "nav_reorder") { go(.reorder, "reorder") }
                            NavButton("Tab bar", id: "nav_tabs") { go(.tabs, "tabs") }
                            NavButton("Bottom toolbar", id: "nav_bottom_bar") { go(.bottomBar, "bottom_bar") }
                            NavButton("Open sheet", id: "btn_sheet") {
                                BenchLog.tap("btn_sheet")
                                model.note = ""
                                model.sheetOpen = true
                                BenchLog.screen("sheet")
                            }
                        }
                    }
                }
                .padding()
            }
            .navigationTitle("Bench")
            .navigationDestination(for: Route.self) { route in
                switch route {
                case .details: DetailsView(model: model)
                case .list: ListView(model: model)
                case .dups: DupsView(model: model)
                case .reorder: ReorderView(model: model)
                case .tabs: TabsView()
                case .bottomBar: BottomBarView()
                }
            }
        }
        .sheet(isPresented: $model.sheetOpen) { SheetView(model: model) }
    }

    private func go(_ route: Route, _ name: String) {
        BenchLog.tap("nav_\(name)")
        model.path.append(route)
        BenchLog.screen(name)
    }
}

struct NavButton: View {
    let title: String
    let id: String
    let action: () -> Void
    init(_ title: String, id: String, action: @escaping () -> Void) {
        self.title = title; self.id = id; self.action = action
    }
    var body: some View {
        Button(title, action: action).accessibilityIdentifier(id)
    }
}

struct DetailsView: View {
    @ObservedObject var model: Model
    var body: some View {
        VStack(spacing: 16) {
            Text("Details").font(.title).accessibilityIdentifier("detail_title")
            Text("Detail 1").accessibilityIdentifier("detail_value")
            Button("Close details") {
                BenchLog.tap("btn_detail_back")
                model.path.removeAll()
                BenchLog.screen("home")
            }.accessibilityIdentifier("btn_detail_back")
            Spacer()
        }
        .padding()
        .navigationTitle("Details")
    }
}

struct ListView: View {
    @ObservedObject var model: Model
    var body: some View {
        VStack {
            Text(model.listStatus).accessibilityIdentifier("list_status")
            Button("Close list") {
                BenchLog.tap("btn_list_back")
                model.path.removeAll()
                BenchLog.screen("home")
            }.accessibilityIdentifier("btn_list_back")
            List(0..<Bench.rowCount, id: \.self) { i in
                Button(Bench.row(i)) { model.pickRow(i) }
                    .accessibilityIdentifier("row_\(i)")
            }
            .accessibilityIdentifier("list")
        }
        .navigationTitle("Long list")
    }
}

struct DupsView: View {
    @ObservedObject var model: Model
    var body: some View {
        VStack {
            Text(model.dupStatus).accessibilityIdentifier("dup_status")
            List(0..<3, id: \.self) { k in
                HStack {
                    Text("Item \(["A", "B", "C"][k])")
                    Spacer()
                    Button("Edit") { model.edit(k) }
                        .buttonStyle(.borderless)
                        .accessibilityIdentifier("dup_\(k)")
                }
            }
            Button("Close duplicates") {
                BenchLog.tap("btn_dups_back")
                model.path.removeAll()
                BenchLog.screen("home")
            }.accessibilityIdentifier("btn_dups_back")
        }
        .navigationTitle("Duplicates")
    }
}

struct ReorderView: View {
    @ObservedObject var model: Model
    var body: some View {
        VStack(spacing: 12) {
            Text(model.orderStatus).accessibilityIdentifier("order_status")
            ForEach(model.order, id: \.self) { name in
                Button(name) { model.pickItem(name) }
                    .accessibilityIdentifier("item_\(name)")
            }
            Button("Reverse order") { model.reverse() }
                .accessibilityIdentifier("btn_shuffle")
            Button("Close reorder") {
                BenchLog.tap("btn_reorder_back")
                model.path.removeAll()
                BenchLog.screen("home")
            }.accessibilityIdentifier("btn_reorder_back")
            Spacer()
        }
        .padding()
        .navigationTitle("Reorder")
    }
}

struct SheetView: View {
    @ObservedObject var model: Model
    @FocusState private var focused: Bool
    var body: some View {
        VStack(spacing: 16) {
            Text("Add a note").font(.headline)
            // Logged in the setter: an onChange would run after the sheet is gone when Done follows fast.
            TextField("Note", text: Binding(get: { model.note }, set: { text in
                model.note = text
                BenchLog.state("sheet_field", ["text": text])
            }))
                .textFieldStyle(.roundedBorder)
                .focused($focused)
                .accessibilityIdentifier("sheet_field")
            Text(Bench.typed(model.note)).accessibilityIdentifier("sheet_echo")
            Button("Done") { model.finishSheet() }
                .accessibilityIdentifier("btn_sheet_done")
            Spacer()
        }
        .padding()
        .presentationDetents([.medium])
    }
}

/// Rows that scroll under a tab bar. Not part of the timed contract: it shows what a read of the
/// screen finds in a bar drawn over content.
struct TabsView: View {
    var body: some View {
        TabView {
            Tab("Rows", systemImage: "list.bullet") {
                List(0..<60, id: \.self) { i in
                    Button("Tab row \(i)") {}.accessibilityIdentifier("tab_row_\(i)")
                }
            }
            Tab("Other", systemImage: "square") {
                Text("Other tab")
            }
        }
        .navigationTitle("Tab bar")
    }
}

/// Rows that scroll under a bottom toolbar, as `TabsView` does under a tab bar.
struct BottomBarView: View {
    var body: some View {
        List(0..<60, id: \.self) { i in
            Button("Bar row \(i)") {}.accessibilityIdentifier("bar_row_\(i)")
        }
        .navigationTitle("Bottom toolbar")
        .toolbar {
            ToolbarItemGroup(placement: .bottomBar) {
                Button("Archive") {}.accessibilityIdentifier("bar_archive")
                Spacer()
                Button("Share") {}.accessibilityIdentifier("bar_share")
            }
        }
    }
}
