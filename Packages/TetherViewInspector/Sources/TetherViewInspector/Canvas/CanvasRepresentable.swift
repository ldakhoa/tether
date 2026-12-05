import AppKit
import SwiftUI

/// The canvas in SwiftUI: pushes the model's scene, selection and camera into a
/// `LayerCanvasView`, and sends the canvas's clicks, hovering and gestures back.
struct CanvasRepresentable: NSViewRepresentable {
    let model: ViewInspectorModel

    func makeNSView(context: Context) -> LayerCanvasView {
        let view = LayerCanvasView(frame: .zero)
        let model = model
        view.onSelect = { [weak model] id in model?.select(id) }
        view.onHover = { [weak model] id in model?.hoveredID = id }
        view.onFocus = { [weak model] id in
            guard let model else { return }
            if let id { model.focus(on: id) }
        }
        view.onCameraChange = { [weak model] camera in model?.cameraChangedOnCanvas(camera) }
        view.onResize = { [weak model] size in
            // After the layout pass: fitting changes the camera, which SwiftUI observes.
            Task { @MainActor in model?.canvasSize = size }
        }
        view.animatesChanges = model.animatesCamera
        view.setCamera(model.camera, animated: false)
        return view
    }

    func updateNSView(_ view: LayerCanvasView, context: Context) {
        view.allowsRotation = model.mode == .threeD
        view.animatesChanges = model.animatesCamera
        view.update(
            content: LayerCanvasView.Content(
                items: model.scene, contentSize: model.contentSize, wireframeOnly: model.wireframeOnly),
            images: model.images, imageGeneration: model.imageGeneration, visibleLevels: model.levelRange,
            selectedID: model.selectedID, hoveredID: model.hoveredID, constraint: model.drawnConstraint)
        view.setCamera(model.camera, animated: true)
    }
}
