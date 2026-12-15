import SwiftUI
import UIKit

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(
        _ application: UIApplication, configurationForConnecting session: UISceneSession,
        options: UIScene.ConnectionOptions
    ) -> UISceneConfiguration {
        UISceneConfiguration(name: "Default", sessionRole: session.role)
    }
}

/// Opens on the UIKit tab, or on the SwiftUI tab when launched with `-FixtureTab swiftui`.
final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        guard let scene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: scene)
        if let benchmark = CryptoBenchmark.load() {
            window.rootViewController = benchmark
            window.makeKeyAndVisible()
            self.window = window
            return
        }
        let uiKit = UINavigationController(rootViewController: UIKitScreenController())
        uiKit.tabBarItem = UITabBarItem(title: "UIKit", image: UIImage(systemName: "square.stack.3d.up"), tag: 0)
        let swiftUI = UIHostingController(rootView: SwiftUIScreen())
        swiftUI.tabBarItem = UITabBarItem(title: "SwiftUI", image: UIImage(systemName: "swift"), tag: 1)
        let tabs = UITabBarController()
        tabs.viewControllers = [uiKit, swiftUI]
        tabs.selectedIndex = UserDefaults.standard.string(forKey: "FixtureTab") == "swiftui" ? 1 : 0
        window.rootViewController = tabs
        window.makeKeyAndVisible()
        self.window = window
    }
}

/// A card with a rounded, bordered, shadowed layer, a gradient sublayer that has no view, and a
/// label placed with explicit constraints.
final class CardView: UIView {
    let label = UILabel()
    private let gradient = CAGradientLayer()

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .secondarySystemBackground
        layer.cornerRadius = 12
        layer.borderWidth = 1
        layer.borderColor = UIColor.systemBlue.cgColor
        layer.shadowColor = UIColor.black.cgColor
        layer.shadowOpacity = 0.2
        layer.shadowRadius = 6
        layer.shadowOffset = CGSize(width: 0, height: 2)
        accessibilityIdentifier = "fixture.card"

        gradient.colors = [UIColor.systemTeal.withAlphaComponent(0.4).cgColor, UIColor.clear.cgColor]
        gradient.cornerRadius = 12
        layer.addSublayer(gradient)

        label.text = "A card with constraints"
        label.numberOfLines = 0
        label.accessibilityIdentifier = "fixture.cardLabel"
        label.translatesAutoresizingMaskIntoConstraints = false
        addSubview(label)
        let minimumWidth = label.widthAnchor.constraint(greaterThanOrEqualToConstant: 100)
        minimumWidth.priority = .defaultHigh
        minimumWidth.identifier = "card.minWidth"
        NSLayoutConstraint.activate([
            label.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16),
            label.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -16),
            label.topAnchor.constraint(equalTo: topAnchor, constant: 12),
            label.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -12),
            minimumWidth,
        ])
    }

    required init?(coder: NSCoder) { nil }

    override func layoutSubviews() {
        super.layoutSubviews()
        gradient.frame = bounds
    }
}

/// Views with known traits for the live check: text, accessibility ids, a scroll view scrolled
/// down a little, a stack view, a hidden view, a custom view with constraints, an image, and a
/// secure field whose text must never be read.
final class UIKitScreenController: UIViewController {
    private let scrollView = UIScrollView()

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Probe Fixture"
        view.backgroundColor = .systemBackground

        let titleLabel = UILabel()
        titleLabel.text = "Hello from the view probe"
        titleLabel.accessibilityIdentifier = "fixture.title"
        titleLabel.font = .preferredFont(forTextStyle: .title2)

        let button = UIButton(configuration: .filled())
        button.configuration?.title = "Tap me"
        button.accessibilityIdentifier = "fixture.button"

        let search = UITextField()
        search.placeholder = "Search notes"
        search.borderStyle = .roundedRect
        search.accessibilityIdentifier = "fixture.search"

        let password = UITextField()
        password.text = "fixture-secret-7731"
        password.isSecureTextEntry = true
        password.borderStyle = .roundedRect
        password.accessibilityIdentifier = "fixture.password"

        let hiddenBadge = UIView()
        hiddenBadge.backgroundColor = .systemRed
        hiddenBadge.isHidden = true
        hiddenBadge.accessibilityIdentifier = "fixture.hidden"
        hiddenBadge.heightAnchor.constraint(equalToConstant: 20).isActive = true

        let image = UIImageView(image: UIImage(systemName: "star.fill"))
        image.contentMode = .scaleAspectFit
        image.tintColor = .systemOrange
        image.accessibilityIdentifier = "fixture.image"
        image.heightAnchor.constraint(equalToConstant: 44).isActive = true

        let spacer = UIView()
        spacer.backgroundColor = .systemGray6
        spacer.accessibilityIdentifier = "fixture.spacer"
        spacer.heightAnchor.constraint(equalToConstant: 1200).isActive = true

        let stack = UIStackView(arrangedSubviews: [titleLabel, button, search, password, hiddenBadge, CardView(), image, spacer])
        stack.axis = .vertical
        stack.spacing = 12
        stack.accessibilityIdentifier = "fixture.stack"
        stack.translatesAutoresizingMaskIntoConstraints = false

        scrollView.accessibilityIdentifier = "fixture.scroll"
        scrollView.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(scrollView)
        scrollView.addSubview(stack)
        NSLayoutConstraint.activate([
            scrollView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            scrollView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            scrollView.topAnchor.constraint(equalTo: view.topAnchor),
            scrollView.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            stack.leadingAnchor.constraint(equalTo: scrollView.contentLayoutGuide.leadingAnchor, constant: 16),
            stack.trailingAnchor.constraint(equalTo: scrollView.contentLayoutGuide.trailingAnchor, constant: -16),
            stack.topAnchor.constraint(equalTo: scrollView.contentLayoutGuide.topAnchor, constant: 16),
            stack.bottomAnchor.constraint(equalTo: scrollView.contentLayoutGuide.bottomAnchor, constant: -16),
            stack.widthAnchor.constraint(equalTo: scrollView.frameLayoutGuide.widthAnchor, constant: -32),
        ])
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        // Scrolled a little, so the scroll view's bounds origin is not zero.
        scrollView.setContentOffset(CGPoint(x: 0, y: scrollView.contentOffset.y + 40), animated: false)
    }
}

/// A SwiftUI screen: text, a button, a symbol, fields (one secure), a toggle, a shape and a list.
struct SwiftUIScreen: View {
    @State private var query = ""
    @State private var secret = "swiftui-secret-4420"
    @State private var enabled = true

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 12) {
                Text("SwiftUI says hello")
                    .font(.title2)
                    .accessibilityIdentifier("swiftui.title")
                Button("SwiftUI button") {}
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("swiftui.button")
                Image(systemName: "heart.fill")
                    .foregroundStyle(.pink)
                    .accessibilityIdentifier("swiftui.image")
                TextField("SwiftUI field", text: $query)
                    .textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("swiftui.field")
                SecureField("SwiftUI password", text: $secret)
                    .textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("swiftui.password")
                Toggle("Enabled", isOn: $enabled)
                RoundedRectangle(cornerRadius: 8)
                    .fill(.blue.gradient)
                    .frame(height: 40)
                    .accessibilityIdentifier("swiftui.shape")
                List(1...5, id: \.self) { row in
                    Text("Row \(row)")
                }
                .accessibilityIdentifier("swiftui.list")
            }
            .padding()
            .navigationTitle("SwiftUI")
        }
    }
}
