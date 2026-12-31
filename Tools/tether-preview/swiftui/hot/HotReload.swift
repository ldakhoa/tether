// Lets a running app take in new code and keep its state (Tools/tether-preview/swiftui/hot).
//
// New code arrives in one of two ways. A patch replaces the bodies of functions, so every mounted
// view is evaluated again and its node, which owns the state, stays. A whole version brings all of
// the app's types again, so its tree is mounted anew. There, a view finds the state of the view
// that was in the same place by name, and values of the app's own types are rebuilt from the old
// ones field by field, because the old and the new type are strangers to Swift.
import Observation
import WebCombine

@MainActor
package final class _HotReload {
    package static let shared = _HotReload()

    package struct Weak { package weak var runtime: Runtime? }
    /// Every runtime made: the app's own, and one for each hosting controller.
    package var runtimes: [Weak] = []

    struct SharedValue {
        let get: @MainActor () -> Any
        let set: @MainActor (Any) -> Void
    }

    private struct Saved {
        let node: ViewNode
        let slots: [String: AnyObject]
    }

    private struct Place {
        let node: ViewNode
        let path: String
    }

    /// What a navigation stack shows over its root, noted before its node is unmounted.
    private enum Screen {
        case value(AnyHashable)
        /// The screen of one of the stack's links: the view it leads to, and which of the links to
        /// such a view it is.
        case link(shows: String, index: Int)
    }

    fileprivate var types: [String: Any.Type] = [:]
    fileprivate var values: [String: SharedValue] = [:]
    fileprivate var oldValues: [String: SharedValue] = [:]
    fileprivate var allocate: (@convention(c) (UnsafeRawPointer, Int, Int) -> UnsafeMutableRawPointer)?
    private var app: Any?
    private var appNode: ViewNode?
    private var isKeeping = false
    private var saved: [String: [Saved]] = [:]
    private var scrolled: [Place] = []
    private var stacks: [(place: Place, screens: [Screen])] = []
    private var forget: Set<String> = []
    /// Old objects and what took their place, so that two views that shared one still do.
    private var replaced: [ObjectIdentifier: (old: AnyObject, new: AnyObject)] = [:]
    private var names: [ObjectIdentifier: String] = [:]

    // MARK: Before new code runs

    func begin(keep: Bool, forget: Set<String>) {
        end()
        isKeeping = keep
        self.forget = forget
        guard keep else { return }
        if let appNode { save(appNode, path: "App") }
        runtimes.removeAll { $0.runtime == nil }
        for (index, entry) in runtimes.enumerated() {
            guard let runtime = entry.runtime else { continue }
            collect(runtime.root, path: "\(index)")
            for presentation in runtime.presentations { collect(presentation, path: "\(index)/presented") }
        }
    }

    func end() {
        isKeeping = false
        saved = [:]
        scrolled = []
        stacks = []
        forget = []
        replaced = [:]
        oldValues = [:]
    }

    private func collect(_ node: ViewNode, path: String) {
        let path = path + component(of: node)
        if node.hotStorage != nil { save(node, path: path) }
        if node is any _Scrollable { scrolled.append(Place(node: node, path: path)) }
        if let stack = node as? NavigationStackNode, !stack.entries.isEmpty {
            stacks.append((Place(node: node, path: path), screens(of: stack)))
        }
        if let rows = node as? any _ForEachNodeProviding {
            for (id, child) in rows._entries { collect(child, path: path + "#\(id)") }
        } else {
            for child in node.structuralChildren { collect(child, path: path) }
        }
    }

    private func save(_ node: ViewNode, path: String) {
        guard let storage = node.hotStorage else { return }
        var slots: [String: AnyObject] = [:]
        for (name, slot) in zip(storage.hotNames, storage.slots) { slots[name] = slot }
        saved[path + key(of: node), default: []].append(Saved(node: node, slots: slots))
    }

    /// Only the app's own views name a place, so that wrapping one in a stack keeps its state.
    private func component(of node: ViewNode) -> String {
        guard let type = node.hotType, isApp(type) else { return "" }
        return "/" + name(type)
    }

    private func key(of node: ViewNode) -> String {
        guard let type = node.hotType, !isApp(type) else { return "" }
        return "/" + String(name(type).prefix { $0 != "<" })
    }

    private func path(to node: ViewNode) -> String {
        var parts: [String] = [], current = node
        while let parent = current.parent {
            parts.append(component(of: current))
            if let rows = parent as? any _ForEachNodeProviding {
                let id = rows._entries.first { $0.1 === current }?.0 ?? parent.hotElement
                if let id { parts.append("#\(id)") }
            }
            current = parent
        }
        let index = runtimes.firstIndex { $0.runtime === node.runtime } ?? 0
        let presented = current === node.runtime.root ? "" : "/presented"
        return "\(index)" + presented + component(of: current) + parts.reversed().joined()
    }

    // MARK: While the new tree is made

    /// Gives a new node's storage the state of the node that was in its place.
    package func restore(_ node: ViewNode) {
        guard isKeeping, let storage = node.hotStorage else { return }
        let place = node is _AppPropertyNode ? "App" : path(to: node) + key(of: node)
        guard let index = saved[place]?.firstIndex(where: { !$0.node.isMounted || $0.node is _AppPropertyNode }),
              let old = saved[place]?.remove(at: index) else { return }
        let owner = node.hotType.map(name) ?? ""
        for (name, slot) in zip(storage.hotNames, storage.slots) where !forgets(owner, name) {
            guard let slot = slot as? any _HotStorage, let was = old.slots[name] as? any _HotStorage else { continue }
            slot.take(from: was, self)
        }
    }

    /// The app's value is made once for each version. What it stores without a property wrapper
    /// is kept here.
    package func adopt<A>(_ app: inout A, on node: ViewNode) {
        appNode = node
        if isKeeping, let old = self.app { mergeFields(of: old, into: &app) }
        self.app = app
    }

    private func forgets(_ owner: String, _ name: String) -> Bool {
        forget.contains(owner + "." + (name.hasPrefix("_") ? String(name.dropFirst()) : name))
    }

    func start<A: App>(_: A.Type) {
        if isKeeping {
            for (name, value) in values where !forget.contains(name) {
                if let old = oldValues[name] { value.set(old.get()) }
            }
        }
        guard let runtime = _appRemount?.runtime else { return }
        let apply: @MainActor () -> Void = { [weak runtime] in
            runtime?.mount(A._rootView())
            runtime?.setNeedsDisplay()
        }
        _appRemount = (runtime, apply)
        apply()
    }

    func replace() {
        oldValues = values
        values = [:]
        types = [:]
    }

    // MARK: After it is made

    func apply() {
        for runtime in runtimes.compactMap(\.runtime) {
            let trees: [ViewNode] = [runtime.root] + runtime.presentations.map { $0 as ViewNode }
            for tree in trees {
                for node in tree.descendants(where: { _ in true }) { node.invalidate() }
            }
            runtime.flush()
            runtime.setNeedsDisplay()
        }
        guard isKeeping else { return }
        for (place, screens) in stacks where !place.node.isMounted {
            guard let stack: NavigationStackNode = counterpart(of: place, in: stacks.map(\.place)), stack.entries.isEmpty else { continue }
            for screen in screens {
                switch screen {
                case .value(let value):
                    if let value = convert(value, to: AnyHashable.self) { stack.push(value: value) }
                case .link(let shown, let index):
                    let views = links(in: stack, to: shown)
                    if views.indices.contains(index) { stack.push(view: views[index]) }
                }
            }
        }
        for place in scrolled where !place.node.isMounted {
            if let old = place.node as? any _Scrollable, let new: any _HotScrolling = counterpart(of: place, in: scrolled) {
                new.contentOffset = old.contentOffset
            }
        }
        for runtime in runtimes.compactMap(\.runtime) { runtime.flush() }
    }

    private func screens(of stack: NavigationStackNode) -> [Screen] {
        stack.entries.compactMap { entry in
            switch entry.kind {
            case .value(let value): return .value(value)
            case .presented: return nil  // Its binding is state, and state comes back by itself.
            case .view:
                guard let view = entry.view else { return nil }
                let shown = name(view.viewType)
                let index = links(in: stack, to: shown).firstIndex { !_valuesDifferMemberwise($0.hotContent, view.hotContent) }
                return .link(shows: shown, index: index ?? 0)
            }
        }
    }

    private func links(in stack: NavigationStackNode, to shown: String) -> [AnyView] {
        stack.descendants { _ in true }.compactMap { (($0 as? any _HotNode)?.hotView as? any _HotLink)?.destination }
            .filter { name($0.viewType) == shown }
    }

    private func counterpart<T>(of place: Place, in places: [Place]) -> T? {
        let index = places.filter { $0.path == place.path && $0.node is T }.firstIndex { $0.node === place.node }
        guard let index else { return nil }
        var found: [T] = []
        func visit(_ node: ViewNode, _ path: String) {
            let path = path + component(of: node)
            if path == place.path, let match = node as? T { found.append(match) }
            guard place.path.hasPrefix(path) else { return }
            if let rows = node as? any _ForEachNodeProviding {
                for (id, child) in rows._entries { visit(child, path + "#\(id)") }
            } else {
                for child in node.structuralChildren { visit(child, path) }
            }
        }
        visit(place.node.runtime.root, "\(runtimes.firstIndex { $0.runtime === place.node.runtime } ?? 0)")
        return found.indices.contains(index) ? found[index] : nil
    }

    // MARK: Values

    /// A type's name without its module: `Stay.Row` for `PreviewApp.(unknown context at $1).Stay.Row`.
    fileprivate func name(_ type: Any.Type) -> String {
        if let known = names[ObjectIdentifier(type)] { return known }
        var result = "", token = "", rest = Substring(String(reflecting: type))
        func finish() {
            let parts = token.split(separator: ".")
            result += (parts.count > 1 ? parts.dropFirst() : parts[...]).joined(separator: ".")
            token = ""
        }
        while let character = rest.first {
            if character == "(", rest.hasPrefix("(unknown context") || rest.hasPrefix("(extension in"),
               let close = rest.firstIndex(of: ")") {
                rest = rest[rest.index(after: close)...]
                if rest.first == "." || rest.first == ":" { rest = rest.dropFirst() }
                continue
            }
            if character.isLetter || character.isNumber || character == "_" || character == "." {
                token.append(character)
            } else {
                finish()
                result.append(character)
            }
            rest = rest.dropFirst()
        }
        finish()
        names[ObjectIdentifier(type)] = result
        return result
    }

    private func isApp(_ type: Any.Type) -> Bool { String(reflecting: type).hasPrefix("PreviewApp") }

    /// Whether the value holds an object, the app's own or, with `foreign`, another module's.
    private func holdsObject(_ value: Any, foreign: Bool = false) -> Bool {
        let type = Swift.type(of: value)
        if let value = value as? any _HotContainer { return value.hotContents.contains { holdsObject($0, foreign: foreign) } }
        if type is AnyObject.Type { return isApp(type) != foreign }
        guard isApp(type), let fields = _HotFields.of(type) else { return false }
        return _HotFields.read(value, fields).values.contains { holdsObject($0, foreign: foreign) }
    }

    /// Puts what `old` holds into `value`, which its own code has just made. What `old` does not
    /// have, or what the edit changed, stays as made.
    fileprivate func merge<T>(_ old: Any, into value: inout T) {
        if type(of: old) is AnyObject.Type, type(of: value) is AnyObject.Type,
           name(type(of: old)) == name(type(of: value)), isApp(type(of: value)) {
            return merge(old, object: value)
        }
        if !(old is T), isApp(T.self), name(type(of: old)) == name(T.self), !(T.self is AnyObject.Type), _HotFields.isStruct(T.self) {
            return mergeFields(of: old, into: &value)
        }
        if let converted = convert(old, to: T.self) { value = converted }
    }

    fileprivate func merge(_ old: Any, object value: Any) {
        guard type(of: old) is AnyObject.Type, type(of: value) is AnyObject.Type, isApp(type(of: value)) else { return }
        let old = old as AnyObject, new = value as AnyObject
        guard old !== new, replaced[ObjectIdentifier(old)] == nil else { return }
        replaced[ObjectIdentifier(old)] = (old, new)
        guard let from = _HotFields.of(type(of: old)), let to = _HotFields.of(type(of: new)) else { return }
        mergeFields(_HotFields.read(old, from), owner: name(type(of: new)), to, at: Unmanaged.passUnretained(new).toOpaque())
        withExtendedLifetime(new) {}
    }

    private func mergeFields<T>(of old: Any, into value: inout T) {
        guard let from = _HotFields.of(type(of: old)), let to = _HotFields.of(T.self) else { return }
        let fields = _HotFields.read(old, from), owner = name(T.self)
        withUnsafeMutablePointer(to: &value) { mergeFields(fields, owner: owner, to, at: UnsafeMutableRawPointer($0)) }
    }

    private func mergeFields(_ old: [String: Any], owner: String, _ fields: [_HotFields.Field], at base: UnsafeMutableRawPointer) {
        for field in fields where field.isStrong && !forgets(owner, field.name) {
            guard let was = old[field.name], !(field.type is any DynamicProperty.Type), !keepsAsMade(field.type) else { continue }
            func open<F>(_: F.Type) {
                let place = (base + field.offset).assumingMemoryBound(to: F.self)
                // A timer or a subscription belongs to the version that made it.
                if holdsObject(was, foreign: true), !((place.pointee as? any _HotOptional)?.isNone ?? false) { return }
                if let published = place.pointee as? any _HotPublished, let was = was as? any _HotPublished {
                    var made: any _HotPublished = published
                    made.take(from: was, self)
                    if let made = made as? F { place.pointee = made }
                    return
                }
                merge(was, into: &place.pointee)
            }
            _openExistential(field.type, do: open)
        }
    }

    private func keepsAsMade(_ type: Any.Type) -> Bool {
        type == ObservationRegistrar.self || String(reflecting: type).contains("->")
    }

    /// `old` as a `T` of this version, or nil when that cannot be made without the app's code.
    fileprivate func convert<T>(_ old: Any, to type: T.Type) -> T? {
        if let container = type as? any _HotContainer.Type {
            if let old = old as? any _HotContainer { return container.make(from: old, self) as? T }
            return old as? T
        }
        let was = Swift.type(of: old)
        if let boxed = old as? AnyHashable, type == AnyHashable.self || type == Any.self {
            let base = boxed.base
            guard let current = types[name(Swift.type(of: base))], current != Swift.type(of: base) else { return old as? T }
            func open<C>(_: C.Type) -> Any? { convert(base, to: C.self) }
            return (_openExistential(current, do: open) as? AnyHashable) as? T
        }
        // Without a type of its own (`any Shape`), the value's type is looked up by its name.
        let current = _HotFields.isConcrete(type) && !(type is AnyObject.Type) ? type : types[name(was)] ?? was
        if current == was { return old as? T }
        guard name(current) == name(was) else { return old as? T }
        if was is AnyObject.Type { return convertObject(old as AnyObject, to: current) as? T }
        func open<C>(_: C.Type) -> Any? { _HotFields.isStruct(C.self) ? convertStruct(old, to: C.self) : convertEnum(old, to: C.self) }
        return _openExistential(current, do: open) as? T
    }

    private func convertObject(_ old: AnyObject, to type: Any.Type) -> AnyObject? {
        if let done = replaced[ObjectIdentifier(old)] { return done.new }
        guard let allocate, let from = _HotFields.of(Swift.type(of: old)), let to = _HotFields.of(type) else { return nil }
        let metadata = unsafeBitCast(type, to: UnsafeRawPointer.self), words = 2 * MemoryLayout<Int>.size
        let size = Int(metadata.load(fromByteOffset: words + 8, as: UInt32.self))
        let mask = Int(metadata.load(fromByteOffset: words + 12, as: UInt16.self))
        let memory = allocate(metadata, size, mask)
        let new = Unmanaged<AnyObject>.fromOpaque(memory).takeRetainedValue()
        // Known before its fields are, because one of them may lead back here.
        replaced[ObjectIdentifier(old)] = (old, new)
        if fill(memory, to, from: _HotFields.read(old, from)) { return new }
        // Half made: it can never be released.
        _ = Unmanaged.passRetained(new)
        replaced[ObjectIdentifier(old)] = nil
        return nil
    }

    private func convertStruct<T>(_ old: Any, to type: T.Type) -> T? {
        guard let from = _HotFields.of(Swift.type(of: old)), let to = _HotFields.of(type) else { return nil }
        let memory = UnsafeMutablePointer<T>.allocate(capacity: 1)
        defer { memory.deallocate() }
        return fill(UnsafeMutableRawPointer(memory), to, from: _HotFields.read(old, from)) ? memory.move() : nil
    }

    private func fill(_ base: UnsafeMutableRawPointer, _ fields: [_HotFields.Field], from old: [String: Any]) -> Bool {
        for field in fields {
            func open<F>(_: F.Type) -> Bool {
                let place = base + field.offset
                guard field.isStrong else {
                    // A weak reference starts out empty.
                    place.initializeMemory(as: UInt8.self, repeating: 0, count: MemoryLayout<F>.size)
                    return true
                }
                let value: F?
                if F.self == ObservationRegistrar.self {
                    value = ObservationRegistrar() as? F
                } else if let was = old[field.name] {
                    value = convert(was, to: F.self)
                } else {
                    value = (F.self as? any _HotOptional.Type)?.none as? F
                }
                guard let value else { return false }
                place.initializeMemory(as: F.self, to: value)
                return true
            }
            guard _openExistential(field.type, do: open) else { return false }
        }
        return true
    }

    private func convertEnum<T>(_ old: Any, to type: T.Type) -> T? {
        guard let (label, payload) = _HotEnum.read(old), let tag = _HotEnum.cases(of: type)?.firstIndex(where: { $0.name == label }),
              let new = _HotEnum.cases(of: type)?[tag], (new.payload == nil) == (payload == nil), !new.isIndirect else { return nil }
        let memory = UnsafeMutablePointer<T>.allocate(capacity: 1)
        defer { memory.deallocate() }
        if let type = new.payload, let payload {
            func open<P>(_: P.Type) -> Bool {
                guard let value = convert(payload, to: P.self) else { return false }
                UnsafeMutableRawPointer(memory).initializeMemory(as: P.self, to: value)
                return true
            }
            guard _openExistential(type, do: open) else { return nil }
        }
        _HotEnum.inject(tag, into: UnsafeMutableRawPointer(memory), type)
        return memory.move()
    }
}

// MARK: - Storage that is kept

@MainActor
private protocol _HotStorage: AnyObject {
    func take(from old: any _HotStorage, _ hot: _HotReload)
}

extension StateBox: _HotStorage {
    fileprivate func take(from old: any _HotStorage, _ hot: _HotReload) {
        guard let old = old as? any _HotState else { return }
        old.give(to: self, hot)
    }
}

@MainActor
private protocol _HotState: AnyObject {
    func give<T>(to new: StateBox<T>, _ hot: _HotReload)
}

extension StateBox: _HotState {
    fileprivate func give<T>(to new: StateBox<T>, _ hot: _HotReload) {
        // A value that nothing has set yet is the default, and the new code has its own.
        guard hotWritten || hot.holds(value) else { return }
        var made = new.value
        hot.merge(value, into: &made)
        new.value = made
        new.hotWritten = hotWritten
    }
}

extension _StateObjectBox: _HotStorage {
    fileprivate func take(from old: any _HotStorage, _ hot: _HotReload) {
        if let old = old as? any _HotObject { hot.merge(old.hotObject, object: object) }
    }
}

@MainActor
private protocol _HotObject { var hotObject: Any { get } }

extension _StateObjectBox: _HotObject { fileprivate var hotObject: Any { object } }

extension _HotReload {
    fileprivate func holds(_ value: Any) -> Bool { holdsObject(value) }
}

@MainActor
private protocol _HotScrolling: AnyObject { var contentOffset: CGPoint { get set } }

extension ScrollNode: _HotScrolling {}

@MainActor
private protocol _HotNode { var hotView: Any { get } }

extension TypedNode: _HotNode { fileprivate var hotView: Any { view } }

@MainActor
private protocol _HotLink { var destination: AnyView? { get } }

extension NavigationLink: _HotLink {}

extension AnyView {
    @MainActor
    fileprivate var hotContent: Any {
        struct Content: _AnyViewVisitor {
            func visit<V: View>(_ view: V) -> Any { view }
        }
        var content = Content()
        return visit(&content)
    }
}

// MARK: - Values made of other values

@MainActor
private protocol _HotContainer {
    var hotContents: [Any] { get }
    static func make(from old: any _HotContainer, _ hot: _HotReload) -> Any?
}

@MainActor
private protocol _HotOptional: _HotContainer {
    var isNone: Bool { get }
    static var none: Any { get }
}

extension Optional: _HotContainer, _HotOptional {
    fileprivate var isNone: Bool { self == nil }
    fileprivate static var none: Any { Optional<Wrapped>(nilLiteral: ()) as Any }
    fileprivate var hotContents: [Any] { map { [$0] } ?? [] }
    fileprivate static func make(from old: any _HotContainer, _ hot: _HotReload) -> Any? {
        guard let value = old.hotContents.first else { return none }
        return hot.convert(value, to: Wrapped.self).map { Self.some($0) as Any }
    }
}

extension Array: _HotContainer {
    fileprivate var hotContents: [Any] { map { $0 } }
    fileprivate static func make(from old: any _HotContainer, _ hot: _HotReload) -> Any? {
        if let same = old as? Self, !hot.isApp(anyIn: old) { return same }
        var result: Self = []
        for value in old.hotContents {
            guard let value = hot.convert(value, to: Element.self) else { return nil }
            result.append(value)
        }
        return result
    }
}

extension Set: _HotContainer {
    fileprivate var hotContents: [Any] { map { $0 } }
    fileprivate static func make(from old: any _HotContainer, _ hot: _HotReload) -> Any? {
        var result: Self = []
        for value in old.hotContents {
            guard let value = hot.convert(value, to: Element.self) else { return nil }
            result.insert(value)
        }
        return result
    }
}

extension Dictionary: _HotContainer {
    fileprivate var hotContents: [Any] { flatMap { [$0.key as Any, $0.value as Any] } }
    fileprivate static func make(from old: any _HotContainer, _ hot: _HotReload) -> Any? {
        let contents = old.hotContents
        var result: Self = [:]
        for index in stride(from: 0, to: contents.count, by: 2) {
            guard let key = hot.convert(contents[index], to: Key.self),
                  let value = hot.convert(contents[index + 1], to: Value.self) else { return nil }
            result[key] = value
        }
        return result
    }
}

extension _HotReload {
    fileprivate func isApp(anyIn container: any _HotContainer) -> Bool {
        container.hotContents.contains { value in
            (value as? any _HotContainer).map { isApp(anyIn: $0) } ?? (types[name(Swift.type(of: value))] != nil)
        }
    }
}

@MainActor
private protocol _HotPublished {
    var hotValue: Any { get }
    mutating func take(from old: any _HotPublished, _ hot: _HotReload)
}

extension Published: _HotPublished {
    fileprivate var hotValue: Any { _HotFields.of(Self.self).flatMap { _HotFields.read(self, $0)["stored"] } as Any }
    fileprivate mutating func take(from old: any _HotPublished, _ hot: _HotReload) {
        guard var value = hotValue as? Value else { return }
        hot.merge(old.hotValue, into: &value)
        self = Published(wrappedValue: value)
    }
}

// MARK: - Reflection

@_silgen_name("swift_reflectionMirror_recursiveCount")
private func _hotFieldCount(_: Any.Type) -> Int
@_silgen_name("swift_reflectionMirror_recursiveChildOffset")
private func _hotFieldOffset(_: Any.Type, index: Int) -> Int
private struct _HotFieldMetadata {
    let name: UnsafePointer<CChar>? = nil
    let free: (@convention(c) (UnsafePointer<CChar>?) -> Void)? = nil
    let isStrong = false
    let isVar = false
}
@_silgen_name("swift_reflectionMirror_recursiveChildMetadata")
private func _hotFieldType(_: Any.Type, index: Int, metadata: UnsafeMutablePointer<_HotFieldMetadata>) -> Any.Type

@MainActor
private enum _HotFields {
    struct Field {
        let name: String
        let type: Any.Type
        let offset: Int
        let isStrong: Bool
    }

    private static var known: [ObjectIdentifier: [Field]] = [:]

    // MetadataKind in the Swift ABI.
    static func kind(_ type: Any.Type) -> Int { unsafeBitCast(type, to: UnsafePointer<Int>.self).pointee }
    static func isStruct(_ type: Any.Type) -> Bool { kind(type) == 0x200 }
    static func isConcrete(_ type: Any.Type) -> Bool { kind(type) != 0x303 }

    /// The stored fields of a struct or class.
    static func of(_ type: Any.Type) -> [Field]? {
        guard isStruct(type) || type is AnyObject.Type else { return nil }
        if let fields = known[ObjectIdentifier(type)] { return fields }
        let fields = (0..<_hotFieldCount(type)).map { index in
            var metadata = _HotFieldMetadata()
            let field = _hotFieldType(type, index: index, metadata: &metadata)
            defer { metadata.free?(metadata.name) }
            return Field(name: metadata.name.map { String(cString: $0) } ?? "", type: field,
                         offset: _hotFieldOffset(type, index: index), isStrong: metadata.isStrong)
        }
        known[ObjectIdentifier(type)] = fields
        return fields
    }

    static func read(_ value: Any, _ fields: [Field]) -> [String: Any] {
        func gather(_ base: UnsafeRawPointer) -> [String: Any] {
            var result: [String: Any] = [:]
            for field in fields where field.isStrong {
                func open<F>(_: F.Type) { result[field.name] = (base + field.offset).assumingMemoryBound(to: F.self).pointee }
                _openExistential(field.type, do: open)
            }
            return result
        }
        if type(of: value) is AnyObject.Type {
            let object = value as AnyObject
            return withExtendedLifetime(object) { gather(UnsafeRawPointer(Unmanaged.passUnretained(object).toOpaque())) }
        }
        func open<V>(_ value: V) -> [String: Any] { withUnsafePointer(to: value) { gather(UnsafeRawPointer($0)) } }
        return _openExistential(value, do: open)
    }
}

/// Enums by the names of their cases, from the type's own description in the Swift ABI.
@MainActor
private enum _HotEnum {
    struct Case {
        let name: String
        let payload: Any.Type?
        let isIndirect: Bool
    }

    /// In the order of their tags: the ones with a payload come first.
    static func cases(of type: Any.Type) -> [Case]? {
        guard _HotFields.kind(type) == 0x201 else { return nil }
        let metadata = unsafeBitCast(type, to: UnsafeRawPointer.self)
        let descriptor = metadata.load(fromByteOffset: MemoryLayout<Int>.size, as: UnsafeRawPointer.self)
        // Flags, parent, name and access function come before the fields.
        guard let fields = follow(descriptor + 16) else { return nil }
        let size = Int(fields.load(fromByteOffset: 10, as: UInt16.self)), count = Int(fields.load(fromByteOffset: 12, as: UInt32.self))
        return (0..<count).map { index in
            let record = fields + 16 + index * size
            let name = follow(record + 8).map { String(cString: $0.assumingMemoryBound(to: CChar.self)) } ?? ""
            let payload = follow(record + 4).flatMap { mangled in
                _getTypeByMangledNameInContext(mangled.assumingMemoryBound(to: UInt8.self), UInt(length(mangled)),
                                               genericContext: descriptor, genericArguments: metadata + 2 * MemoryLayout<Int>.size)
            }
            return Case(name: name, payload: payload, isIndirect: record.load(as: UInt32.self) & 1 != 0)
        }
    }

    private static func follow(_ field: UnsafeRawPointer) -> UnsafeRawPointer? {
        let offset = Int(field.load(as: Int32.self))
        return offset == 0 ? nil : field + offset
    }

    private static func length(_ name: UnsafeRawPointer) -> Int {
        var at = 0
        while true {
            switch name.load(fromByteOffset: at, as: UInt8.self) {
            case 0: return at
            case 0x01...0x17: at += 5
            case 0x18...0x1F: at += 1 + MemoryLayout<Int>.size
            default: at += 1
            }
        }
    }

    private typealias Read = @convention(c) (UnsafeRawPointer, UnsafeRawPointer) -> UInt32
    private typealias Project = @convention(c) (UnsafeMutableRawPointer, UnsafeRawPointer) -> Void
    private typealias Inject = @convention(c) (UnsafeMutableRawPointer, UInt32, UnsafeRawPointer) -> Void

    /// The value witnesses that only enums have, after eight functions, two sizes and two numbers.
    private static func witness(_ index: Int, _ type: Any.Type) -> UnsafeRawPointer {
        let metadata = unsafeBitCast(type, to: UnsafeRawPointer.self), word = MemoryLayout<Int>.size
        let table = metadata.load(fromByteOffset: -word, as: UnsafeRawPointer.self)
        return table.load(fromByteOffset: (10 + index) * word + 8, as: UnsafeRawPointer.self)
    }

    static func read(_ value: Any) -> (name: String, payload: Any?)? {
        let type = Swift.type(of: value), metadata = unsafeBitCast(type, to: UnsafeRawPointer.self)
        guard let cases = cases(of: type) else { return nil }
        func open<V>(_ value: V) -> (String, Any?)? {
            let memory = UnsafeMutablePointer<V>.allocate(capacity: 1)
            memory.initialize(to: value)
            defer { memory.deallocate() }
            let tag = Int(unsafeBitCast(witness(0, type), to: Read.self)(UnsafeRawPointer(memory), metadata))
            guard cases.indices.contains(tag), !cases[tag].isIndirect else { memory.deinitialize(count: 1); return nil }
            guard let payload = cases[tag].payload else { return (cases[tag].name, nil) }
            unsafeBitCast(witness(1, type), to: Project.self)(UnsafeMutableRawPointer(memory), metadata)
            func take<P>(_: P.Type) -> Any { UnsafeMutableRawPointer(memory).assumingMemoryBound(to: P.self).move() }
            return (cases[tag].name, _openExistential(payload, do: take))
        }
        return _openExistential(value, do: open)
    }

    static func inject(_ tag: Int, into memory: UnsafeMutableRawPointer, _ type: Any.Type) {
        unsafeBitCast(witness(2, type), to: Inject.self)(memory, UInt32(tag), unsafeBitCast(type, to: UnsafeRawPointer.self))
    }
}

// MARK: - What each version of the app calls (plan.py writes the calls)

@MainActor public func _tetherHotType(_ name: String, _ type: Any.Type) { _HotReload.shared.types[name] = type }

@MainActor public func _tetherHotValue(_ name: String, _ get: @escaping @MainActor () -> Any, _ set: @escaping @MainActor (Any) -> Void) {
    _HotReload.shared.values[name] = .init(get: get, set: set)
}

@MainActor public func _tetherHotMerge<T>(_ old: Any, into value: inout T) { _HotReload.shared.merge(old, into: &value) }
@MainActor public func _tetherHotMerge(_ old: Any, object: Any) { _HotReload.shared.merge(old, object: object) }
@MainActor public func _tetherHotStart<A: App>(_ app: A.Type) { _HotReload.shared.start(app) }

#if os(WASI)
// MARK: - What the page calls (hot.js)

@_expose(wasm, "tether_hot_prepare")
@_cdecl("tether_hot_prepare")
public func _tetherHotPrepare(_ allocate: UInt) {
    MainActor.assumeIsolated {
        _HotReload.shared.allocate = unsafeBitCast(allocate, to: (@convention(c) (UnsafeRawPointer, Int, Int) -> UnsafeMutableRawPointer).self)
    }
}

/// `forget` lists the stored properties that start over, one on each line.
@_expose(wasm, "tether_hot_begin")
@_cdecl("tether_hot_begin")
public func _tetherHotBegin(_ keep: Bool, _ forget: UnsafePointer<CChar>) {
    let names = Set(String(cString: forget).split(separator: "\n").map(String.init))
    MainActor.assumeIsolated { _HotReload.shared.begin(keep: keep, forget: names) }
}

@_expose(wasm, "tether_hot_replace")
@_cdecl("tether_hot_replace")
public func _tetherHotReplace() { MainActor.assumeIsolated { _HotReload.shared.replace() } }

@_expose(wasm, "tether_hot_apply")
@_cdecl("tether_hot_apply")
public func _tetherHotApply() { MainActor.assumeIsolated { _HotReload.shared.apply() } }

@_expose(wasm, "tether_hot_end")
@_cdecl("tether_hot_end")
public func _tetherHotEnd() { MainActor.assumeIsolated { _HotReload.shared.end() } }
#endif
