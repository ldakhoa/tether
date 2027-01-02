#if os(WASI)
import JavaScriptKit
import WebFoundation
import WebGraphics

extension CanvasSceneHost {
    /// The host that shows the app.
    @MainActor static weak var current: CanvasSceneHost? { didSet { current?.takeTextSize() } }

    /// The text size that Tether chose, as the short name of a content size category. None is the browser's.
    @MainActor fileprivate static var textSize: String? { didSet { current?.takeTextSize() } }

    private func takeTextSize() {
        if let size = Self.textSize ?? Self.dynamicTypeSize(in: JSObject.global.document.object!) { scene.hostDynamicTypeSize = size }
        else if scene.hostDynamicTypeSize != nil { scene.hostDynamicTypeSize = nil }
        invalidate()
    }

    /// Reads the page's assets again. The scene lays itself out anew with them.
    fileprivate func readAssets() {
        let manifest = JSObject.global.__swiftuiwebAssets
        Self.installResources(manifest: manifest)
        scene.assetCatalog = Self.assetCatalog(from: manifest)
        Bundle._hostLocalizations = (languages: scene.assetCatalog.localizations, source: scene.assetCatalog.sourceLanguage)
        loadFonts(scene.assetCatalog, base: manifest.object?.base.string ?? "")
        invalidate()
    }
}

@_expose(wasm, "tether_hot_assets")
@_cdecl("tether_hot_assets")
public func _tetherHotAssets() { MainActor.assumeIsolated { CanvasSceneHost.current?.readAssets() } }

@_expose(wasm, "tether_hot_text_size")
@_cdecl("tether_hot_text_size")
public func _tetherHotTextSize(_ size: UnsafePointer<CChar>) {
    let size = String(cString: size)
    MainActor.assumeIsolated { CanvasSceneHost.textSize = size.isEmpty ? nil : size }
}
#endif
