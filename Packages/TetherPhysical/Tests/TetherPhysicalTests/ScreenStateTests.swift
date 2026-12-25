import CoreGraphics
import Foundation
import Synchronization
import Testing
import TetherCore
@testable import TetherPhysical

struct ScreenStateTests {
    @Test func theBacklightAndTheLockAreIndependent() throws {
        let locked = try Fixture.result("lockState", as: LockStateResult.self)
        let unlocked = LockStateResult(passcodeRequired: false, unlockedSinceBoot: true)
        var displays = try Fixture.result("displays", as: DisplaysResult.self)
        #expect(PhysicalMapping.screenState(displays: displays, lock: locked) == .asleep(locked: true))
        #expect(PhysicalMapping.screenState(displays: displays, lock: unlocked) == .available)
        displays.backlightState = "off"
        #expect(PhysicalMapping.screenState(displays: displays, lock: unlocked) == .asleep(locked: false))
        #expect(PhysicalMapping.screenState(displays: displays, lock: locked) == .asleep(locked: true))
        displays.backlightState = "activeOn"
        #expect(PhysicalMapping.screenState(displays: displays, lock: locked) == .locked)
        #expect(PhysicalMapping.screenState(displays: displays, lock: nil) == nil)
        displays.backlightState = nil
        displays.displays?[0].backlightState = "activeDimmed"
        #expect(PhysicalMapping.screenState(displays: displays, lock: locked) == .locked)
        #expect(PhysicalMapping.screenState(displays: displays, lock: unlocked) == .available)
    }

    @Test(arguments: [false, true])
    func unlockChecksForFreshVideoWithoutWaitingForTheDeviceList(videoResumes: Bool) async throws {
        let deviceCtl = ConnectionSwitchTests.FakeDeviceCtl(transport: "wired")
        let unlocked = Mutex(false)
        let runner = DeviceCtl { executable, arguments, environment, timeout in
            if arguments.contains("lockState"), unlocked.withLock({ $0 }) {
                let flag = try #require(arguments.firstIndex(of: "--json-output"))
                let body = #"{"info":{"outcome":"success"},"result":{"unlockedSinceBoot":true,"passcodeRequired":false}}"#
                try Data(body.utf8).write(to: URL(fileURLWithPath: arguments[flag + 1]))
                return ProcessOutput(status: 0, standardOutput: Data(), standardError: Data())
            }
            return try await deviceCtl.runner(executable, arguments, environment, timeout)
        }
        let video = PollingDisplay(info: DisplayInfo(pixelSize: CGSize(width: 4, height: 8), scale: 1)) {
            let context = try #require(CGContext(data: nil, width: 4, height: 8, bitsPerComponent: 8, bytesPerRow: 0,
                                                 space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
            return try #require(context.makeImage())
        }
        _ = try await video.refresh()
        let backend = PhysicalDeviceBackend(deviceCtl: runner, captureOpener: { _, _ in video })
        _ = try await backend.devices()
        let session = try await backend.openSession(for: DeviceID(Fixture.phoneID))
        try #require(session as? PhysicalDeviceSession).setCaptureUnlockCheck(.milliseconds(300))
        let states = Mutex<[DeviceScreenState]>([])
        let observer = Task {
            for await update in session.screenStateUpdates() { states.withLock { $0.append(update) } }
        }
        defer { observer.cancel() }
        for _ in 0..<100 where states.withLock({ $0.isEmpty }) { try await Task.sleep(for: .milliseconds(10)) }
        try #require(states.withLock { $0 } == [.asleep(locked: true)])
        #expect(session.display === video)
        unlocked.withLock { $0 = true }
        for _ in 0..<200 where states.withLock({ $0.last != .available }) { try await Task.sleep(for: .milliseconds(10)) }
        try #require(states.withLock { $0 } == [.asleep(locked: true), .available])
        if videoResumes {
            // New pictures until well past the check.
            let end = ContinuousClock.now + .milliseconds(700)
            while session.display === video, ContinuousClock.now < end {
                try await Task.sleep(for: .milliseconds(10))
                _ = try await video.refresh()
            }
        } else {
            for _ in 0..<500 where session.display === video { try await Task.sleep(for: .milliseconds(10)) }
        }
        #expect((session.display === video) == videoResumes)
        #expect(session.display != nil)
        #expect(deviceCtl.listCount == 1)
        await session.invalidate()
        await observer.value
    }
}
