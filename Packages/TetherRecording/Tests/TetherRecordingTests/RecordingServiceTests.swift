import AVFoundation
import Foundation
import Synchronization
import TetherCore
import TetherCoreTesting
import Testing

@testable import TetherRecording

/// Starting, stopping, naming and listing recordings.
@Suite("Recording service", .serialized)
struct RecordingServiceTests {
    private let fixedDate = Date(timeIntervalSince1970: 1_796_292_900)

    @Test("a recording without a file goes to the folder with the device name and time")
    func defaultFileName() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory.appending(path: "Nested/Folder"), now: { fixedDate })
            let session = makeSession(name: "Test Phone")
            let recording = try await recorder.startRecording(of: session, to: nil)
            let url = try await recorder.stopRecording(deviceID: session.device.id)

            #expect(url == recording.url)
            #expect(url.deletingLastPathComponent().lastPathComponent == "Folder")
            #expect(url.lastPathComponent.wholeMatch(of: /Test Phone \d{4}-\d{2}-\d{2} at \d{2}\.\d{2}\.\d{2}\.mp4/) != nil, "\(url.lastPathComponent)")
            #expect(FileManager.default.fileExists(atPath: url.path))
        }
    }

    @Test("a session can finish only its own movie", arguments: [false, true])
    func conditionalFinish(indexed: Bool) async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory, now: { fixedDate })
            let service: any RecordingService = indexed ? IndexedRecordingService(recorder) : recorder
            let session = makeSession(name: "Test Phone")
            let id = session.device.id
            let first = try await service.startRecording(of: session, to: nil)
            try await service.finishRecording(deviceID: id, ifWriting: first.url)
            #expect(await service.activeRecordings().isEmpty)
            #expect(FileManager.default.fileExists(atPath: first.url.path))
            let second = try await service.startRecording(of: session, to: nil)
            try #require(second.url != first.url)
            try await service.finishRecording(deviceID: id, ifWriting: first.url)
            #expect(await service.activeRecordings() == [second])
            #expect(try await service.stopRecording(deviceID: id) == second.url)
        }
    }

    @Test("characters a file name cannot hold are replaced")
    func unsafeCharacters() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory, now: { fixedDate })
            let session = makeSession(name: "A/B: C*D?")
            let recording = try await recorder.startRecording(of: session, to: nil)
            try await recorder.stopRecording(deviceID: session.device.id)
            let name = recording.url.lastPathComponent
            #expect(recording.url.deletingLastPathComponent().standardizedFileURL.path == directory.standardizedFileURL.path)
            #expect(name.hasPrefix("A-B- C-D-"), "\(name)")
            #expect(!name.contains("/") && !name.contains(":"))
        }
        #expect(OutputLocation.sanitized("") == "Device")
        #expect(OutputLocation.sanitized("  ..hidden ") == "hidden")
        #expect(OutputLocation.sanitized(String(repeating: "x", count: 400)).utf8.count <= 120)
    }

    @Test("a file that exists is never replaced: the new name gets a number")
    func nameCollisions() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory, now: { fixedDate })
            // Two devices with the same name, started in the same second.
            let first = makeSession(id: "A", name: "Same Name")
            let second = makeSession(id: "B", name: "Same Name")
            let a = try await recorder.startRecording(of: first, to: nil)
            let b = try await recorder.startRecording(of: second, to: nil)
            #expect(a.url != b.url)
            #expect(b.url.deletingPathExtension().lastPathComponent == a.url.deletingPathExtension().lastPathComponent + " 2")
            try await recorder.stopRecording(deviceID: first.device.id)
            try await recorder.stopRecording(deviceID: second.device.id)

            // After both are finished the name is still taken, by the files.
            let c = try await recorder.startRecording(of: first, to: nil)
            #expect(c.url.deletingPathExtension().lastPathComponent == a.url.deletingPathExtension().lastPathComponent + " 3")
            try await recorder.stopRecording(deviceID: first.device.id)
            #expect(try FileManager.default.contentsOfDirectory(atPath: directory.path).count == 3)
        }
    }

    @Test("a file URL names the file and its extension picks the container")
    func customFileURL() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory, container: .mp4)
            let session = makeSession()
            let target = directory.appending(path: "Clips/demo.MOV")
            let recording = try await recorder.startRecording(of: session, to: target)
            #expect(recording.url == target)
            let url = try await recorder.stopRecording(deviceID: session.device.id)
            #expect(url == target)
            let movie = try await inspectMovie(at: url)
            #expect(movie.frameCount >= 1)
            // Stopped at once, the one picture still lasts about a frame interval (1/60 s here).
            #expect(movie.duration >= 0.01)
            // The file is a QuickTime movie, not an MP4.
            let header = try Data(contentsOf: url).prefix(12)
            #expect(String(decoding: header.dropFirst(4), as: UTF8.self).hasPrefix("ftypqt"), "\(header as NSData)")
        }
    }

    @Test("a file URL without an extension gets the default one; other extensions are refused")
    func fileExtensions() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory, container: .mov)
            let session = makeSession()
            let recording = try await recorder.startRecording(of: session, to: directory.appending(path: "plain"))
            #expect(recording.url.lastPathComponent == "plain.mov")
            try await recorder.stopRecording(deviceID: session.device.id)

            let error = await #expect(throws: DeviceError.self) {
                try await recorder.startRecording(of: session, to: directory.appending(path: "clip.avi"))
            }
            #expect(error?.errorDescription?.contains(".avi") == true)
            #expect(await recorder.activeRecordings().isEmpty)
        }
    }

    @Test("a file URL that already exists is refused")
    func existingFile() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let session = makeSession()
            let target = directory.appending(path: "taken.mp4")
            try Data("keep me".utf8).write(to: target)
            let error = await #expect(throws: DeviceError.self) {
                try await recorder.startRecording(of: session, to: target)
            }
            #expect(error?.errorDescription?.contains("already a file") == true)
            #expect(try String(contentsOf: target, encoding: .utf8) == "keep me")
            #expect(await recorder.activeRecordings().isEmpty)
        }
    }

    @Test("a directory URL means pick the name inside it")
    func directoryURL() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory.appending(path: "Unused"), now: { fixedDate })
            let session = makeSession(name: "Dir Phone")

            // A folder that does not exist yet, written with a trailing slash.
            let created = directory.appending(path: "Made", directoryHint: .isDirectory)
            let first = try await recorder.startRecording(of: session, to: created)
            try await recorder.stopRecording(deviceID: session.device.id)
            #expect(first.url.deletingLastPathComponent().lastPathComponent == "Made")
            #expect(first.url.lastPathComponent.hasPrefix("Dir Phone "))

            // A folder that exists, written without one.
            let existing = directory.appending(path: "Made")
            let second = try await recorder.startRecording(of: session, to: existing)
            try await recorder.stopRecording(deviceID: session.device.id)
            #expect(second.url.deletingLastPathComponent().lastPathComponent == "Made")
            #expect(second.url != first.url)
            #expect(!FileManager.default.fileExists(atPath: directory.appending(path: "Unused").path))
        }
    }

    @Test("two devices record at the same time")
    func twoDevices() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let phone = makeSession(id: "PHONE", name: "Phone")
            let tablet = makeSession(id: "TABLET", name: "Tablet", pixelSize: CGSize(width: 480, height: 640), scale: 2)
            try await recorder.startRecording(of: phone, to: nil)
            try await recorder.startRecording(of: tablet, to: nil)
            #expect(await recorder.activeRecordings().map(\.deviceID.rawValue).sorted() == ["PHONE", "TABLET"])

            async let phoneAnimation: Void = animate(phone, for: 0.5, atLeast: 10)
            async let tabletAnimation: Void = animate(tablet, for: 0.5, atLeast: 10)
            try await phoneAnimation
            try await tabletAnimation

            let phoneURL = try await recorder.stopRecording(deviceID: phone.device.id)
            #expect(await recorder.activeRecordings().map(\.deviceID.rawValue) == ["TABLET"])
            let tabletURL = try await recorder.stopRecording(deviceID: tablet.device.id)
            #expect(await recorder.activeRecordings().isEmpty)

            let phoneMovie = try await inspectMovie(at: phoneURL)
            let tabletMovie = try await inspectMovie(at: tabletURL)
            #expect(phoneMovie.size == CGSize(width: 390, height: 844))
            #expect(tabletMovie.size == CGSize(width: 480, height: 640))
            #expect(phoneMovie.frameCount >= 5 && tabletMovie.frameCount >= 5)
        }
    }

    @Test("recording a device twice, stopping one that is not recording and a device without a screen all throw")
    func refusals() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let session = makeSession(name: "Busy Phone")
            let first = try await recorder.startRecording(of: session, to: nil)

            let double = await #expect(throws: DeviceError.self) {
                try await recorder.startRecording(of: session, to: nil)
            }
            #expect(double?.errorDescription == "Busy Phone is already being recorded.")
            // The first recording is untouched by the refused one.
            #expect(await recorder.activeRecordings() == [first])
            try await Task.sleep(for: .milliseconds(150))
            let url = try await recorder.stopRecording(deviceID: session.device.id)
            #expect(try await inspectMovie(at: url).frameCount >= 1)

            let notRecording = await #expect(throws: DeviceError.self) {
                try await recorder.stopRecording(deviceID: session.device.id)
            }
            #expect(notRecording?.errorDescription == "Device TEST-1 is not being recorded.")
            let neverStarted = await #expect(throws: DeviceError.self) {
                try await recorder.stopRecording(deviceID: "NOBODY")
            }
            #expect(neverStarted?.errorDescription == "Device NOBODY is not being recorded.")

            let screenless = StubSession(name: "Dark Phone", display: nil)
            let noDisplay = await #expect(throws: DeviceError.self) {
                try await recorder.startRecording(of: screenless, to: nil)
            }
            #expect(noDisplay?.errorDescription == "Dark Phone has no screen that can be recorded.")
            #expect(await recorder.activeRecordings().isEmpty)
        }
    }

    @Test("recordingUpdates gives the list now and after every change")
    func updates() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let lists = Mutex<[[String]]>([])
            let stream = recorder.recordingUpdates()
            let collector = Task {
                for await list in stream {
                    lists.withLock { $0.append(list.map(\.deviceID.rawValue)) }
                }
            }
            defer { collector.cancel() }
            #expect(await waitUntil { lists.withLock { $0.count } == 1 })
            #expect(lists.withLock { $0 } == [[]])

            let a = makeSession(id: "A", name: "Phone A")
            let b = makeSession(id: "B", name: "Phone B")
            try await recorder.startRecording(of: a, to: nil)
            try await recorder.startRecording(of: b, to: nil)
            try await recorder.stopRecording(deviceID: a.device.id)
            try await recorder.stopRecording(deviceID: b.device.id)

            #expect(await waitUntil { lists.withLock { $0.count } == 5 })
            #expect(lists.withLock { $0 } == [[], ["A"], ["A", "B"], ["B"], []])

            // A late subscriber starts from the current list.
            var late = recorder.recordingUpdates().makeAsyncIterator()
            #expect(await late.next()?.isEmpty == true)
        }
    }

    @Test("options are read when a recording starts")
    func optionsReadAtStart() async throws {
        try await withTemporaryDirectory { directory in
            let container = Mutex(RecordingOptions.Container.mp4)
            let recorder = SurfaceRecorder(options: {
                RecordingOptions(container: container.withLock { $0 }, directory: directory)
            })
            let session = makeSession()
            let first = try await recorder.startRecording(of: session, to: nil)
            container.withLock { $0 = .mov }
            // Changing the options does not touch the recording in progress.
            try await recorder.stopRecording(deviceID: session.device.id)
            let second = try await recorder.startRecording(of: session, to: nil)
            try await recorder.stopRecording(deviceID: session.device.id)
            #expect(first.url.pathExtension == "mp4")
            #expect(second.url.pathExtension == "mov")
        }
    }

    @Test("stopAll finishes every recording")
    func stopAll() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let a = try await recorder.startRecording(of: makeSession(id: "A", name: "A"), to: nil)
            let b = try await recorder.startRecording(of: makeSession(id: "B", name: "B"), to: nil)
            try await Task.sleep(for: .milliseconds(200))
            await recorder.stopAll()
            #expect(await recorder.activeRecordings().isEmpty)
            for recording in [a, b] {
                #expect(try await inspectMovie(at: recording.url).frameCount >= 1)
            }
            await recorder.stopAll()  // Nothing to do, and no trouble.
        }
    }
}

/// The display going away or breaking, and pictures arriving as the recording stops.
@Suite("Recording edge cases", .serialized)
struct RecordingEdgeCaseTests {
    @Test("when the display's stream ends the movie is finished and the recording leaves the list")
    func streamEnds() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let display = ScriptedDisplay(width: 200, height: 300)
            let session = StubSession(display: display)
            let recording = try await recorder.startRecording(of: session, to: nil)
            // The recorder subscribes just before it takes the first picture. Writing
            // that picture can already take time before startRecording returns.
            let began = try #require(display.subscribedAt)
            let lists = Mutex<[Int]>([])
            let stream = recorder.recordingUpdates()
            let collector = Task {
                for await list in stream { lists.withLock { $0.append(list.count) } }
            }
            defer { collector.cancel() }
            try await Task.sleep(for: .milliseconds(100))
            display.show(blue: 0xC0)
            try await Task.sleep(for: .milliseconds(100))
            let elapsed = (ContinuousClock.now - began).seconds
            display.endStream()

            #expect(await waitUntil { await recorder.activeRecordings().isEmpty })
            #expect(await waitUntil { lists.withLock { $0.last } == 0 })
            #expect(lists.withLock { $0 } == [1, 0])

            // The file is already complete and playable.
            let movie = try await inspectMovie(at: recording.url)
            #expect(movie.frameCount >= 2)
            #expect(movie.presentationTimes.first == 0)
            #expect(abs(movie.duration - elapsed) < 0.2)

            // Stopping afterwards hands over the file, once.
            let url = try await recorder.stopRecording(deviceID: session.device.id)
            #expect(url == recording.url)
            await #expect(throws: DeviceError.self) { try await recorder.stopRecording(deviceID: session.device.id) }

            // The device can be recorded again.
            let again = ScriptedDisplay(width: 200, height: 300)
            let next = try await recorder.startRecording(of: StubSession(display: again), to: nil)
            #expect(next.url != recording.url)
            try await recorder.stopRecording(deviceID: session.device.id)
        }
    }

    @Test("a picture that cannot be recorded ends the recording but keeps what was written")
    func unreadablePicture() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let display = ScriptedDisplay(width: 200, height: 300)
            let session = StubSession(display: display)
            let recording = try await recorder.startRecording(of: session, to: nil)
            try await Task.sleep(for: .milliseconds(150))
            display.showUnreadableFrame()

            #expect(await waitUntil { await recorder.activeRecordings().isEmpty })
            let url = try await recorder.stopRecording(deviceID: session.device.id)
            #expect(url == recording.url)
            let movie = try await inspectMovie(at: url)
            #expect(movie.frameCount >= 1)
            // The picture that was on screen before the failure lasts until the recording ended.
            #expect(movie.duration >= 0.1)
        }
    }

    @Test("a recording that fails after several pictures keeps the last one for the time it was shown")
    func unreadablePictureAfterSeveral() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let display = ScriptedDisplay(width: 200, height: 300)
            let session = StubSession(display: display)
            let recording = try await recorder.startRecording(of: session, to: nil)
            // Three different pictures, about 60 ms apart, then one that cannot be recorded.
            try await Task.sleep(for: .milliseconds(60))
            display.show(blue: 0xC0)
            try await Task.sleep(for: .milliseconds(60))
            display.show(blue: 0x40)
            try await Task.sleep(for: .milliseconds(60))
            display.showUnreadableFrame()

            #expect(await waitUntil { await recorder.activeRecordings().isEmpty })
            let url = try await recorder.stopRecording(deviceID: session.device.id)
            #expect(url == recording.url)
            let movie = try await inspectMovie(at: url)
            // The last picture is not cut off, and it lasts until the failure, not for no time.
            #expect(movie.frameCount == 3)
            let lastPicture = try #require(movie.presentationTimes.last)
            #expect(movie.duration - lastPicture >= 0.04, "the last picture lasts \(movie.duration - lastPicture) s")
        }
    }

    @Test("a display that only gives unreadable pictures ends with an error that says why")
    func nothingReadable() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let display = ScriptedDisplay(width: 200, height: 300, pixelFormat: 0x5247_4241)
            let session = StubSession(display: display)
            try await recorder.startRecording(of: session, to: nil)
            #expect(await waitUntil { await recorder.activeRecordings().isEmpty })
            let error = await #expect(throws: DeviceError.self) {
                try await recorder.stopRecording(deviceID: session.device.id)
            }
            #expect(error?.errorDescription?.contains("pixel format") == true)
            #expect(try FileManager.default.contentsOfDirectory(atPath: directory.path).isEmpty)
        }
    }

    @Test("a screen that never shows a picture leaves no file and stop says so")
    func noPicture() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let display = ScriptedDisplay(width: 200, height: 300, showsPictureAtStart: false)
            let session = StubSession(display: display)
            try await recorder.startRecording(of: session, to: nil)
            try await Task.sleep(for: .milliseconds(150))
            let error = await #expect(throws: DeviceError.self) {
                try await recorder.stopRecording(deviceID: session.device.id)
            }
            #expect(error?.errorDescription?.contains("did not show a picture") == true)
            #expect(try FileManager.default.contentsOfDirectory(atPath: directory.path).isEmpty)
            #expect(await recorder.activeRecordings().isEmpty)
        }
    }

    @Test("when the first picture comes late the movie starts with it")
    func latePicture() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let display = ScriptedDisplay(width: 200, height: 300, showsPictureAtStart: false)
            let session = StubSession(display: display)
            try await recorder.startRecording(of: session, to: nil)
            try await Task.sleep(for: .milliseconds(400))
            // Exclude the initial wait and measure how long the picture was shown.
            let began = ContinuousClock.now
            display.show(blue: 0xA0)
            try await Task.sleep(for: .milliseconds(300))
            let elapsed = (ContinuousClock.now - began).seconds
            let url = try await recorder.stopRecording(deviceID: session.device.id)
            let movie = try await inspectMovie(at: url)
            #expect(movie.presentationTimes.first == 0)
            #expect(movie.frameCount == 1)
            #expect(abs(movie.duration - elapsed) < 0.15)
        }
    }

    @Test("pictures arriving while the recording is stopped never break the file")
    func stopWhileFramesArrive() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            for round in 0..<12 {
                let session = makeSession(pixelSize: CGSize(width: 200, height: 300), scale: 1)
                let recording = try await recorder.startRecording(of: session, to: nil)
                let display = session.fakeDisplay
                let flood = Task.detached {
                    var step = 0
                    while !Task.isCancelled {
                        step += 1
                        display.render(touch: CGPoint(x: 20 + step % 150, y: 100))
                        await Task.yield()
                    }
                }
                try await Task.sleep(for: .milliseconds(30 + (round % 4) * 17))
                let url = try await recorder.stopRecording(deviceID: session.device.id)
                flood.cancel()
                await flood.value
                #expect(url == recording.url)
                let movie = try await inspectMovie(at: url)
                #expect(movie.frameCount >= 1)
                #expect(zip(movie.presentationTimes, movie.presentationTimes.dropFirst()).allSatisfy { $0 < $1 })
                try FileManager.default.removeItem(at: url)
            }
            #expect(await recorder.activeRecordings().isEmpty)
        }
    }

    @Test("stopping twice at the same moment gives both callers the file")
    func concurrentStops() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let session = makeSession()
            let recording = try await recorder.startRecording(of: session, to: nil)
            try await Task.sleep(for: .milliseconds(150))
            let id = session.device.id
            async let one = try? recorder.stopRecording(deviceID: id)
            async let two = try? recorder.stopRecording(deviceID: id)
            // One of them stopped it; the other either got the same file or was told nothing runs.
            let urls = await [one, two].compactMap { $0 }
            #expect(urls.contains(recording.url))
            #expect(urls.allSatisfy { $0 == recording.url })
            #expect(try await inspectMovie(at: recording.url).frameCount >= 1)
            #expect(await recorder.activeRecordings().isEmpty)
        }
    }
}

extension Duration {
    var seconds: Double {
        Double(components.seconds) + Double(components.attoseconds) / 1e18
    }
}
