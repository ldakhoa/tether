import SwiftUI
import UIKit
import UserNotifications

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    /// The app's one model, made from the launch arguments. It lives here rather than in the scene
    /// so an opened notification that launched the app reaches it before the window exists.
    private(set) lazy var model = DemoModel(options: DemoOptions(launchArguments: ProcessInfo.processInfo.arguments))
    private var notifications: NotificationHandler?

    func application(
        _ application: UIApplication, willFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        // Before anything is drawn, so the system's fonts follow -LakesideLanguage.
        model.options.language.preferForThisRun()
        return true
    }

    func application(
        _ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        // Only takes the notifications that arrive; it asks for no permission.
        let notifications = NotificationHandler(model: model)
        UNUserNotificationCenter.current().delegate = notifications
        self.notifications = notifications
        return true
    }

    func application(
        _ application: UIApplication, configurationForConnecting connectingSceneSession: UISceneSession,
        options: UIScene.ConnectionOptions
    ) -> UISceneConfiguration {
        let configuration = UISceneConfiguration(name: nil, sessionRole: connectingSceneSession.role)
        configuration.delegateClass = SceneDelegate.self
        return configuration
    }
}

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    private var model: DemoModel? {
        (UIApplication.shared.delegate as? AppDelegate)?.model
    }

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
        guard let windowScene = scene as? UIWindowScene, let model else { return }
        let window = UIWindow(windowScene: windowScene)
        window.rootViewController = RootController(model: model)
        window.makeKeyAndVisible()
        self.window = window
        for context in connectionOptions.urlContexts { model.open(context.url) }
    }

    func scene(_ scene: UIScene, openURLContexts URLContexts: Set<UIOpenURLContext>) {
        for context in URLContexts { model?.open(context.url) }
    }
}

final class RootController: UIHostingController<RootView> {
    private let model: DemoModel

    init(model: DemoModel) {
        self.model = model
        super.init(rootView: RootView(model: model))
        observe()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("RootController is made in code")
    }

    /// Light over the photo; side by side the status bar also crosses the sheet, so it follows
    /// the appearance there, as it does on Stays.
    override var preferredStatusBarStyle: UIStatusBarStyle {
        model.screen == .stays || WideLayout.isWide(view.bounds.size) ? .default : .lightContent
    }

    override func viewIsAppearing(_ animated: Bool) {
        super.viewIsAppearing(animated)
        apply()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        let wide = WideLayout.isWide(view.bounds.size)
        if wide != wasWide {
            wasWide = wide
            setNeedsStatusBarAppearanceUpdate()
        }
    }

    private var wasWide: Bool?

    private func apply() {
        view.window?.overrideUserInterfaceStyle = model.options.appearance.interfaceStyle
        setNeedsStatusBarAppearanceUpdate()
    }

    private func observe() {
        withObservationTracking {
            _ = model.screen
            _ = model.options
        } onChange: { [weak self] in
            Task { @MainActor in
                self?.apply()
                self?.observe()
            }
        }
    }
}
