#if os(WASI)
import JavaScriptKit
import WebFoundation
import WebGraphics

extension CanvasSceneHost {
    /// The host that shows the app.
    @MainActor static weak var current: CanvasSceneHost?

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
#endif
