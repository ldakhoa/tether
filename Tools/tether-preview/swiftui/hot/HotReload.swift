#if os(WASI)
/// Evaluates every mounted view again after a patch replaced some of their definitions. Nodes
/// stay, and so does the state they own.
@_expose(wasm, "tether_hot_apply")
@_cdecl("tether_hot_apply")
public func _tetherHotApply() {
    MainActor.assumeIsolated {
        guard let runtime = _appRemount?.runtime else { return }
        for node in runtime.root.descendants(where: { _ in true }) { node.invalidate() }
        for presentation in runtime.presentations {
            for node in presentation.descendants(where: { _ in true }) { node.invalidate() }
        }
        runtime.setNeedsDisplay()
    }
}
#endif
