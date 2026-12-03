import SwiftUI

@main
struct TetherMobileApp: App {
    @State private var model = AppModel()

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(model)
                .onOpenURL { model.handle(url: $0) }
                .task {
                    model.start()
                    // Only with -TetherSelfCheck, never from the UI: runs the live check and ends the process.
                    if model.launch.selfCheck { await SelfCheck(model: model).runAndExit() }
                }
        }
    }
}
