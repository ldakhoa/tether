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

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        guard let scene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: scene)
        window.rootViewController = UINavigationController(rootViewController: FixtureViewController())
        window.makeKeyAndVisible()
        self.window = window
    }
}

/// Views with known traits for the live check to find: text, an accessibility id, a hidden view,
/// a zero-size view and a secure field whose text must never be read.
final class FixtureViewController: UIViewController {
    private let titleLabel = UILabel()
    private let button = UIButton(configuration: .filled())
    private let search = UITextField()
    private let password = UITextField()
    private let hiddenBadge = UIView()
    private let emptyView = UIView()

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Lookin Fixture"
        view.backgroundColor = .systemBackground

        titleLabel.text = "Hello from the fixture"
        titleLabel.accessibilityIdentifier = "fixture.title"
        titleLabel.font = .preferredFont(forTextStyle: .title2)

        button.configuration?.title = "Tap me"
        button.accessibilityIdentifier = "fixture.button"

        search.placeholder = "Search notes"
        search.borderStyle = .roundedRect
        search.accessibilityIdentifier = "fixture.search"

        password.text = "hunter2"
        password.isSecureTextEntry = true
        password.borderStyle = .roundedRect
        password.accessibilityIdentifier = "fixture.password"

        hiddenBadge.backgroundColor = .systemRed
        hiddenBadge.isHidden = true
        hiddenBadge.accessibilityIdentifier = "fixture.hidden"
        hiddenBadge.heightAnchor.constraint(equalToConstant: 20).isActive = true

        emptyView.accessibilityIdentifier = "fixture.empty"
        emptyView.heightAnchor.constraint(equalToConstant: 0).isActive = true

        let stack = UIStackView(arrangedSubviews: [titleLabel, button, search, password, hiddenBadge, emptyView])
        stack.axis = .vertical
        stack.spacing = 16
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: view.layoutMarginsGuide.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: view.layoutMarginsGuide.trailingAnchor),
            stack.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 24),
        ])
    }
}
