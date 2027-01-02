// Shows one of the app's previews in the app's place (Tools/tether-preview/swiftui/hot).
//
// The compiler makes every `#Preview` a type that nothing can name. It is found by what it conforms to,
// in the records that the compiler writes for each module. A `PreviewProvider` has a name, so plan.py
// writes a call for it.
import UIKitWebCore
import WebFoundation

@MainActor
final class _HotPreviews {
    static let shared = _HotPreviews()

    struct Preview {
        var id = ""
        let name: String?
        let file: String
        let line: Int
        var size: CGSize?
        var isLandscape = false
        let view: @MainActor () -> AnyView
    }

    /// Those in the app's packages stay when a new version of the app comes.
    private var packages: [Preview] = []
    private var app: [Preview] = []
    private var selected: (id: String, file: String, line: Int)?

    var isShowing: Bool { selected != nil }

    /// By file and line, each with an identifier that stays the same while the lines around it move.
    var all: [Preview] {
        var used: [String: Int] = [:]
        return (app + packages).sorted { ($0.file, $0.line) < ($1.file, $1.line) }.map { preview in
            var preview = preview
            let id = preview.file + (preview.name.map { "/" + $0 } ?? "")
            used[id, default: 0] += 1
            preview.id = used[id] == 1 ? id : "\(id) \(used[id]!)"
            return preview
        }
    }

    /// What is selected. After an edit has renamed it, that is the one which is now in its place.
    var shown: Preview? {
        guard let selected else { return nil }
        let all = all
        let found = all.first { $0.id == selected.id }
            ?? all.filter { $0.file == selected.file }.min { abs($0.line - selected.line) < abs($1.line - selected.line) }
        if let found { self.selected = (found.id, found.file, found.line) }
        return found
    }

    /// `line` is where it was when it was chosen, for an app that opens again after an edit has renamed it.
    func select(_ id: String, line: Int) {
        // The app's own code may not be there yet. An identifier begins with the file's name.
        let found = all.first { $0.id == id }, file = id.components(separatedBy: ".swift")[0] + ".swift"
        selected = id.isEmpty ? nil : (id, found?.file ?? file, found?.line ?? line)
    }

    func add(_ preview: Preview, isApp: Bool) {
        if isApp { app.append(preview) } else { packages.append(preview) }
    }

    /// Reads a module's previews. `records` are its relative pointers to what conforms to a protocol.
    /// A version of the app brings all of its own.
    func find(in records: UnsafeRawBufferPointer, isApp: Bool) {
        if isApp { app = [] }
        guard let base = records.baseAddress else { return }
        for offset in stride(from: 0, to: records.count, by: 4) {
            guard let record = follow(base + offset), let conformed = follow(record), name(of: conformed) == "_PreviewRegistration",
                  // How the record names the type: by its descriptor, or by a pointer to that.
                  let field = follow(record + 4), case let reference = (record.load(fromByteOffset: 12, as: UInt32.self) >> 3) & 7,
                  reference < 2 else { continue }
            let descriptor = reference == 0 ? field : field.load(as: UnsafeRawPointer.self)
            guard let type = type(describedBy: descriptor) as? any _PreviewRegistration.Type else { continue }
            let preview = type.preview
            add(Preview(name: preview.name, file: preview.file.split(separator: "/").last.map(String.init) ?? preview.file,
                        line: preview.line, size: preview.fixedSize, isLandscape: preview.isLandscape) { preview.makeView() },
                isApp: isApp)
        }
    }

    /// A relative pointer. Its lowest bit says that it leads to a pointer to the thing.
    private func follow(_ field: UnsafeRawPointer) -> UnsafeRawPointer? {
        let offset = Int(field.load(as: Int32.self))
        guard offset != 0 else { return nil }
        let target = field + (offset & ~1)
        return offset & 1 == 0 ? target : target.load(as: UnsafeRawPointer?.self)
    }

    /// Its relative pointer has no such bit, as a name can begin at any address.
    private func name(of descriptor: UnsafeRawPointer) -> String {
        let field = descriptor + 8
        return String(cString: (field + Int(field.load(as: Int32.self))).assumingMemoryBound(to: CChar.self))
    }

    /// The compiler's own name for a type can be a reference to its descriptor: a 1, and how far away it is.
    private func type(describedBy descriptor: UnsafeRawPointer) -> Any.Type? {
        let name = UnsafeMutableRawPointer.allocate(byteCount: 5, alignment: 1)
        defer { name.deallocate() }
        name.storeBytes(of: 1, as: UInt8.self)
        (name + 1).storeBytes(of: Int32(descriptor - UnsafeRawPointer(name + 1)), as: Int32.self)
        return _getTypeByMangledNameInContext(name.assumingMemoryBound(to: UInt8.self), 5, genericContext: nil, genericArguments: nil)
    }
}

extension _Preview {
    fileprivate var isLandscape: Bool {
        traits.contains { if case .orientation(let name) = $0.kind { name.hasPrefix("landscape") } else { false } }
    }
}

/// The app that runs while a preview is selected.
struct _HotPreviewApp: App {
    var body: some Scene {
        WindowGroup {
            if let preview = _HotPreviews.shared.shown {
                if let size = preview.size {
                    preview.view().frame(width: size.width, height: size.height)
                } else {
                    preview.view()
                }
            } else {
                Text("This preview is not in the app any more.").foregroundStyle(.secondary)
            }
        }
    }
}

@MainActor public func _tetherHotPreview<P: PreviewProvider>(_ file: String, _ line: Int, _ name: String, _: P.Type) {
    _HotPreviews.shared.add(.init(name: name, file: file, line: line) { AnyView(P.previews) }, isApp: true)
}

@MainActor public func _tetherHotTakeOver<A: App>(_ app: A.Type) {
    if _HotPreviews.shared.isShowing {
        _HotReload.shared.takeOver(_HotPreviewApp.self)
    } else {
        _HotReload.shared.takeOver(app)
    }
}

/// The views of the app's source at a point of the page, from the innermost to the outermost.
@MainActor
private func views(at point: CGPoint) -> [_HotView] {
    if let runtime = _appRemount?.runtime { return runtime.hotViews(at: point) }
    // A UIKit app has one of these for each hosting controller.
    guard let window = UIKitScene.shared.windows.last(where: { !$0.isHidden }) else { return [] }
    var view = window.hitTest(point, with: nil)
    while let current = view {
        if let hosting = current as? any _HotHosting {
            return hosting.runtime.hotViews(at: hosting.convert(point, from: window)).map {
                $0.moved(to: hosting.convert(CGPoint(x: $0.x, y: $0.y), to: window))
            }
        }
        view = current.superview
    }
    return []
}

/// The page frees it.
private func json(_ value: some Encodable) -> UnsafeMutablePointer<CChar>? {
    (try? JSONEncoder().encode(value)).flatMap { strdup(String(decoding: $0, as: UTF8.self)) }
}

#if os(WASI)
// MARK: - What the page calls (hot.js)

/// The views at a point as JSON, each with its line.
@_expose(wasm, "tether_hot_views")
@_cdecl("tether_hot_views")
public func _tetherHotViews(_ x: Double, _ y: Double) -> UnsafeMutablePointer<CChar>? {
    json(MainActor.assumeIsolated { views(at: CGPoint(x: x, y: y)) })
}

@_expose(wasm, "tether_previews_find")
@_cdecl("tether_previews_find")
public func _tetherPreviewsFind(_ start: UInt, _ stop: UInt, _ isApp: Bool) {
    MainActor.assumeIsolated {
        _HotPreviews.shared.find(in: UnsafeRawBufferPointer(start: UnsafeRawPointer(bitPattern: start), count: Int(stop - start)), isApp: isApp)
    }
}

/// Selects the preview with this identifier, which was at `line`, or the app if it is empty.
@_expose(wasm, "tether_previews_select")
@_cdecl("tether_previews_select")
public func _tetherPreviewsSelect(_ id: UnsafePointer<CChar>, _ line: Int) {
    let id = String(cString: id)
    MainActor.assumeIsolated { _HotPreviews.shared.select(id, line: line) }
}

/// Opens the selected preview as if it were the app, whose own start does not run.
@_expose(wasm, "tether_previews_launch")
@_cdecl("tether_previews_launch")
public func _tetherPreviewsLaunch() { MainActor.assumeIsolated { _HotPreviewApp.main() } }

/// Shows the selected preview in place of what runs. Returns whether that is possible.
@_expose(wasm, "tether_previews_show")
@_cdecl("tether_previews_show")
public func _tetherPreviewsShow() -> Bool {
    MainActor.assumeIsolated {
        guard _appRemount != nil else { return false }
        _HotReload.shared.takeOver(_HotPreviewApp.self)
        return true
    }
}

/// Takes the language that the page has now, for what is made next. The app's catalogs say whether it
/// has that language. One that is written from right to left turns the app around, as on a device.
@_expose(wasm, "tether_hot_language")
@_cdecl("tether_hot_language")
public func _tetherHotLanguage(_ language: UnsafePointer<CChar>) {
    let language = String(cString: language)
    MainActor.assumeIsolated {
        Locale._hostIdentifier = language
        Locale._hostPreferredLanguages = [language]
        let shown = Bundle.main.preferredLocalizations.first?.prefix { $0 != "-" && $0 != "_" } ?? "en"
        _appRemount?.runtime.updateRootEnvironment {
            $0.locale = .current
            $0.layoutDirection = ["ar", "fa", "he", "ur"].contains(shown) ? .rightToLeft : .leftToRight
        }
    }
}

/// The app's previews and languages as JSON.
@_expose(wasm, "tether_previews_list")
@_cdecl("tether_previews_list")
public func _tetherPreviewsList() -> UnsafeMutablePointer<CChar>? {
    struct Item: Encodable { let id: String, name: String?, file: String, line: Int, isLandscape: Bool }
    struct List: Encodable { let shown: String?, previews: [Item], languages: [String] }
    let list = MainActor.assumeIsolated {
        let previews = _HotPreviews.shared
        return List(shown: previews.shown?.id, previews: previews.all.map {
            Item(id: $0.id, name: $0.name, file: $0.file, line: $0.line, isLandscape: $0.isLandscape)
        }, languages: Bundle.main.localizations)
    }
    return json(list)
}
#endif
