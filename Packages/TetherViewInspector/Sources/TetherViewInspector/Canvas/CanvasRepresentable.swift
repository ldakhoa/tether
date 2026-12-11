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
            if let id { model.openCanvasItem(id) }
        }
        view.onCameraChange = { [weak model] camera in model?.cameraChangedOnCanvas(camera) }
        view.contextMenu = { [weak model] id in
            guard let model else { return nil }
            return NodeContextMenu.menu(for: id, in: model)
        }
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
        view.animatesChanges = model.animatesCamera && !context.environment.accessibilityReduceMotion
        let constraint = model.drawnConstraint
        var frames: [String: CGRect] = [:]
        if let constraint {
            for id in [constraint.first.nodeID, constraint.second?.nodeID].compactMap({ $0 }) {
                frames[id] = model.snapshot?.node(id: id)?.screenFrame
            }
        }
        view.update(
            content: LayerCanvasView.Content(
                items: model.scene, contentSize: model.contentSize, wireframeOnly: model.wireframeOnly),
            images: model.images, groupImages: model.groupImages, imageGeneration: model.imageGeneration,
            visibleLevels: model.levelRange,
            selectedID: model.canvasItemID(containing: model.selectedID), hoveredID: model.canvasItemID(containing: model.hoveredID),
            constraint: constraint, constraintFrames: frames)
        view.setCamera(model.camera, animated: !model.isAdjustingCamera)
    }
}
