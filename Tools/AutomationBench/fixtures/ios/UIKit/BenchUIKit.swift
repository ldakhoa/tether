import UIKit

/// The benchmark fixture in UIKit: a navigation controller, a scroll view of nested stack views,
/// the action controls in a child view controller, and table views for the long and duplicate
/// lists. See `Tools/AutomationBench/README.md` for the contract every fixture shares.
@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        BenchLog.launch()
        return true
    }
}

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(
        _ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions
    ) {
        guard let windowScene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: windowScene)
        window.rootViewController = UINavigationController(rootViewController: HomeController())
        window.makeKeyAndVisible()
        self.window = window
    }
}

func makeButton(_ title: String, id: String, _ action: @escaping () -> Void) -> UIButton {
    let button = UIButton(type: .system)
    button.setTitle(title, for: .normal)
    button.accessibilityIdentifier = id
    button.addAction(UIAction { _ in action() }, for: .touchUpInside)
    return button
}

func makeLabel(_ text: String, id: String) -> UILabel {
    let label = UILabel()
    label.text = text
    label.accessibilityIdentifier = id
    label.numberOfLines = 0
    return label
}

func group(_ title: String, _ views: [UIView]) -> UIStackView {
    let heading = UILabel()
    heading.text = title
    heading.font = .preferredFont(forTextStyle: .footnote)
    heading.textColor = .secondaryLabel
    heading.isAccessibilityElement = false
    let inner = UIStackView(arrangedSubviews: views)
    inner.axis = .vertical
    inner.spacing = 8
    let outer = UIStackView(arrangedSubviews: [heading, inner])
    outer.axis = .vertical
    outer.spacing = 4
    return outer
}

final class HomeController: UIViewController {
    let status = makeLabel("Ready", id: "status")
    let controls = ControlsController()

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Bench"
        view.backgroundColor = .systemBackground
        let scroll = UIScrollView()
        scroll.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(scroll)
        let content = UIStackView()
        content.axis = .vertical
        content.spacing = 18
        content.translatesAutoresizingMaskIntoConstraints = false
        scroll.addSubview(content)
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            scroll.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            scroll.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            content.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor, constant: 16),
            content.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor, constant: -16),
            content.leadingAnchor.constraint(equalTo: scroll.frameLayoutGuide.leadingAnchor, constant: 16),
            content.trailingAnchor.constraint(equalTo: scroll.frameLayoutGuide.trailingAnchor, constant: -16),
        ])
        controls.home = self
        addChild(controls)
        let navigation = UIStackView(arrangedSubviews: [
            makeButton("Open details", id: "nav_details") { [unowned self] in push(DetailsController(), "details") },
            makeButton("Open list", id: "nav_list") { [unowned self] in push(ListController(), "list") },
            makeButton("Duplicates", id: "nav_dups") { [unowned self] in push(DupsController(), "dups") },
            makeButton("Reorder", id: "nav_reorder") { [unowned self] in push(ReorderController(), "reorder") },
            makeButton("Open sheet", id: "btn_sheet") { [unowned self] in openSheet() },
        ])
        navigation.axis = .vertical
        navigation.alignment = .leading
        navigation.spacing = 8
        content.addArrangedSubview(group("Status", [status]))
        content.addArrangedSubview(group("Actions", [controls.view]))
        content.addArrangedSubview(group("Screens", [navigation]))
        controls.didMove(toParent: self)
    }

    func set(status text: String) { status.text = text }

    func push(_ controller: UIViewController, _ name: String) {
        BenchLog.tap("nav_\(name)")
        navigationController?.pushViewController(controller, animated: true)
        BenchLog.screen(name)
    }

    func openSheet() {
        BenchLog.tap("btn_sheet")
        let sheet = SheetController()
        sheet.home = self
        sheet.modalPresentationStyle = .pageSheet
        sheet.sheetPresentationController?.detents = [.medium()]
        present(sheet, animated: true)
        BenchLog.screen("sheet")
    }
}

/// The action controls, in a child view controller of the home screen.
final class ControlsController: UIViewController {
    weak var home: HomeController?
    private let moving = UIButton(type: .system)
    private var movingTrailing: NSLayoutConstraint!
    private var movingLeading: NSLayoutConstraint!
    private var right = false

    override func viewDidLoad() {
        super.viewDidLoad()
        let now = makeButton("Apply now", id: "btn_now") { [unowned self] in
            let n = BenchLog.tap("btn_now")
            home?.set(status: Bench.now(n))
            BenchLog.state("btn_now", ["status": Bench.now(n)])
        }
        let later = makeButton("Apply later", id: "btn_later") { [unowned self] in
            let n = BenchLog.tap("btn_later")
            DispatchQueue.main.asyncAfter(deadline: .now() + Bench.delayedUpdate) { [self] in
                home?.set(status: Bench.later(n))
                BenchLog.state("btn_later", ["status": Bench.later(n)])
            }
        }
        let row = UIStackView(arrangedSubviews: [now, UIView(), later])
        let toggle = UISwitch()
        toggle.accessibilityIdentifier = "sw_flag"
        toggle.accessibilityLabel = "Notifications"
        toggle.addAction(UIAction { [unowned self] _ in
            BenchLog.tap("sw_flag")
            home?.set(status: Bench.flag(toggle.isOn))
            BenchLog.state("sw_flag", ["status": Bench.flag(toggle.isOn), "value": toggle.isOn])
        }, for: .valueChanged)
        let caption = UILabel()
        caption.text = "Notifications"
        caption.isAccessibilityElement = false
        let flagRow = UIStackView(arrangedSubviews: [caption, UIView(), toggle])
        moving.setTitle("Slide", for: .normal)
        moving.accessibilityIdentifier = "btn_moving"
        moving.translatesAutoresizingMaskIntoConstraints = false
        moving.addAction(UIAction { [unowned self] _ in slide() }, for: .touchUpInside)
        let lane = UIView()
        lane.addSubview(moving)
        movingLeading = moving.leadingAnchor.constraint(equalTo: lane.leadingAnchor)
        movingTrailing = moving.trailingAnchor.constraint(equalTo: lane.trailingAnchor)
        NSLayoutConstraint.activate([
            movingLeading, moving.topAnchor.constraint(equalTo: lane.topAnchor),
            moving.bottomAnchor.constraint(equalTo: lane.bottomAnchor), lane.heightAnchor.constraint(equalToConstant: 44),
        ])
        let stack = UIStackView(arrangedSubviews: [row, flagRow, lane])
        stack.axis = .vertical
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: view.topAnchor), stack.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            stack.leadingAnchor.constraint(equalTo: view.leadingAnchor), stack.trailingAnchor.constraint(equalTo: view.trailingAnchor),
        ])
    }

    private func slide() {
        let n = BenchLog.tap("btn_moving")
        right.toggle()
        movingLeading.isActive = !right
        movingTrailing.isActive = right
        UIView.animate(withDuration: 0.3) { self.home?.view.layoutIfNeeded() }
        home?.set(status: Bench.moved(n))
        BenchLog.state("btn_moving", ["status": Bench.moved(n), "right": right])
    }
}

/// A screen with a Close button above a status line; the others build on it.
class ScreenController: UIViewController {
    let status = UILabel()
    let stack = UIStackView()
    func screen(title: String, statusId: String, initial: String, closeId: String, closeTitle: String) {
        self.title = title
        view.backgroundColor = .systemBackground
        status.text = initial
        status.accessibilityIdentifier = statusId
        let close = makeButton(closeTitle, id: closeId) { [unowned self] in
            BenchLog.tap(closeId)
            navigationController?.popToRootViewController(animated: true)
            BenchLog.screen("home")
        }
        stack.axis = .vertical
        stack.spacing = 12
        stack.alignment = .leading
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        stack.addArrangedSubview(status)
        stack.addArrangedSubview(close)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 12),
            stack.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 16),
            stack.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -16),
        ])
    }
}

final class DetailsController: ScreenController {
    override func viewDidLoad() {
        super.viewDidLoad()
        screen(title: "Details", statusId: "detail_title", initial: "Details", closeId: "btn_detail_back", closeTitle: "Close details")
        stack.insertArrangedSubview(makeLabel("Detail 1", id: "detail_value"), at: 1)
    }
}

final class ListController: ScreenController, UITableViewDataSource, UITableViewDelegate {
    private let table = UITableView()
    override func viewDidLoad() {
        super.viewDidLoad()
        screen(title: "Long list", statusId: "list_status", initial: "No row picked", closeId: "btn_list_back", closeTitle: "Close list")
        table.accessibilityIdentifier = "list"
        table.dataSource = self
        table.delegate = self
        table.register(UITableViewCell.self, forCellReuseIdentifier: "row")
        table.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(table)
        NSLayoutConstraint.activate([
            table.topAnchor.constraint(equalTo: stack.bottomAnchor, constant: 8),
            table.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            table.leadingAnchor.constraint(equalTo: view.leadingAnchor), table.trailingAnchor.constraint(equalTo: view.trailingAnchor),
        ])
    }
    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { Bench.rowCount }
    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "row", for: indexPath)
        var content = cell.defaultContentConfiguration()
        content.text = Bench.row(indexPath.row)
        cell.contentConfiguration = content
        cell.accessibilityIdentifier = "row_\(indexPath.row)"
        cell.accessibilityTraits = .button
        return cell
    }
    func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: false)
        BenchLog.tap("row_\(indexPath.row)")
        status.text = Bench.pickedRow(indexPath.row)
        BenchLog.state("row_\(indexPath.row)", ["status": status.text ?? ""])
    }
}

final class DupsController: ScreenController {
    override func viewDidLoad() {
        super.viewDidLoad()
        screen(title: "Duplicates", statusId: "dup_status", initial: "No edit", closeId: "btn_dups_back", closeTitle: "Close duplicates")
        for (k, name) in ["A", "B", "C"].enumerated() {
            let edit = makeButton("Edit", id: "dup_\(k)") { [unowned self] in
                BenchLog.tap("dup_\(k)")
                status.text = Bench.edited(k)
                BenchLog.state("dup_\(k)", ["status": Bench.edited(k)])
            }
            let caption = UILabel()
            caption.text = "Item \(name)"
            let row = UIStackView(arrangedSubviews: [caption, UIView(), edit])
            row.widthAnchor.constraint(equalToConstant: 300).isActive = true
            stack.addArrangedSubview(row)
        }
    }
}

final class ReorderController: ScreenController {
    private var order = Bench.names
    private let items = UIStackView()
    override func viewDidLoad() {
        super.viewDidLoad()
        screen(title: "Reorder", statusId: "order_status", initial: "Not picked", closeId: "btn_reorder_back", closeTitle: "Close reorder")
        items.axis = .vertical
        items.alignment = .leading
        items.spacing = 8
        stack.addArrangedSubview(items)
        stack.addArrangedSubview(makeButton("Reverse order", id: "btn_shuffle") { [unowned self] in
            BenchLog.tap("btn_shuffle")
            order.reverse()
            rebuild()
            BenchLog.state("btn_shuffle", ["order": order])
        })
        rebuild()
    }
    private func rebuild() {
        items.arrangedSubviews.forEach { $0.removeFromSuperview() }
        for name in order {
            items.addArrangedSubview(makeButton(name, id: "item_\(name)") { [unowned self] in
                BenchLog.tap("item_\(name)")
                status.text = Bench.picked(name)
                BenchLog.state("item_\(name)", ["status": Bench.picked(name), "order": order])
            })
        }
    }
}

final class SheetController: UIViewController {
    weak var home: HomeController?
    private let field = UITextField()
    private let echo = makeLabel(Bench.typed(""), id: "sheet_echo")
    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        let heading = UILabel()
        heading.text = "Add a note"
        heading.font = .preferredFont(forTextStyle: .headline)
        field.placeholder = "Note"
        field.borderStyle = .roundedRect
        field.accessibilityIdentifier = "sheet_field"
        field.addAction(UIAction { [unowned self] _ in
            echo.text = Bench.typed(field.text ?? "")
            BenchLog.state("sheet_field", ["text": field.text ?? ""])
        }, for: .editingChanged)
        let done = makeButton("Done", id: "btn_sheet_done") { [unowned self] in
            BenchLog.tap("btn_sheet_done")
            let text = Bench.note(field.text ?? "")
            home?.set(status: text)
            dismiss(animated: true)
            BenchLog.state("btn_sheet_done", ["status": text])
            BenchLog.screen("home")
        }
        let stack = UIStackView(arrangedSubviews: [heading, field, echo, done])
        stack.axis = .vertical
        stack.spacing = 14
        stack.alignment = .leading
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: view.topAnchor, constant: 28),
            stack.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 20),
            stack.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -20),
            field.widthAnchor.constraint(equalTo: stack.widthAnchor),
        ])
    }
}
