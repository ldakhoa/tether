import CoreGraphics
import Foundation

/// One node of a device's accessibility tree.
public struct UIElement: Hashable, Sendable, Codable {
    /// Platform role without a vendor prefix, e.g. "Button", "StaticText", "Application".
    public var role: String
    public var label: String?
    public var value: String?
    /// Developer-assigned accessibility identifier.
    public var identifier: String?
    public var hint: String?
    /// Frame in display points, origin top-left (the space `DeviceSession` input uses).
    public var frame: CGRect
    public var isEnabled: Bool
    /// Extra platform traits worth showing an agent, e.g. "selected", "header".
    public var traits: [String]
    public var children: [UIElement]

    public init(
        role: String,
        label: String? = nil,
        value: String? = nil,
        identifier: String? = nil,
        hint: String? = nil,
        frame: CGRect,
        isEnabled: Bool = true,
        traits: [String] = [],
        children: [UIElement] = []
    ) {
        self.role = role
        self.label = label
        self.value = value
        self.identifier = identifier
        self.hint = hint
        self.frame = frame
        self.isEnabled = isEnabled
        self.traits = traits
        self.children = children
    }

    public var center: CGPoint { CGPoint(x: frame.midX, y: frame.midY) }

    /// This element followed by all descendants, depth first.
    public func flattened() -> [UIElement] {
        var result: [UIElement] = []
        var stack: [UIElement] = [self]
        while let element = stack.popLast() {
            result.append(element)
            stack.append(contentsOf: element.children.reversed())
        }
        return result
    }

    /// First element, depth first, that satisfies `predicate`.
    public func first(where predicate: (UIElement) -> Bool) -> UIElement? {
        if predicate(self) { return self }
        for child in children {
            if let match = child.first(where: predicate) { return match }
        }
        return nil
    }
}
