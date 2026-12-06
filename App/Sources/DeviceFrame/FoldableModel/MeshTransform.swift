import Foundation
import ObjectiveC
import QuartzCore

/// Core Animation's mesh transform: a layer's contents drawn over a mesh of quads, each vertex
/// taking a point of the contents to a point of the layer. Device Hub warps the live screen onto
/// the model's screen panel this way, and so does the mirror.
///
/// `CAMeshTransform` is not public API. It is looked up by name when first needed, and when it is
/// missing (or no longer takes these arguments) `isAvailable` is false and the mirror keeps its
/// 2D drawing of the foldable. Everything that touches it is in this file.
@MainActor
enum MeshTransform {
    /// `+[CAMeshTransform meshTransformWithVertexCount:vertices:faceCount:faces:depthNormalization:]`.
    private typealias Make = @convention(c) (AnyClass, Selector, UInt, UnsafeRawPointer, UInt, UnsafeRawPointer, NSString) -> Unmanaged<AnyObject>?

    private static let selector = NSSelectorFromString("meshTransformWithVertexCount:vertices:faceCount:faces:depthNormalization:")

    private static let maker: (type: AnyClass, make: Make)? = {
        guard let type = NSClassFromString("CAMeshTransform"), let method = class_getClassMethod(type, selector) else { return nil }
        return (type, unsafeBitCast(method_getImplementation(method), to: Make.self))
    }()

    static var isAvailable: Bool { maker != nil && CALayer().responds(to: NSSelectorFromString("setMeshTransform:")) }

    /// A mesh from vertices (`from`: 0…1 across the contents, top-left origin; `to`: 0…1 across
    /// the layer's bounds) and quads of vertex indices, drawn flat and interpolated straight
    /// across each quad.
    static func transform(vertices: [(from: CGPoint, to: CGPoint)], faces: [(UInt32, UInt32, UInt32, UInt32)]) -> AnyObject? {
        guard let maker, !vertices.isEmpty, !faces.isEmpty else { return nil }
        // `CAMeshVertex` is { CGPoint from; CAPoint3D to; }: five doubles.
        var vertexData = [Double]()
        vertexData.reserveCapacity(vertices.count * 5)
        for vertex in vertices {
            vertexData += [Double(vertex.from.x), Double(vertex.from.y), Double(vertex.to.x), Double(vertex.to.y), 0]
        }
        // `CAMeshFace` is { unsigned int indices[4]; float w[4]; }: 32 bytes.
        var faceData = [UInt32]()
        faceData.reserveCapacity(faces.count * 8)
        for face in faces {
            faceData += [face.0, face.1, face.2, face.3, 0, 0, 0, 0]
        }
        let made = vertexData.withUnsafeBytes { vertexBytes in
            faceData.withUnsafeBytes { faceBytes in
                maker.make(maker.type, selector, UInt(vertices.count), vertexBytes.baseAddress!, UInt(faces.count), faceBytes.baseAddress!, "none")
            }
        }
        guard let mesh = made?.takeUnretainedValue() else { return nil }
        // No smoothing between vertices: the mesh is fine enough, and input maps back through
        // the same straight interpolation.
        if let mutable = (mesh as? NSObject)?.mutableCopy() as? NSObject, mutable.responds(to: NSSelectorFromString("setSubdivisionSteps:")) {
            mutable.setValue(0, forKey: "subdivisionSteps")
            return mutable
        }
        return mesh
    }

    static func apply(_ transform: AnyObject?, to layer: CALayer) {
        layer.setValue(transform, forKey: "meshTransform")
    }
}
