import AppKit
import CoreImage
import TetherCore
import UniformTypeIdentifiers

/// Names, places and pixels for screenshots and recordings.
enum CaptureFiles {
    /// "<device name> <yyyy-MM-dd> at <HH.mm.ss>", safe to use as a file name.
    static func baseName(deviceName: String, date: Date, timeZone: TimeZone = .current) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.timeZone = timeZone
        formatter.dateFormat = "yyyy-MM-dd 'at' HH.mm.ss"
        let safeName = deviceName
            .replacingOccurrences(of: "/", with: "-")
            .replacingOccurrences(of: ":", with: "-")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return "\(safeName.isEmpty ? "Device" : safeName) \(formatter.string(from: date))"
    }

    static func screenshotName(deviceName: String, date: Date, timeZone: TimeZone = .current) -> String {
        "\(baseName(deviceName: deviceName, date: date, timeZone: timeZone)).png"
    }

    static func recordingName(deviceName: String, date: Date, format: MovieFormat, timeZone: TimeZone = .current) -> String {
        "\(baseName(deviceName: deviceName, date: date, timeZone: timeZone)).\(format.fileExtension)"
    }

    /// `name` in `folder`, with " 2", " 3"… before the extension when the name is taken.
    static func uniqueURL(in folder: URL, name: String, fileManager: FileManager = .default) -> URL {
        var url = folder.appending(path: name)
        let base = (name as NSString).deletingPathExtension
        let ext = (name as NSString).pathExtension
        var counter = 2
        while fileManager.fileExists(atPath: url.path(percentEncoded: false)) {
            url = folder.appending(path: ext.isEmpty ? "\(base) \(counter)" : "\(base) \(counter).\(ext)")
            counter += 1
        }
        return url
    }

    /// The screenshot turned the way a person holding the device sees it.
    static func upright(_ screenshot: Screenshot, orientation: DeviceOrientation) -> Screenshot {
        guard orientation != .portrait else { return screenshot }
        let turns: CGImagePropertyOrientation =
            switch orientation.quarterTurnsToUpright {
            case 1: .right
            case 2: .down
            default: .left
            }
        let image = CIImage(cgImage: screenshot.image).oriented(turns)
        let extent = image.extent
        let colorSpace = screenshot.image.colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB)!
        guard let turned = renderContext.createCGImage(image, from: extent, format: .RGBA8, colorSpace: colorSpace) else {
            return screenshot
        }
        return Screenshot(image: turned, scale: screenshot.scale)
    }

    /// Writes a PNG to a fresh file in `folder`, creating the folder when needed.
    static func saveScreenshot(_ data: Data, deviceName: String, date: Date = .now, in folder: URL) throws -> URL {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let url = uniqueURL(in: folder, name: screenshotName(deviceName: deviceName, date: date))
        try data.write(to: url, options: .withoutOverwriting)
        return url
    }

    /// Puts a lossless copy of the image on the clipboard.
    @MainActor
    static func copyToPasteboard(_ screenshot: Screenshot, png: Data? = nil) {
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        let item = NSPasteboardItem()
        if let png = png ?? (try? screenshot.encoded(.png)) {
            item.setData(png, forType: .png)
        }
        if let tiff = NSImage(cgImage: screenshot.image, size: screenshot.pointSize).tiffRepresentation {
            item.setData(tiff, forType: .tiff)
        }
        pasteboard.writeObjects([item])
    }

    private static let renderContext = CIContext(options: [.cacheIntermediates: false])
}
