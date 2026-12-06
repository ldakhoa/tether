import TetherCore
import TetherInspector

extension InMemoryAppActionsStore {
    /// What someone testing a made-up notes app would have saved: two push payloads and two deep
    /// links, one of them with a placeholder. For demos and screenshots.
    public static func demo() -> InMemoryAppActionsStore {
        InMemoryAppActionsStore(
            payloads: [
                SavedPushPayload(name: "New message", json: PushPayload.example),
                SavedPushPayload(name: "Silent refresh", json: #"{"aps":{"content-available":1}}"#),
            ],
            links: [
                SavedDeepLink(name: "Product page", url: "notes://product/{id}"),
                SavedDeepLink(name: "Settings", url: "notes://settings"),
            ]
        )
    }
}
