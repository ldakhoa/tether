import Foundation

/// Reading and writing theme files. The schema is documented in the package's `README.md`
/// ("Theme files").
///
/// Two inputs are accepted:
/// - Tether theme files (`"format": "tether-theme"`, `"version": 1`), which `export` writes.
/// - Palette JSON in the shape of the bundled catalogue (`{"light": {"accent", "ink", "surface",
///   "semanticColors": {"diffAdded", "diffRemoved"}, "palette": {...}, "opaqueWindows"}, "dark": …}`),
///   either with both variants or as a single variant object. This is the format theme authors
///   already pass around for the palettes in the catalogue.
public enum ThemeFile {
    public static let format = "tether-theme"
    public static let version = 1
    /// Files bigger than this are refused before parsing.
    public static let maximumFileSize = 64 * 1024
    public static let maximumNameLength = 60
    /// Ink against surface below this is rejected: the author almost certainly swapped or mistyped a colour.
    public static let minimumInkContrast = 3.0

    // MARK: Import

    /// Parses and validates a theme file. The result is a `.custom` theme; its id comes from the
    /// file's `id`, or from its name.
    public static func decode(_ data: Data, suggestedName: String? = nil) throws(ThemeImportError) -> Theme {
        guard data.count <= maximumFileSize else { throw .fileTooLarge(bytes: data.count) }
        let object: Any
        do {
            object = try JSONSerialization.jsonObject(with: data)
        } catch {
            throw .notJSON
        }
        guard let root = object as? [String: Any] else { throw .notATheme }
        if root["format"] != nil {
            return try decodeTether(root)
        }
        return try decodeCodexPalette(root, suggestedName: suggestedName)
    }

    private static func decodeTether(_ root: [String: Any]) throws(ThemeImportError) -> Theme {
        guard root["format"] as? String == format else {
            throw .notATheme
        }
        guard let version = root["version"] as? Int else { throw .missingValue(path: "version") }
        guard version == Self.version else { throw .unsupportedVersion(version) }
        let name = try validatedName(root["name"])
        let id = try validatedID(root["id"], name: name)
        let light = try variant(root, key: "light", scheme: .light, codex: false)
        let dark = try variant(root, key: "dark", scheme: .dark, codex: false)
        guard light != nil || dark != nil else { throw .noAppearances }
        return Theme(id: id, name: name, source: .custom, light: light, dark: dark)
    }

    /// Reads palette JSON in the catalogue's shape (see the type's documentation).
    static func decodeCodexPalette(
        _ root: [String: Any],
        suggestedName: String?,
        id: String? = nil,
        source: Theme.Source = .custom
    ) throws(ThemeImportError) -> Theme {
        var root = root
        // A single variant: decide light or dark from its surface.
        if root["light"] == nil, root["dark"] == nil, root["surface"] != nil {
            let surface = try color(root["surface"], path: "surface", required: true)!
            var wrapped: [String: Any] = [surface.oklch.l < 0.6 ? "dark" : "light": root]
            wrapped["name"] = root["name"]
            wrapped["label"] = root["label"]
            root = wrapped
        }
        guard root["light"] != nil || root["dark"] != nil else { throw .notATheme }
        let name = try validatedName(root["name"] ?? root["label"] ?? suggestedName ?? "Imported Theme")
        let resolvedID: String
        if let id { resolvedID = id } else { resolvedID = try validatedID(root["id"], name: name) }
        let light = try variant(root, key: "light", scheme: .light, codex: true)
        let dark = try variant(root, key: "dark", scheme: .dark, codex: true)
        guard light != nil || dark != nil else { throw .noAppearances }
        return Theme(id: resolvedID, name: name, source: source, light: light, dark: dark)
    }

    private static func variant(_ root: [String: Any], key: String, scheme: ThemeScheme, codex: Bool) throws(ThemeImportError) -> ThemePalette? {
        guard let raw = root[key], !(raw is NSNull) else { return nil }
        guard let object = raw as? [String: Any] else { throw .invalidValue(path: key, expected: "an object") }
        let accent = try color(object["accent"], path: "\(key).accent", required: true)!
        let ink = try color(object["ink"], path: "\(key).ink", required: true)!
        let surface = try color(object["surface"], path: "\(key).surface", required: true)!

        var palette = ThemePalette(accent: accent, ink: ink, surface: surface)
        if palette.naturalScheme != scheme {
            throw .wrongAppearance(path: "\(key).surface", scheme: scheme)
        }
        let inkContrast = ink.contrastRatio(with: surface)
        if inkContrast < minimumInkContrast {
            throw .lowInkContrast(path: key, ratio: inkContrast)
        }

        if codex {
            let semantic = object["semanticColors"] as? [String: Any] ?? [:]
            let named = object["palette"] as? [String: Any] ?? [:]
            let added = try color(semantic["diffAdded"], path: "\(key).semanticColors.diffAdded")
            let removed = try color(semantic["diffRemoved"], path: "\(key).semanticColors.diffRemoved")
            let green = try color(named["green"], path: "\(key).palette.green")
            let red = try color(named["red"], path: "\(key).palette.red")
            let yellow = try color(named["yellow"], path: "\(key).palette.yellow")
            let orange = try color(named["orange"], path: "\(key).palette.orange")
            // Diff colours are only used for status when they look like the status they stand in for:
            // some palettes use their text colour or a grey for diff lines.
            palette.success = green ?? added.flatMap { looks($0, hue: 80...200) }
            palette.error = red ?? removed.flatMap { looks($0, hue: 0...50, or: 330...360) }
            palette.warning = yellow ?? orange
            palette.opaqueSidebar = object["opaqueWindows"] as? Bool ?? false
        } else {
            palette.success = try color(object["success"], path: "\(key).success")
            palette.warning = try color(object["warning"], path: "\(key).warning")
            palette.error = try color(object["error"], path: "\(key).error")
            if let opaque = object["opaqueSidebar"], !(opaque is NSNull) {
                guard let opaque = opaque as? Bool else {
                    throw .invalidValue(path: "\(key).opaqueSidebar", expected: "true or false")
                }
                palette.opaqueSidebar = opaque
            }
            if let variantName = object["variantName"], !(variantName is NSNull) {
                guard let variantName = variantName as? String, !variantName.isEmpty, variantName.count <= maximumNameLength else {
                    throw .invalidValue(path: "\(key).variantName", expected: "a name of 1–\(maximumNameLength) characters")
                }
                palette.variantName = variantName
            }
            if let tokens = object["tokens"], !(tokens is NSNull) {
                guard let tokens = tokens as? [String: Any] else {
                    throw .invalidValue(path: "\(key).tokens", expected: "an object of token names to colours")
                }
                for (name, value) in tokens.sorted(by: { $0.key < $1.key }) {
                    guard let token = ThemeToken(rawValue: name) else {
                        throw .unknownToken(path: "\(key).tokens", name: name)
                    }
                    palette.overrides[token] = try color(value, path: "\(key).tokens.\(name)", required: true)
                }
            }
        }
        return palette
    }

    private static func looks(_ color: SRGBColor, hue: ClosedRange<Double>, or other: ClosedRange<Double>? = nil) -> SRGBColor? {
        let lch = color.oklch
        guard lch.c >= 0.06 else { return nil }
        return hue.contains(lch.h) || (other?.contains(lch.h) ?? false) ? color : nil
    }

    private static func color(_ value: Any?, path: String, required: Bool = false) throws(ThemeImportError) -> SRGBColor? {
        guard let value, !(value is NSNull) else {
            if required { throw .missingValue(path: path) }
            return nil
        }
        guard let text = value as? String, let color = SRGBColor(hex: text) else {
            throw .invalidColor(path: path, value: "\(value)")
        }
        guard color.isOpaque else { throw .translucentColor(path: path) }
        return color
    }

    private static func validatedName(_ value: Any?) throws(ThemeImportError) -> String {
        guard let value, !(value is NSNull) else { throw .missingValue(path: "name") }
        guard let name = (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty,
            name.count <= maximumNameLength
        else {
            throw .invalidValue(path: "name", expected: "a name of 1–\(maximumNameLength) characters")
        }
        return name
    }

    private static func validatedID(_ value: Any?, name: String) throws(ThemeImportError) -> String {
        guard let value, !(value is NSNull) else { return slug(name) }
        guard let id = value as? String, isValidID(id) else {
            throw .invalidValue(path: "id", expected: "1–64 lowercase letters, digits and hyphens")
        }
        return id
    }

    static func isValidID(_ id: String) -> Bool {
        !id.isEmpty && id.count <= 64 && id.allSatisfy { ($0.isASCII && ($0.isLowercase || $0.isNumber)) || $0 == "-" }
    }

    /// "Rosé Pine Moon" → "rose-pine-moon".
    public static func slug(_ name: String) -> String {
        let folded = name.folding(options: [.diacriticInsensitive, .caseInsensitive], locale: Locale(identifier: "en_US_POSIX")).lowercased()
        var slug = ""
        for character in folded {
            if character.isASCII, character.isLetter || character.isNumber {
                slug.append(character)
            } else if !slug.hasSuffix("-"), !slug.isEmpty {
                slug.append("-")
            }
        }
        while slug.hasSuffix("-") { slug.removeLast() }
        return slug.isEmpty ? "theme" : String(slug.prefix(64))
    }

    // MARK: Export

    /// The theme as a Tether theme file (pretty-printed, keys sorted). Not available for System.
    public static func encode(_ theme: Theme) -> Data {
        // Sorted keys and no escaped slashes keep files diffable; the object only holds strings,
        // numbers and booleans, so serialisation cannot fail.
        try! JSONSerialization.data(withJSONObject: jsonObject(theme), options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])
    }

    static func jsonObject(_ theme: Theme) -> [String: Any] {
        var object: [String: Any] = ["format": format, "version": version, "id": theme.id, "name": theme.name]
        if let light = theme.light { object["light"] = jsonObject(light) }
        if let dark = theme.dark { object["dark"] = jsonObject(dark) }
        return object
    }

    private static func jsonObject(_ palette: ThemePalette) -> [String: Any] {
        var object: [String: Any] = [
            "accent": palette.accent.hex,
            "ink": palette.ink.hex,
            "surface": palette.surface.hex,
        ]
        if let success = palette.success { object["success"] = success.hex }
        if let warning = palette.warning { object["warning"] = warning.hex }
        if let error = palette.error { object["error"] = error.hex }
        if palette.opaqueSidebar { object["opaqueSidebar"] = true }
        if let variantName = palette.variantName { object["variantName"] = variantName }
        if !palette.overrides.isEmpty {
            object["tokens"] = Dictionary(uniqueKeysWithValues: palette.overrides.map { ($0.key.rawValue, $0.value.hex) })
        }
        return object
    }

    /// A file name for exporting, e.g. "Rosé Pine Moon.json".
    public static func suggestedFileName(for theme: Theme) -> String {
        let safe = theme.name.map { "/:\\".contains($0) ? "-" : $0 }
        return String(safe) + ".json"
    }
}

/// Why a theme file was refused. Messages are written for the alert the Settings view shows.
public enum ThemeImportError: Error, Equatable, Sendable, LocalizedError {
    case fileTooLarge(bytes: Int)
    case notJSON
    case notATheme
    case unsupportedVersion(Int)
    case noAppearances
    case missingValue(path: String)
    case invalidValue(path: String, expected: String)
    case invalidColor(path: String, value: String)
    case translucentColor(path: String)
    case unknownToken(path: String, name: String)
    case wrongAppearance(path: String, scheme: ThemeScheme)
    case lowInkContrast(path: String, ratio: Double)

    public var errorDescription: String? {
        switch self {
        case .fileTooLarge(let bytes):
            "The file is \(bytes / 1024) KB; theme files are at most \(ThemeFile.maximumFileSize / 1024) KB."
        case .notJSON:
            "The file isn’t valid JSON."
        case .notATheme:
            "The file isn’t a theme. A theme file has \"format\": \"tether-theme\", or \"light\" and \"dark\" colour sets."
        case .unsupportedVersion(let version):
            "The file uses theme format version \(version); this version of Tether reads version \(ThemeFile.version)."
        case .noAppearances:
            "The theme has neither a \"light\" nor a \"dark\" colour set."
        case .missingValue(let path):
            "“\(path)” is missing."
        case .invalidValue(let path, let expected):
            "“\(path)” must be \(expected)."
        case .invalidColor(let path, let value):
            "“\(path)” is “\(value)”, which isn’t a colour. Use #rrggbb, for example #3e8fb0."
        case .translucentColor(let path):
            "“\(path)” is translucent. Theme colours must be opaque (#rrggbb)."
        case .unknownToken(let path, let name):
            "“\(path)” names “\(name)”, which isn’t a theme colour. Known names: \(ThemeToken.allCases.map(\.rawValue).joined(separator: ", "))."
        case .wrongAppearance(let path, let scheme):
            "“\(path)” is a \(scheme == .dark ? "light" : "dark") colour, but it is in the \(scheme.rawValue) set."
        case .lowInkContrast(let path, let ratio):
            "In “\(path)”, ink and surface are too alike (\(String(format: "%.1f", ratio)):1; at least \(Int(ThemeFile.minimumInkContrast)):1 is needed)."
        }
    }
}
