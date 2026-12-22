import CoreGraphics
import Foundation
import TetherCore

/// Lazily reads CoreSimulator device profiles and DeviceKit chrome definitions installed on the
/// user's Mac when a newer iPhone or iPad model is not yet present in `DeviceCatalogData`.
///
/// Only numeric measurements are read; no Apple artwork or files are loaded or copied. On Macs
/// without Xcode, every lookup returns `nil` and the caller falls back to `DeviceShape`'s families.
enum XcodeDeviceProfileFallback {
    private static let simDeviceTypesDir = "/Library/Developer/CoreSimulator/Profiles/DeviceTypes"
    private static let deviceKitChromeDir = "/Library/Developer/DeviceKit/Chrome"

    private final class Cache: @unchecked Sendable {
        let lock = NSLock()
        var loaded = false
        var byIdentifier: [String: DeviceCatalogEntry] = [:]
        var byNormalizedName: [String: DeviceCatalogEntry] = [:]
    }

    private static let cache = Cache()

    static func entry(for device: DeviceDescriptor) -> DeviceCatalogEntry? {
        guard device.platform == .iOS || device.platform == .iPadOS else { return nil }
        let snapshot = loadIfNeeded()
        if let identifier = device.modelIdentifier, let match = snapshot.byIdentifier[identifier] {
            return match
        }
        let key = DeviceShapeCatalog.normalizeModelName(device.modelName)
        return snapshot.byNormalizedName[key]
    }

    private static func loadIfNeeded() -> (byIdentifier: [String: DeviceCatalogEntry], byNormalizedName: [String: DeviceCatalogEntry]) {
        cache.lock.lock()
        defer { cache.lock.unlock() }
        if !cache.loaded {
            cache.loaded = true
            let loaded = scanInstalledProfiles()
            cache.byIdentifier = loaded.byIdentifier
            cache.byNormalizedName = loaded.byNormalizedName
        }
        return (cache.byIdentifier, cache.byNormalizedName)
    }

    private struct ChromeInfo {
        let left: CGFloat
        let right: CGFloat
        let top: CGFloat
        let bottom: CGFloat
        let cornerRadius: CGFloat
        let buttons: [(name: String, anchor: String, align: String, offsetX: CGFloat, offsetY: CGFloat, length: CGFloat)]
    }

    private static func scanInstalledProfiles() -> (byIdentifier: [String: DeviceCatalogEntry], byNormalizedName: [String: DeviceCatalogEntry]) {
        let fm = FileManager.default
        guard let items = try? fm.contentsOfDirectory(atPath: simDeviceTypesDir) else {
            return ([:], [:])
        }
        let chromes = loadChromes(fm: fm)
        var byIdentifier: [String: DeviceCatalogEntry] = [:]
        var byName: [String: DeviceCatalogEntry] = [:]

        for item in items where (item.hasPrefix("iPhone") || item.hasPrefix("iPad")) && item.hasSuffix(".simdevicetype") {
            let name = String(item.dropLast(".simdevicetype".count))
            if name.contains("(16GB)") { continue }
            let res = "\(simDeviceTypesDir)/\(item)/Contents/Resources"
            // `iPhone19,4`, the iPhone Duo, is left out: a foldable's two displays and hinge are drawn
            // from `DeviceShape`'s own foldable shapes and Xcode's 3D model, not from one flat profile.
            guard let prof = NSDictionary(contentsOfFile: "\(res)/profile.plist") as? [String: Any],
                  let capRoot = NSDictionary(contentsOfFile: "\(res)/capabilities.plist") as? [String: Any],
                  let caps = capRoot["capabilities"] as? [String: Any],
                  let mid = prof["modelIdentifier"] as? String,
                  mid != "iPhone19,4"
            else { continue }

            let displays = caps["displays"] as? [[String: Any]] ?? []
            guard let d0 = displays.first,
                  let pxW = (d0["width"] as? NSNumber)?.intValue,
                  let pxH = (d0["height"] as? NSNumber)?.intValue,
                  let scale = (d0["scale"] as? NSNumber)?.doubleValue,
                  pxW > 0, pxH > 0, scale > 0
            else { continue }

            let chromeID = ((d0["chromeIdentifier"] as? String) ?? (prof["chromeIdentifier"] as? String) ?? "")
                .components(separatedBy: ".").last ?? ""
            guard let chrome = chromes[chromeID] else { continue }

            let isIPad = mid.hasPrefix("iPad")
            let hasMask = prof["framebufferMask"] != nil
            let screenRadius = hasMask ? CGFloat((d0["cornerRadiusUL"] as? NSNumber)?.doubleValue ?? 0) : 0
            let hasDI = (caps["DeviceSupportsDynamicIsland"] as? Bool) == true
            let hasHomeButton = ((caps["HomeButtonType"] as? NSNumber)?.intValue ?? 2) != 2

            let family: DeviceShape.Family = if isIPad {
                hasHomeButton ? .tabletWithHomeButton : .tablet
            } else if hasHomeButton {
                .phoneWithHomeButton
            } else if hasDI {
                .phoneWithIsland
            } else {
                .phoneWithNotch
            }

            let ptW = CGFloat(pxW) / CGFloat(scale)
            let ptH = CGFloat(pxH) / CGFloat(scale)
            let bodyW = ptW + chrome.left + chrome.right
            let bodyH = ptH + chrome.top + chrome.bottom
            let bodyRadius = screenRadius > 0 ? screenRadius + min(chrome.left, chrome.top) : chrome.cornerRadius
            let bandWidth: CGFloat = isIPad ? 4.5 : max(3.5, min(4.5, chrome.left * 0.24))

            let cutout: DeviceCatalogEntry.Cutout = if hasDI {
                .island(width: 125, height: 36.7, top: screenRadius >= 60 ? 14 : 11)
            } else if !isIPad && !hasHomeButton {
                .notch(width: 160, height: 34)
            } else {
                .none
            }

            let buttons: [DeviceCatalogEntry.Button] = chrome.buttons.compactMap { btn in
                let control: DeviceCatalogEntry.Button.Control
                let holds: Bool
                switch btn.name {
                case "mute", "action": (control, holds) = (.mute, false)
                case "volume-up": (control, holds) = (.volumeUp, false)
                case "volume-down": (control, holds) = (.volumeDown, false)
                case "power": (control, holds) = (.lock, true)
                default: return nil
                }
                let edge: DeviceCatalogEntry.Button.Edge
                var center: CGFloat
                let extent: CGFloat
                switch btn.anchor {
                case "left":
                    edge = .left; extent = bodyH
                    center = btn.align == "trailing" ? bodyH + btn.offsetY - btn.length / 2 : btn.offsetY + btn.length / 2
                case "right":
                    edge = .right; extent = bodyH
                    center = btn.align == "trailing" ? bodyH + btn.offsetY - btn.length / 2 : btn.offsetY + btn.length / 2
                case "top":
                    edge = .top; extent = bodyW
                    center = btn.align == "trailing" ? bodyW + btn.offsetX - btn.length / 2 : btn.offsetX + btn.length / 2
                default: return nil
                }
                let lo = max(bodyRadius + btn.length / 2 + 4, btn.length / 2 + 8)
                let hi = min(extent - bodyRadius - btn.length / 2 - 4, extent - btn.length / 2 - 8)
                if lo <= hi { center = min(max(center, lo), hi) }
                return .init(edge: edge, center: center, length: btn.length, control: control, holds: holds)
            }

            var ids = Set<String>([mid])
            for rep in (prof["representedModelIdentifiers"] as? [String] ?? []) { ids.insert(rep) }
            let ppi = CGFloat((d0["hdpi"] as? NSNumber)?.doubleValue ?? (scale == 3 ? 460 : 264))
            let wideColor = ((d0["colorspace"] as? String) ?? "P3").uppercased() == "P3"

            let entry = DeviceCatalogEntry(
                primaryIdentifier: mid,
                identifiers: ids.sorted(),
                marketingName: name,
                platform: isIPad ? .iPadOS : .iOS,
                family: family,
                pixelWidth: pxW,
                pixelHeight: pxH,
                scale: CGFloat(scale),
                ppi: ppi,
                wideColor: wideColor,
                screenCornerRadius: screenRadius,
                bodyCornerRadius: bodyRadius,
                insetTop: chrome.top,
                insetLeft: chrome.left,
                insetBottom: chrome.bottom,
                insetRight: chrome.right,
                bandWidth: bandWidth,
                cutout: cutout,
                homeButtonDiameter: hasHomeButton ? (isIPad ? 52 : 67) : nil,
                buttons: buttons,
                defaultMetalRGB: 0x7A7A80,
                enclosureColors: [:]
            )
            for id in ids where byIdentifier[id] == nil {
                byIdentifier[id] = entry
            }
            let normalized = DeviceShapeCatalog.normalizeModelName(name)
            if byName[normalized] == nil {
                byName[normalized] = entry
            }
        }
        return (byIdentifier, byName)
    }

    private static func loadChromes(fm: FileManager) -> [String: ChromeInfo] {
        guard let items = try? fm.contentsOfDirectory(atPath: deviceKitChromeDir) else { return [:] }
        var result: [String: ChromeInfo] = [:]
        for item in items where (item.hasPrefix("phone") || item.hasPrefix("tablet")) && item.hasSuffix(".devicechrome") {
            let res = "\(deviceKitChromeDir)/\(item)/Contents/Resources"
            guard let data = fm.contents(atPath: "\(res)/chrome.json"),
                  let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let images = json["images"] as? [String: Any],
                  let sizing = images["sizing"] as? [String: Any]
            else { continue }
            let id = String(item.dropLast(".devicechrome".count))
            let paths = json["paths"] as? [String: Any]
            let border = paths?["simpleOutsideBorder"] as? [String: Any]
            let cornerR = CGFloat((border?["cornerRadiusX"] as? NSNumber)?.doubleValue ?? 0)
            var buttons: [(String, String, String, CGFloat, CGFloat, CGFloat)] = []
            for inp in (json["inputs"] as? [[String: Any]] ?? []) {
                guard let name = inp["name"] as? String,
                      let anchor = inp["anchor"] as? String,
                      let align = inp["align"] as? String,
                      let offsets = inp["offsets"] as? [String: Any],
                      let normal = offsets["normal"] as? [String: Any]
                else { continue }
                let ox = CGFloat((normal["x"] as? NSNumber)?.doubleValue ?? 0)
                let oy = CGFloat((normal["y"] as? NSNumber)?.doubleValue ?? 0)
                let defaultLen: CGFloat = switch name {
                case "mute", "action": 34
                case "volume-up", "volume-down": anchor == "top" ? 65 : 64
                case "power": anchor == "top" ? 80 : 101
                default: 60
                }
                buttons.append((name, anchor, align, ox, oy, defaultLen))
            }
            result[id] = ChromeInfo(
                left: CGFloat((sizing["leftWidth"] as? NSNumber)?.doubleValue ?? 0),
                right: CGFloat((sizing["rightWidth"] as? NSNumber)?.doubleValue ?? 0),
                top: CGFloat((sizing["topHeight"] as? NSNumber)?.doubleValue ?? 0),
                bottom: CGFloat((sizing["bottomHeight"] as? NSNumber)?.doubleValue ?? 0),
                cornerRadius: cornerR,
                buttons: buttons
            )
        }
        return result
    }
}
