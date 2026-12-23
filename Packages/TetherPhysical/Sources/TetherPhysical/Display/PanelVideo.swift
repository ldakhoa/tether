import Accelerate
import Foundation
import IOSurface
import TetherCore

enum PanelVideo {
    static func forward(_ source: any DeviceDisplay, attached: @escaping @Sendable () -> Bool,
        waitingForPicture: @escaping @Sendable () -> Bool,
        receive: @escaping @Sendable (DisplayFrame) -> Void) async {
        await withTaskGroup(of: Void.self) { group in
            group.addTask {
                for await frame in source.frames(keeping: 4) {
                    guard !Task.isCancelled, attached() else { return }
                    receive(frame)
                }
            }
            group.addTask {
                var lastPicture = ContinuousClock.now
                while !Task.isCancelled, attached() {
                    do { try await Task.sleep(for: .milliseconds(500)) } catch { return }
                    if !waitingForPicture() { lastPicture = .now }
                    if ContinuousClock.now - lastPicture >= .seconds(4) { return }
                }
            }
            await group.next()
            group.cancelAll()
        }
    }

    static func matches(width: Int, height: Int, info: DisplayInfo) -> Bool {
        guard width > 0, height > 0, info.pixelSize.height > 0 else { return false }
        let ratio = Double(min(width, height)) / Double(max(width, height))
        return abs(ratio - info.pixelSize.width / info.pixelSize.height) < 0.008
    }

    static func nativeSurface(_ surface: IOSurface, for info: DisplayInfo, orientation: DeviceOrientation,
        allowBlack: Bool = false) -> IOSurface? {
        guard surface.bytesPerElement == 4, matches(width: surface.width, height: surface.height, info: info) else { return nil }
        if allowBlack && surface.width < surface.height { return surface }
        let width = surface.height
        let height = surface.width
        surface.lock(options: .readOnly, seed: nil)
        defer { surface.unlock(options: .readOnly, seed: nil) }
        guard allowBlack || hasPicture(surface) else { return nil }
        if surface.width < surface.height { return surface }
        guard orientation.isLandscape, let rotated = IOSurface(properties: [
            .width: width, .height: height, .bytesPerElement: 4, .pixelFormat: surface.pixelFormat
        ]) else { return nil }
        rotated.lock(options: [], seed: nil)
        defer { rotated.unlock(options: [], seed: nil) }
        var source = vImage_Buffer(data: surface.baseAddress, height: vImagePixelCount(surface.height),
            width: vImagePixelCount(surface.width), rowBytes: surface.bytesPerRow)
        var destination = vImage_Buffer(data: rotated.baseAddress, height: vImagePixelCount(height),
            width: vImagePixelCount(width), rowBytes: rotated.bytesPerRow)
        let turn = orientation == .landscapeRight ? kRotate90DegreesCounterClockwise : kRotate90DegreesClockwise
        var black: [UInt8] = [0, 0, 0, 255]
        guard vImageRotate90_ARGB8888(&source, &destination, UInt8(turn), &black, vImage_Flags(kvImageNoFlags)) == kvImageNoError else { return nil }
        return rotated
    }

    private static func hasPicture(_ surface: IOSurface) -> Bool {
        for row in stride(from: 0, to: surface.height, by: max(1, surface.height / 32)) {
            let pixels = surface.baseAddress.advanced(by: row * surface.bytesPerRow).assumingMemoryBound(to: UInt32.self)
            for column in stride(from: 0, to: surface.width, by: max(1, surface.width / 32)) {
                if pixels[column] & 0x00F8_F8F8 != 0 { return true }
            }
        }
        return false
    }
}
