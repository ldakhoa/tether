import CoreGraphics
import Foundation
import ImageIO
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

@Suite("Tools")
struct ToolTests {
    @Test func devicesAndScreen() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }

        let devices = try await client.call("list_devices")
        #expect(devices.text.contains("Fake iPhone"))
        #expect(devices.text.contains("FAKE-IPAD"))

        let screenshot = try await client.call("screenshot")
        let image = try #require(screenshot.images.first.flatMap(decode))
        #expect((image.width, image.height) == (402, 874))  // points by default

        let ui = try await client.call("describe_ui")
        #expect(ui.text.hasPrefix("Screen 402×874 points, origin top-left."))
        #expect(ui.text.contains("Button \"Sign In\" id=\"sign-in\" (24,270 354×50)"))

        let saved = try await client.call("save_screenshot")
        #expect(saved.text.hasPrefix("Saved a 1206×2622 PNG screenshot of Fake iPhone to "))
        let files = try FileManager.default.contentsOfDirectory(atPath: fixture.folder.appending(path: "Screenshots").path(percentEncoded: false))
        #expect(files.count == 1)
        #expect(files.first?.hasPrefix("Fake iPhone ") == true)
    }

    @Test func gestures() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()

        #expect(try await client.call("tap", ["label": "Sign In"]).text == "Tapped \"Sign In\" at (201, 295).")
        #expect(phone.events.contains(.touch(.began, CGPoint(x: 201, y: 295))))

        let pinch = try await client.call("pinch", ["scale": 2, "duration_ms": 200])
        #expect(pinch.text.hasPrefix("Pinched at (201, 437) to zoom in ×2"), "\(pinch.text)")
        // The second finger arrives through sendTouches.
        #expect(phone.events.contains { if case .extraTouch = $0 { true } else { false } })

        let before = phone.events.count
        let path: JSON = [["x": 50, "y": 500], ["x": 150, "y": 520], ["x": 250, "y": 500]]
        let swipe = try await client.call("swipe", ["path": path, "duration_ms": 1000])
        #expect(swipe.text.hasPrefix("Swiped along a 3-point path from (50, 500) to (250, 500) in 1000 ms"), "\(swipe.text)")
        let touches = phone.events.dropFirst(before).compactMap { event -> (TouchPhase, CGPoint)? in
            if case .touch(let phase, let point) = event { (phase, point) } else { nil }
        }
        #expect(touches.first?.0 == .began)
        #expect(touches.last?.0 == .ended)
        // One stroke, finely sampled: never more than a few points between updates.
        for (a, b) in zip(touches, touches.dropFirst()) {
            #expect(hypot(a.1.x - b.1.x, a.1.y - b.1.y) <= 4.5)
        }

        #expect(try await client.call("double_tap", ["x": 100, "y": 100]).isError == false)
        #expect(try await client.call("system_action", ["action": "shake"]).text == "Shook the device.")
        #expect(phone.events.contains(.systemAction(.shake)))
    }

    @Test func keyboardButtonsAndFill() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()

        #expect(try await client.call("press_button", ["button": "home"]).isError == false)
        #expect(phone.events.contains(.button(.home)))

        #expect(try await client.call("type_text", ["text": "Hi"]).isError == false)
        #expect(phone.events.contains(.key(HIDKey(0x0B), .down)))  // h

        let fill = try await client.call("fill", ["fields": [["label": "Email", "text": "a@b.c"]], "submit": true])
        #expect(fill.text.contains("Filled \"Email\" with \"a@b.c\"."), "\(fill.text)")
        #expect(fill.text.contains("Pressed Return."))
        #expect(phone.events.contains(.key(.returnKey, .down)))
    }

    @Test func batchStopsAtTheFirstFailure() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call(
            "batch",
            [
                "steps": [
                    ["tool": "tap", "arguments": ["label": "Sign In"]],
                    ["tool": "tap", "arguments": ["label": "Nowhere"]],
                    ["tool": "press_button", "arguments": ["button": "home"]],
                ]
            ]
        )
        #expect(result.isError)
        #expect(result.text.contains("Step 1 (tap): Tapped \"Sign In\""))
        #expect(result.text.contains("Stopped at step 2 of 3 (tap)"))
        #expect(!(try await fixture.phone()).events.contains(.button(.home)))
    }

    @Test func appsDiagnosticsAndFiles() async throws {
        let fixture = Fixture(approvals: [.decide(.allowOnce)])
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()

        #expect(try await client.call("list_apps").text.contains("com.example.Notes"))
        #expect(try await client.call("launch_app", ["bundle_id": "com.example.Notes"]).isError == false)
        #expect(phone.events.contains(.launch("com.example.Notes")))
        #expect(try await client.call("get_foreground_app").text.contains("com.example.Notes"))

        let reports = try await client.call("list_crash_reports", ["kind": "crash"])
        #expect(reports.text.contains("NotesDemo-2026-12-03-101500.ips"))
        let crash = try await client.call("read_crash_report", ["id": "NotesDemo-2026-12-03-101500.ips"])
        #expect(crash.text.contains("EXC_BREAKPOINT"))
        #expect(crash.text.contains("NoteStore.load(id:) + 212 (NoteStore.swift:42)"))

        let logs = try await client.call("read_logs", ["level": "error"])
        #expect(logs.text.contains("Sync failed: the server returned 503"))
        #expect(!logs.text.contains("Sync started"))

        let download = try await client.call("download_app_data", ["bundle_id": "com.example.Notes"])
        #expect(!download.isError, "\(download.text)")
        let package = fixture.folder.appending(path: "Downloads/Notes Demo.xcappdata/AppData/Documents/notes.txt")
        #expect(FileManager.default.fileExists(atPath: package.path(percentEncoded: false)))
    }

    @Test func recordingGoesThroughTheRecordingService() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }

        let start = try await client.call("start_recording")
        #expect(!start.isError, "\(start.text)")
        #expect(fixture.recording.started.map(\.deviceID) == ["FAKE-IPHONE"])
        #expect(await fixture.recording.activeRecordings().count == 1)

        let again = try await client.call("start_recording")
        #expect(again.isError)
        #expect(again.text.contains("already being recorded"))

        let stop = try await client.call("stop_recording")
        #expect(!stop.isError, "\(stop.text)")
        let url = try #require(fixture.recording.started.first?.url)
        #expect(stop.text.contains(url.path(percentEncoded: false)))
        #expect(FileManager.default.fileExists(atPath: url.path(percentEncoded: false)))
        #expect(await fixture.recording.activeRecordings().isEmpty)
    }

    @Test func screenshotsAndPointsFollowTheOrientation() async throws {
        for orientation in DeviceOrientation.allCases {
            let fixture = Fixture()
            let client = try await fixture.started()
            defer { client.close() }
            let phone = try await fixture.phone()
            try await phone.setOrientation(orientation)
            let native = CGSize(width: 402, height: 874)
            let upright = orientation.uprightSize(for: native)

            // The picture is upright: the light band along the native top edge is where a
            // person holding the device sees that edge.
            let shot = try await client.call("screenshot")
            let image = try #require(shot.images.first.flatMap(decode))
            #expect((CGFloat(image.width), CGFloat(image.height)) == (upright.width, upright.height), "\(orientation)")
            let band = orientation.uprightRect(for: CGRect(x: 0, y: 0, width: native.width, height: 54), in: native)
            let far = orientation.uprightRect(for: CGRect(x: 0, y: native.height - 54, width: native.width, height: 54), in: native)
            #expect(brightness(of: image, at: CGPoint(x: band.midX, y: band.midY)) > 0.8, "\(orientation)")
            #expect(brightness(of: image, at: CGPoint(x: far.midX, y: far.midY)) < 0.6, "\(orientation)")

            // describe_ui reports upright frames.
            let ui = try await client.call("describe_ui")
            #expect(ui.text.hasPrefix("Screen \(Int(upright.width))×\(Int(upright.height)) points"), "\(orientation)")
            let button = orientation.uprightRect(for: CGRect(x: 24, y: 270, width: 354, height: 50), in: native)
            #expect(
                ui.text.contains("Button \"Sign In\" id=\"sign-in\" (\(Int(button.minX)),\(Int(button.minY)) \(Int(button.width))×\(Int(button.height)))"),
                "\(orientation): \(ui.text)"
            )

            // An upright point lands on the native point under it.
            let before = phone.events.count
            _ = try await client.call("tap", ["x": 100, "y": 150])
            let expected = orientation.nativePoint(for: CGPoint(x: 100, y: 150), in: native)
            let touch = phone.events.dropFirst(before).first { if case .touch(.began, _) = $0 { true } else { false } }
            #expect(touch == .touch(.began, expected), "\(orientation)")

            // Tapping by label still hits the element.
            let before2 = phone.events.count
            _ = try await client.call("tap", ["label": "Sign In"])
            let labelled = phone.events.dropFirst(before2).first { if case .touch(.began, _) = $0 { true } else { false } }
            #expect(labelled == .touch(.began, CGPoint(x: 201, y: 295)), "\(orientation)")
            await fixture.server.stop()
        }
    }
}

func decode(_ data: Data) -> CGImage? {
    guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
    return CGImageSourceCreateImageAtIndex(source, 0, nil)
}

/// Mean of the red, green and blue components of one pixel, from 0 to 1.
func brightness(of image: CGImage, at point: CGPoint) -> Double {
    var pixel = [UInt8](repeating: 0, count: 4)
    let drawn = pixel.withUnsafeMutableBytes { buffer -> Bool in
        guard
            let context = CGContext(
                data: buffer.baseAddress, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            )
        else { return false }
        // Move the wanted pixel (top-left origin) onto the context's only pixel.
        context.draw(
            image,
            in: CGRect(
                x: -point.x.rounded(.down), y: -(CGFloat(image.height) - 1 - point.y.rounded(.down)),
                width: CGFloat(image.width), height: CGFloat(image.height)
            )
        )
        return true
    }
    guard drawn else { return -1 }
    return (Double(pixel[0]) + Double(pixel[1]) + Double(pixel[2])) / (3 * 255)
}
