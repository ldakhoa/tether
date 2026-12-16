import UIKit

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {}

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    private let state = UILabel()
    private var steps = 0
    private var code = [UIView]()
    private let stress = ProcessInfo.processInfo.arguments.contains("-LabStress")
    private let url = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("bench.events")

    private func record(_ event: String, _ n: Int, _ i: Int) {
        let line = "\(DispatchTime.now().uptimeNanoseconds) \(event) \(n) \(i)\n"
        if let file = try? FileHandle(forWritingTo: url) {
            defer { try? file.close() }
            _ = try? file.seekToEnd()
            try? file.write(contentsOf: Data(line.utf8))
        }
    }

    private func render(_ n: Int, _ i: Int) {
        state.text = "Step \(n) c\(i)"
        for (j, bit) in code.enumerated() {
            bit.backgroundColor = n & (1 << j) == 0 ? .black : .white
        }
        record("state", n, i)
    }

    func scene(
        _ scene: UIScene, willConnectTo session: UISceneSession,
        options connectionOptions: UIScene.ConnectionOptions
    ) {
        guard let windowScene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: windowScene)
        let root = UIViewController()
        root.view.backgroundColor = .systemBackground
        let w = windowScene.screen.bounds.width
        state.frame = CGRect(x: 22, y: 78, width: w - 44, height: 40)
        state.accessibilityIdentifier = "status"
        state.text = "Step 0"
        root.view.addSubview(state)
        for (i, label) in [
            "Compose", "Save draft", "Preview", "Undo", "Copy link", "Archive", "Cancel", "Export PDF", "Edit",
            "Edit",
        ].enumerated() {
            let b = UIButton(type: .system)
            b.frame = CGRect(x: 20, y: 130 + CGFloat(i) * 61, width: w - 40, height: 48)
            b.setTitle(label, for: .normal)
            b.accessibilityIdentifier = "c\(i)"
            b.tag = i
            b.addTarget(self, action: #selector(tapped(_:)), for: .touchUpInside)
            root.view.addSubview(b)
        }
        // Black/white fiducials then 12 bits of the step count, observed outside XCTest.
        for i in 0..<14 {
            let pixel = UIView(frame: CGRect(x: 20 + i * 22, y: 762, width: 18, height: 18))
            pixel.isUserInteractionEnabled = false
            pixel.isAccessibilityElement = false
            pixel.backgroundColor = i == 1 ? .white : .black
            root.view.addSubview(pixel)
            if i >= 2 { code.append(pixel) }
        }
        _ = FileManager.default.createFile(atPath: url.path, contents: Data())
        record("start", 0, 0)
        window.rootViewController = root
        window.makeKeyAndVisible()
        self.window = window
    }

    @objc func tapped(_ button: UIButton) {
        steps += 1
        let n = steps
        let i = button.tag
        record("tap", n, i)
        if stress && i == 8 { return }
        if stress && i == 6 {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.45) { self.render(n, i) }
        } else {
            render(n, i)
        }
    }
}
