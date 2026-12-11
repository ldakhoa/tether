#if os(macOS)
import CoreGraphics
import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
import TetherRemoteKit
@testable import TetherRemoteHost

@Suite(.serialized) struct Foldable3DTests {
    @Test func onlyAppleFoldablesUseXcodesDuo3DModel() {
        let duo = DeviceDescriptor(
            id: DeviceID("duo"), name: "iPhone Duo", kind: .simulator, platform: .iOS,
            osVersion: "27.1", modelName: "iPhone Duo", modelIdentifier: "iPhone19,4",
            state: .booted, backendID: "sim"
        )
        let pixelFold = DeviceDescriptor(
            id: DeviceID("pixel-fold"), name: "Pixel 9 Pro Fold", kind: .emulator, platform: .android,
            osVersion: "15", modelName: "Pixel 9 Pro Fold", modelIdentifier: "pixel_9_pro_fold",
            state: .booted, backendID: "android"
        )
        let galaxyFlip = DeviceDescriptor(
            id: DeviceID("galaxy-flip"), name: "Galaxy Z Flip 6", kind: .physical, platform: .android,
            osVersion: "15", modelName: "SM-F741U", modelIdentifier: "SM-F741U",
            state: .booted, backendID: "android"
        )
        let regularIPhone = DeviceDescriptor(
            id: DeviceID("iphone-17"), name: "iPhone 17 Pro", kind: .simulator, platform: .iOS,
            osVersion: "26.3", modelName: "iPhone 17 Pro", modelIdentifier: "iPhone18,1",
            state: .booted, backendID: "sim"
        )

        #expect(StreamPipeline.isAppleFoldable(duo))
        #expect(!StreamPipeline.isAppleFoldable(pixelFold))
        #expect(!StreamPipeline.isAppleFoldable(galaxyFlip))
        #expect(!StreamPipeline.isAppleFoldable(regularIPhone))
    }

    @Test func springsSettleSmoothlyWithoutOvershooting() {
        var hinge = Foldable3DSpring.hinge(0)
        hinge.target = 180
        var previous = hinge.value
        for _ in 0..<240 {
            hinge.step(1.0 / 60.0)
            #expect(hinge.value >= previous - 1e-6)
            #expect(hinge.value <= 180 + 1e-6)
            previous = hinge.value
            if hinge.isSettled { break }
        }
        #expect(hinge.isSettled)
        #expect(hinge.value == 180)
    }

    @Test func alphaCropUsesOnlyPixelAlphaAndClampsPaddingAtTheEdges() {
        let width = 9
        let height = 7
        let bytesPerRow = 64
        var bytes = [UInt8](repeating: 0, count: height * bytesPerRow)
        bytes[0] = 255 // Blue in a transparent pixel.
        bytes[width * 4 + 3] = 255 // Padding after the first row.
        let transparent = bytes.withUnsafeMutableBytes {
            Foldable3DRenderer.alphaBounds(base: $0.baseAddress!, width: width, height: height, bytesPerRow: bytesPerRow)
        }
        #expect(transparent == CGRect(x: 0, y: 0, width: 1, height: 1))

        bytes[bytesPerRow + 4 * 4 + 3] = 1
        bytes[4 * bytesPerRow + 8 * 4 + 3] = 255
        let bounds = bytes.withUnsafeMutableBytes {
            Foldable3DRenderer.alphaBounds(base: $0.baseAddress!, width: width, height: height, bytesPerRow: bytesPerRow)
        }
        #expect(bounds == CGRect(x: 3, y: 0, width: 6, height: 6))
    }

    @Test @MainActor func movingFramesWaitAtTheAcknowledgementLimit() async throws {
        guard let url = Foldable3DLocator.discoverModelURL() else { return }
        let model = try await Foldable3DModel.load(contentsOf: url)
        let frames = Mutex<[RemoteFoldableModelFrame]>([])
        let animator = try Foldable3DAnimator(
            streamID: 7, model: model,
            viewport: .init(width: 900, height: 700, pixelsPerPoint: 2, appearance: .dark),
            displaySize: CGSize(width: 466, height: 678), orientation: .portrait, hingeAngle: 0
        ) { message in
            if case .foldableModelFrame(let frame) = message { frames.withLock { $0.append(frame) } }
        }
        defer { animator.stop() }

        for _ in 0..<100 {
            if frames.withLock({ !$0.isEmpty }) { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        let initial = try #require(frames.withLock { $0.first })
        animator.ack(sequence: initial.sequence)
        animator.willFold(to: .posture(.open))

        let limit = Int(Foldable3DAnimator.maxInFlight)
        for _ in 0..<100 {
            if frames.withLock({ $0.count }) > limit { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        let unacknowledged = frames.withLock { $0.filter { !$0.settled } }
        try #require(unacknowledged.count == limit)
        let first = try #require(unacknowledged.first)
        animator.ack(sequence: UInt64.max)
        try await Task.sleep(for: .milliseconds(100))
        #expect(animator.isMoving)
        #expect(frames.withLock { $0.filter { !$0.settled }.count } == limit)

        animator.ack(sequence: first.sequence)
        animator.ack(sequence: first.sequence)
        for _ in 0..<30 {
            if frames.withLock({ $0.count }) > limit + 1 { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        try await Task.sleep(for: .milliseconds(60))
        #expect(frames.withLock { $0.filter { !$0.settled }.count } == limit + 1)
    }

    @Test @MainActor func aStoppedAnimatorStopsTicking() async throws {
        guard let url = Foldable3DLocator.discoverModelURL() else { return }
        let model = try await Foldable3DModel.load(contentsOf: url)
        let counts = HostLiveCounts()
        let frames = Mutex(0)
        var animator: Foldable3DAnimator? = try Foldable3DAnimator(
            streamID: 7, model: model,
            viewport: .init(width: 900, height: 700, pixelsPerPoint: 2, appearance: .dark),
            displaySize: CGSize(width: 466, height: 678), orientation: .portrait, hingeAngle: 0,
            liveCounts: counts
        ) { message in
            if case .foldableModelFrame = message { frames.withLock { $0 += 1 } }
        }
        #expect(counts.value(.animators) == 1 && counts.value(.runningAnimators) == 1 && counts.value(.renderers) == 1)
        for _ in 0..<100 where frames.withLock({ $0 }) == 0 {
            try await Task.sleep(for: .milliseconds(10))
        }
        // A fold under way, its frames never acknowledged: the stream it served was replaced.
        animator?.willFold(to: .posture(.open))
        try await Task.sleep(for: .milliseconds(50))
        animator?.stop()
        animator?.stop()
        #expect(counts.value(.runningAnimators) == 0 && counts.value(.loops) == 0)
        let sent = frames.withLock { $0 }
        try await Task.sleep(for: .milliseconds(150))
        #expect(frames.withLock { $0 } == sent)
        animator = nil
        for _ in 0..<100 where counts.value(.renders) > 0 || counts.value(.animators) > 0 {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(counts.describe() == "live sessions 0 pipelines 0 running 0 encoders 0 animators 0 animating 0 renderers 0 renders 0 loops 0")
    }

    @Test @MainActor func aFoldKeepsItsTargetWhileTheDeviceReportsTheAnglesOnTheWay() async throws {
        guard let url = Foldable3DLocator.discoverModelURL() else { return }
        let model = try await Foldable3DModel.load(contentsOf: url)
        let frames = Mutex<[RemoteFoldableModelFrame]>([])
        let animator = try Foldable3DAnimator(
            streamID: 7, model: model,
            viewport: .init(width: 900, height: 700, pixelsPerPoint: 2, appearance: .dark),
            displaySize: CGSize(width: 466, height: 678), orientation: .portrait, hingeAngle: 0
        ) { message in
            if case .foldableModelFrame(let frame) = message { frames.withLock { $0.append(frame) } }
        }
        defer { animator.stop() }
        for _ in 0..<100 {
            if frames.withLock({ !$0.isEmpty }) { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        animator.ack(sequence: UInt64.max)

        animator.willFold(to: .posture(.open))
        // The device lights its inner display while its own hinge has barely moved.
        animator.updateDevice(
            displaySize: CGSize(width: 669, height: 951), orientation: .landscapeRight, hingeAngle: 3, switchedDisplay: true
        )
        for _ in 0..<150 {
            if let latest = frames.withLock({ $0.last }) {
                animator.ack(sequence: latest.sequence)
                if latest.hingeAngle > 170 { break }
            }
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(frames.withLock { $0.last?.hingeAngle ?? 0 } > 170, "the shell kept opening toward the angle asked for")

        // Once the fold is over, the angle the device reports is followed again.
        animator.didFinishFold()
        animator.updateDevice(
            displaySize: CGSize(width: 669, height: 951), orientation: .landscapeRight, hingeAngle: 120, switchedDisplay: false
        )
        for _ in 0..<150 {
            if let latest = frames.withLock({ $0.last }) {
                animator.ack(sequence: latest.sequence)
                if latest.settled && abs(latest.hingeAngle - 120) < 1 { break }
            }
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(abs((frames.withLock { $0.last?.hingeAngle } ?? 0) - 120) < 1)
    }

    @Test @MainActor func unavailableModelNotifiesBrowserClientGracefully() async throws {
        let device = FakeBackend.sampleFoldable()
        let backend = FakeBackend(id: "fake", devices: [device])
        let registry = DeviceRegistry(backends: [backend])
        _ = await registry.refresh()
        let session = try await registry.session(for: device.id)
        let display = try #require(session.display)

        // Force unavailable model lookup so this test runs deterministically without Xcode.
        let previousOverride = Foldable3DLocator.overrideModelURL
        Foldable3DLocator.overrideModelURL = URL(filePath: "/nonexistent/V68.usdz")
        Foldable3DStore.shared.reset()
        defer {
            Foldable3DLocator.overrideModelURL = previousOverride
            Foldable3DStore.shared.reset()
        }

        let model = await Foldable3DStore.shared.model()
        #expect(model == nil)
        #expect(display.info.pointSize == CGSize(width: 466, height: 678))
    }

    @Test @MainActor func rendersCroppedShellAndAnimatesWithXcodesModel() async throws {
        guard let url = Foldable3DLocator.discoverModelURL() else {
            // Skip silently on machines without Xcode's foldable model.
            return
        }
        let model = try await Foldable3DModel.load(contentsOf: url)
        let frames = Mutex<[RemoteFoldableModelFrame]>([])

        let animator = try Foldable3DAnimator(
            streamID: 7,
            model: model,
            viewport: .init(width: 900, height: 700, pixelsPerPoint: 2, appearance: .dark),
            displaySize: CGSize(width: 466, height: 678),
            orientation: .portrait,
            hingeAngle: 0
        ) { message in
            if case .foldableModelFrame(let frame) = message {
                frames.withLock { $0.append(frame) }
            }
        }
        defer { animator.stop() }

        // Wait for the initial settled cover frame.
        for _ in 0..<100 {
            if frames.withLock({ !$0.isEmpty }) { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        let first = try #require(frames.withLock { $0.first })
        #expect(first.streamId == 7)
        #expect(first.activeDisplay == .cover)
        #expect(first.settled)
        #expect(first.shellPng.starts(with: [0x89, 0x50, 0x4E, 0x47]))
        #expect(first.shellWidth > 0 && first.shellHeight > 0)
        #expect(first.meshes.count == 1)
        #expect(!first.meshes[0].outline.isEmpty)
        #expect(Set(first.buttons.map(\.button)) == [.lock, .volumeUp, .volumeDown])

        // Trigger opening from cover -> inner: should start opening preview + outgoing cover mesh.
        animator.ack(sequence: first.sequence)
        animator.willFold(to: .posture(.open))
        for _ in 0..<100 {
            let count = frames.withLock { $0.count }
            if count >= 2 { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        let openingFrame = try #require(frames.withLock { $0.dropFirst().first })
        #expect(openingFrame.activeDisplay == .inner)
        #expect(openingFrame.previewingOpening)
        #expect(openingFrame.meshes.count == 2, "outgoing cover mesh turns away while opening")

        // Acknowledge frames while the spring eases and finishes on the real inner display.
        animator.updateDevice(
            displaySize: CGSize(width: 669, height: 951),
            orientation: .landscapeRight,
            hingeAngle: 180,
            switchedDisplay: true
        )
        for _ in 0..<120 {
            let latest = frames.withLock { $0.last }
            if let latest {
                animator.ack(sequence: latest.sequence)
                if latest.settled && !latest.previewingOpening && latest.activeDisplay == .inner && latest.hingeAngle > 179 {
                    break
                }
            }
            try await Task.sleep(for: .milliseconds(20))
        }
        let final = try #require(frames.withLock { $0.last })
        #expect(final.activeDisplay == .inner)
        #expect(!final.previewingOpening)
        #expect(final.settled)
        #expect(final.hingeAngle > 179)
        #expect(final.meshes.count == 1)
        #expect(Set(final.buttons.map(\.button)) == [.lock, .volumeUp, .volumeDown])

        // Hardware button press moves the lock button and settles back out.
        let restLock = try #require(final.buttons.first { $0.button == .lock })
        let beforeCount = frames.withLock { $0.count }
        animator.triggerButton(.lock)
        for _ in 0..<80 {
            let latest = frames.withLock { $0.last }
            if let latest { animator.ack(sequence: latest.sequence) }
            if frames.withLock({ $0.count }) > beforeCount && !animator.isMoving { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        let afterPress = frames.withLock { Array($0.dropFirst(beforeCount)) }
        #expect(!afterPress.isEmpty)
        let moved = afterPress.contains { frame in
            guard let lock = frame.buttons.first(where: { $0.button == .lock }) else { return false }
            return hypot(lock.centreX - restLock.centreX, lock.centreY - restLock.centreY) > 0.2
        }
        #expect(moved, "pressing the lock button animates it into the 3D frame")
    }
}
#endif
