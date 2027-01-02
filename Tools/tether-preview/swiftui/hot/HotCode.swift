// Which line of the app's source each view on the screen comes from (Tools/tether-preview/swiftui/hot).
//
// The compiler passes every view in a `@ViewBuilder` through `buildExpression`. The app's modules get one
// of their own (plan.py), which notes the view's type and where it is written. The nodes that are made
// of those views come right after, in the same order, and each takes the note that fits it.
import WebFoundation

/// A view as it is written in the app's source.
package final class _HotExpression {
    package let type: Any.Type
    package let file: StaticString
    package let line: Int
    private let function: StaticString
    private let column: Int
    private let bytes: [UInt8]
    /// The views that were made for this one: what is in its braces, or in the function that it calls.
    package let parts: _HotExpressions
    fileprivate(set) weak var siblings: _HotExpressions?
    fileprivate var isTaken = false
    /// What shows this one under another name, such as `content` in a view that it was handed to.
    package fileprivate(set) var user: _HotExpression?

    init<V: View>(_ view: V, file: StaticString, function: StaticString, line: Int, column: Int, parts: _HotExpressions) {
        (type, self.file, self.function, self.line, self.column, self.parts) = (V.self, file, function, line, column, parts)
        bytes = withUnsafeBytes(of: view) { Array($0) }
    }

    /// Whether this one is written first. What is evaluated first is not: a view's braces come before it.
    func isBefore(file: StaticString, function: StaticString, line: Int, column: Int) -> Bool {
        (self.line, self.column) < (line, column) && same(self.function, function) && same(self.file, file)
    }

    func isCopy(of view: some View) -> Bool { withUnsafeBytes(of: view) { $0.elementsEqual(bytes) } }

    private func same(_ one: StaticString, _ other: StaticString) -> Bool {
        one.utf8Start == other.utf8Start
            || one.withUTF8Buffer { one in other.withUTF8Buffer { one.elementsEqual($0) } }
    }
}

package final class _HotExpressions {
    fileprivate let all: [_HotExpression]

    init(_ all: [_HotExpression]) {
        self.all = all
        for expression in all { expression.siblings = self }
    }

    fileprivate func first<V: View>(like _: V.Type, where fits: (_HotExpression) -> Bool = { _ in true }) -> _HotExpression? {
        all.first { !$0.isTaken && $0.type == V.self && fits($0) }
    }
}

/// What was evaluated since the last node was made or updated. The page has one thread.
nonisolated(unsafe) private var evaluated: [_HotExpression] = []

/// Called for each view in the app's own code, once its value is there.
public nonisolated func _tetherHotExpression<V: View>(_ view: V, _ file: StaticString, _ function: StaticString, _ line: Int, _ column: Int) {
    let start = evaluated.lastIndex { $0.isBefore(file: file, function: function, line: line, column: column) }.map { $0 + 1 } ?? 0
    let parts = _HotExpressions(Array(evaluated[start...]))
    evaluated.removeSubrange(start...)
    evaluated.append(_HotExpression(view, file: file, function: function, line: line, column: column, parts: parts))
}

extension ViewNode {
    /// Finds the expression that a node's view comes from. Every node says when it gets its view.
    package func takeExpression<V: View>(of view: V) {
        if !evaluated.isEmpty, let parent {
            parent.hotExpressions = _HotExpressions(evaluated)
            evaluated = []
        }
        // The nearest node above that is made of an expression, or that has evaluated some.
        var above = parent
        while let node = above, node.hotExpressions == nil, node.hotExpression == nil { above = node.parent }
        guard let node = above, let near = node.hotExpressions ?? node.hotExpression?.parts, hotSource !== near else { return }
        let here = near.first(like: V.self)
        // What a view shows can have been handed to it. Then it is written where that view is used.
        var given: _HotExpression?, owner: ViewNode? = node
        while let current = owner, given == nil {
            if current.hotExpressions != nil { given = current.hotExpression?.parts.first(like: V.self) { $0.isCopy(of: view) } }
            owner = current.parent
        }
        guard var found = here ?? given else { return }
        hotSource = near
        found.isTaken = true
        if here != nil {
            // The same view, returned by what this expression calls.
            while let inner = found.parts.all.last, found.parts.all.count == 1, inner.type == found.type {
                inner.user = found
                inner.isTaken = true
                found = inner
            }
            if let given {
                given.user = found
                given.isTaken = true
                found = given
            }
        }
        hotExpression = found
    }
}

/// A view under a point, and where it is written.
package struct _HotView: Encodable {
    package let name: String, file: String, line: Int
    package let x, y, width, height: Double

    package func moved(to point: CGPoint) -> _HotView {
        _HotView(name: name, file: file, line: line, x: point.x, y: point.y, width: width, height: height)
    }
}

extension Runtime {
    /// The views of the app's source under a point, from the innermost to the outermost.
    package func hotViews(at point: CGPoint) -> [_HotView] {
        var roots: [ViewNode] = root.layoutChildren
        for presentation in presentations { roots += presentation.semanticsRoots }
        for node in roots.reversed() {
            if let innermost = node.innermost(atParent: point) { return innermost.hotViews }
        }
        return []
    }
}

extension ViewNode {
    /// As `hitTest`, but also inside what takes the touches of its parts, and through the layers that
    /// SwiftUI itself puts over a view, such as a list's index.
    fileprivate func innermost(atParent point: CGPoint) -> ViewNode? {
        guard let local = hitTestPoint(fromParent: point), !clipsHitTesting || contains(local) else { return nil }
        var layer: ViewNode?
        for child in paintOrderedChildren.reversed() {
            guard let found = child.innermost(atParent: local) else { continue }
            if found is any _Interactive || found.isWritten(below: self) { return found }
            layer = layer ?? found
        }
        return layer ?? (contains(local) ? self : nil)
    }

    private func isWritten(below container: ViewNode) -> Bool {
        var current: ViewNode? = self
        while let node = current, node !== container {
            if node.hotExpression != nil { return true }
            current = node.parent
        }
        return false
    }

    fileprivate var hotViews: [_HotView] {
        var found: [_HotView] = [], current: ViewNode? = self
        while let node = current {
            var expression = node.hotExpression
            while let one = expression {
                let frame = node.layoutChildren.reduce(CGRect.null) { $0.union($1.frame(in: .global)) }
                let place = (file: one.file.description, line: one.line)
                if found.last.map({ ($0.file, $0.line) != place }) ?? true, !frame.isNull {
                    found.append(_HotView(name: one.name, file: place.file, line: place.line, x: frame.minX, y: frame.minY,
                                          width: frame.width, height: frame.height))
                }
                expression = one.user
            }
            current = node.parent
        }
        return found
    }
}

extension _HotExpression {
    /// The view's own type, without what its modifiers make of it.
    fileprivate var name: String {
        var name = Substring(_shortTypeName(type))
        while let wrapper = ["ModifiedContent<", "IDView<"].first(where: name.hasPrefix) { name = name.dropFirst(wrapper.count) }
        return String(name.prefix { $0 != "<" && $0 != "," && $0 != ">" })
    }
}
