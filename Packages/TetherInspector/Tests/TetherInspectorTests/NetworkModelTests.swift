import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherInspector
import TetherInspectorTesting

@MainActor
@Suite struct NetworkModelTests {
    let base = makeFakeSession()
    let service = FakeNetworkCaptureService()

    var deviceID: DeviceID { base.device.id }

    func request(
        _ id: UInt64,
        _ method: String = "GET",
        _ url: String = "https://api.example.com/v1/items",
        status: Int? = 200,
        state: NetworkRequest.State = .completed
    ) -> NetworkRequest {
        let host = URL(string: url)?.host() ?? ""
        return NetworkRequest(id: id, deviceID: deviceID, state: state, method: method, url: url, host: host, status: status)
    }

    /// A model following the service, with its task.
    func running() async -> (NetworkModel, Task<Void, Never>) {
        let model = NetworkModel(session: base, service: service)
        let task = Task { await model.run() }
        return (model, task)
    }

    // MARK: Events

    @Test func appliesSnapshotInsertUpdateAndRemoval() {
        let model = NetworkModel(session: base, service: service)
        model.apply(.snapshot([request(1), request(2)]))
        #expect(model.requests.map(\.id) == [1, 2])

        model.apply(.request(request(3, status: nil, state: .pending)))
        #expect(model.requests.map(\.id) == [1, 2, 3])
        #expect(model.request(withID: 3)?.state == .pending)

        model.apply(.request(request(3, status: 201)))
        #expect(model.requests.map(\.id) == [1, 2, 3])
        #expect(model.request(withID: 3)?.status == 201)

        model.apply(.removed([1, 2]))
        #expect(model.requests.map(\.id) == [3])
        #expect(model.request(withID: 1) == nil)
        model.apply(.request(request(3, status: 204)))
        #expect(model.request(withID: 3)?.status == 204)
        #expect(model.requests.count == 1)

        model.apply(.snapshot([]))
        #expect(model.requests.isEmpty)
    }

    @Test func followsTheServiceWhileRunning() async {
        service.setRequests([request(1)], for: deviceID)
        let (model, task) = await running()
        defer { task.cancel() }
        await waitUntil { model.requests.count == 1 }
        service.emit(request(2, "POST"))
        await waitUntil { model.requests.count == 2 }
        service.remove([1], from: deviceID)
        await waitUntil { model.requests.map(\.id) == [2] }
        service.updateStatus(of: deviceID) { $0.hasSeenTraffic = true }
        await waitUntil { model.status.hasSeenTraffic }
    }

    @Test func removingTheSelectedRequestClosesTheDetail() {
        let model = NetworkModel(session: base, service: service)
        model.apply(.snapshot([request(1), request(2)]))
        model.select(1)
        #expect(model.selectedRequest?.id == 1)
        model.apply(.removed([1]))
        #expect(model.selectedRequest == nil)
    }

    // MARK: Filtering

    @Test func filtersByURLHostMethodAndStatus() {
        let model = NetworkModel(session: base, service: service)
        model.apply(.snapshot([
            request(1, "GET", "https://api.example.com/v1/notes", status: 200),
            request(2, "POST", "https://api.example.com/v1/notes", status: 201),
            request(3, "GET", "https://cdn.example.net/a.png", status: 404),
            request(4, "PUT", "https://sync.example.org/state", status: 500),
        ]))
        model.filterText = "cdn"
        #expect(model.visibleRequests.map(\.id) == [3])
        model.filterText = "post"
        #expect(model.visibleRequests.map(\.id) == [2])
        model.filterText = "/v1/notes"
        #expect(model.visibleRequests.map(\.id) == [1, 2])
        model.filterText = "404"
        #expect(model.visibleRequests.map(\.id) == [3])
        model.filterText = "5"
        #expect(model.visibleRequests.map(\.id) == [4])
        model.filterText = "  "
        #expect(model.visibleRequests.count == 4)
        #expect(!model.isFiltering)
    }

    @Test func errorsOnlyShowsFailuresAndErrorResponses() {
        let model = NetworkModel(session: base, service: service)
        model.apply(.snapshot([
            request(1, status: 200),
            request(2, status: 404),
            request(3, status: 503),
            request(4, status: nil, state: .failed("The server closed the connection.")),
            request(5, status: nil, state: .pending),
        ]))
        model.showsErrorsOnly = true
        #expect(model.visibleRequests.map(\.id) == [2, 3, 4])
        model.filterText = "404"
        #expect(model.visibleRequests.map(\.id) == [2])
    }

    // MARK: Pause

    @Test func pausingFreezesTheListAndResumingCatchesUp() {
        let model = NetworkModel(session: base, service: service)
        model.apply(.snapshot([request(1, status: nil, state: .pending)]))
        model.pause()
        model.apply(.request(request(2)))
        model.apply(.request(request(3)))
        model.apply(.request(request(1, status: 200)))
        #expect(model.visibleRequests.map(\.id) == [1])
        #expect(model.visibleRequests.first?.status == nil)
        #expect(model.pendingCount == 2)
        // The detail shows the request as it is now.
        model.select(1)
        #expect(model.selectedRequest?.status == 200)

        model.resume()
        #expect(model.visibleRequests.map(\.id) == [1, 2, 3])
        #expect(model.visibleRequests.first?.status == 200)
        #expect(model.pendingCount == 0)
    }

    @Test func removalWhilePausedLeavesTheFrozenList() {
        let model = NetworkModel(session: base, service: service)
        model.apply(.snapshot([request(1), request(2)]))
        model.pause()
        model.apply(.removed([1]))
        #expect(model.visibleRequests.map(\.id) == [2])
    }

    @Test func clearEmptiesTheListAndTellsTheService() async {
        service.setRequests([request(1), request(2)], for: deviceID)
        let model = NetworkModel(session: base, service: service)
        model.apply(.snapshot([request(1), request(2)]))
        model.select(2)
        await model.clear()
        #expect(model.requests.isEmpty)
        #expect(model.selectedRequest == nil)
        #expect(service.calls == [.clear(deviceID)])
        #expect(await service.requests(for: deviceID).isEmpty)
    }

    // MARK: Capture

    @Test func demoCaptureCleanupLeavesItsReplacementRunning() async throws {
        let first = try await service.startCaptureReporting(on: base)
        #expect(first.started)
        let original = try #require(first.status.captureID)
        let reused = try await service.startCaptureReporting(on: base)
        #expect(!reused.started)
        #expect(reused.status.captureID == original)
        try await service.stopCapture(deviceID: deviceID, captureID: original)
        #expect(await !service.status(for: deviceID).isCapturing)

        let next = try await service.startCaptureReporting(on: base)
        let replacement = try #require(next.status.captureID)
        #expect(replacement != original)
        try await service.stopCapture(deviceID: deviceID, captureID: original)
        let offline = NetworkConditions.Preset.offline.conditions
        await #expect(throws: DeviceError.self) {
            _ = try await service.setConditions(offline, for: deviceID, captureID: original)
        }
        #expect(await service.status(for: deviceID) == next.status)
        let changed = try await service.setConditions(offline, for: deviceID, captureID: replacement)
        #expect(changed.conditions == offline)
        try await service.stopCapture(deviceID: deviceID, captureID: replacement)
        let stopped = await service.status(for: deviceID)
        #expect(!stopped.isCapturing)
        #expect(stopped.captureID == nil)
        #expect(stopped.conditions == nil)
    }

    @Test func startAndStopCapture() async {
        let (model, task) = await running()
        defer { task.cancel() }
        #expect(!model.status.isCapturing)
        await model.startCapture()
        await waitUntil { model.status.isCapturing }
        #expect(model.status.proxyHost == "127.0.0.1")
        #expect(model.startErrorMessage == nil)
        await model.stopCapture()
        await waitUntil { !model.status.isCapturing }
        #expect(service.calls == [.startCapture(deviceID), .stopCapture(deviceID)])
    }

    @Test func aFailingStartShowsItsMessage() async {
        service.failStart(with: "Port 9090 is in use.")
        let model = NetworkModel(session: base, service: service)
        await model.startCapture()
        #expect(!model.status.isCapturing)
        #expect(!model.isStarting)
        #expect(model.startErrorMessage == "Port 9090 is in use.")

        service.failStart(with: nil)
        await model.startCapture()
        #expect(model.status.isCapturing)
        #expect(model.startErrorMessage == nil)
    }

    @Test func aFailingStopShowsItsMessage() async {
        service.failStop(with: "The simulator didn’t answer.")
        let model = NetworkModel(session: base, service: service)
        await model.startCapture()
        await model.stopCapture()
        #expect(model.status.isCapturing)
        #expect(model.errorMessage == "The simulator didn’t answer.")
    }

    // MARK: Setup

    func status(
        routing: NetworkCaptureStatus.Routing = .manual,
        capturing: Bool = true,
        seen: Bool,
        trust: NetworkCaptureStatus.CertificateTrust
    ) -> NetworkCaptureStatus {
        NetworkCaptureStatus(
            deviceID: deviceID, isCapturing: capturing, routing: routing, proxyHost: "192.168.1.20", proxyPort: 9090,
            certificateDownloadURL: URL(string: "http://192.168.1.20:9091/"), hasSeenTraffic: seen, certificateTrust: trust
        )
    }

    @Test func setupStepsFollowTheStatus() {
        typealias Step = NetworkModel.SetupStep
        func states(_ status: NetworkCaptureStatus) -> [Step.State] {
            NetworkModel.setupSteps(for: status).map(\.state)
        }
        #expect(NetworkModel.setupSteps(for: status(seen: false, trust: .unknown)).map(\.kind)
            == [.proxy, .installCertificate, .trustCertificate])
        #expect(states(status(seen: false, trust: .unknown)) == [.current, .pending, .pending])
        #expect(states(status(seen: true, trust: .unknown)) == [.done, .current, .pending])
        #expect(states(status(seen: true, trust: .rejected)) == [.done, .current, .warning])
        #expect(states(status(seen: true, trust: .trusted)) == [.done, .done, .done])
        #expect(states(status(seen: false, trust: .trusted)) == [.done, .done, .done])

        var downloaded = status(seen: true, trust: .unknown)
        downloaded.hasDownloadedCertificate = true
        #expect(states(downloaded) == [.done, .done, .current])
        downloaded.certificateTrust = .rejected
        #expect(states(downloaded) == [.done, .done, .warning])
    }

    @Test func theGuideShowsUntilAPhoneIsReadAndCanBeReopened() {
        let model = NetworkModel(session: base, service: service)
        model.apply(status(capturing: false, seen: false, trust: .unknown))
        #expect(!model.isSetupGuideVisible)

        model.apply(status(seen: false, trust: .unknown))
        #expect(model.needsSetup)
        #expect(model.isSetupGuideVisible)

        model.apply(status(seen: true, trust: .rejected))
        #expect(model.isSetupGuideVisible)

        model.apply(status(seen: true, trust: .trusted))
        #expect(!model.needsSetup)
        #expect(!model.isSetupGuideVisible)

        model.showSetupGuide()
        #expect(model.isSetupGuideVisible)
        model.hideSetupGuide()
        #expect(!model.isSetupGuideVisible)
    }

    @Test func theGuideCanBeHiddenBeforeSetupIsDone() {
        let model = NetworkModel(session: base, service: service)
        model.apply(status(seen: true, trust: .unknown))
        model.hideSetupGuide()
        #expect(model.needsSetup)
        #expect(!model.isSetupGuideVisible)
        // A new capture starts with the guide again.
        model.apply(status(capturing: false, seen: true, trust: .unknown))
        model.apply(status(seen: false, trust: .unknown))
        #expect(model.isSetupGuideVisible)
    }

    @Test func simulatorsNeedNoGuideButAHintUntilTrafficArrives() {
        let model = NetworkModel(session: base, service: service)
        model.apply(status(routing: .automatic, seen: false, trust: .unknown))
        #expect(!model.needsSetup)
        #expect(!model.isSetupGuideVisible)
        #expect(model.showsRelaunchHint)
        model.apply(status(routing: .automatic, seen: true, trust: .trusted))
        #expect(!model.showsRelaunchHint)
        model.apply(status(routing: .manual, seen: false, trust: .unknown))
        #expect(!model.showsRelaunchHint)
    }

    @Test func anEmulatorNeedsNoRelaunchHintAndShowsTheCertificateStepUntilHTTPSIsRead() {
        var device = base.device
        device.kind = .emulator
        device.platform = .android
        let model = NetworkModel(session: FakeSession(device: device), service: service)
        var current = status(routing: .automatic, seen: false, trust: .unknown)
        model.apply(current)
        #expect(!model.showsRelaunchHint)
        #expect(!model.isSetupGuideVisible)
        #expect(model.certificateStepToShow == nil)

        current.certificateStep = "Install Tether-CA.crt from Downloads."
        model.apply(current)
        #expect(model.certificateStepToShow == "Install Tether-CA.crt from Downloads.")
        current.certificateTrust = .rejected
        model.apply(current)
        #expect(model.certificateStepToShow == "Install Tether-CA.crt from Downloads.")
        current.certificateTrust = .trusted
        model.apply(current)
        #expect(model.certificateStepToShow == nil)
        current.certificateTrust = .unknown
        current.isCapturing = false
        model.apply(current)
        #expect(model.certificateStepToShow == nil)
    }

    // MARK: Bodies and actions

    @Test func loadsABodyOnceAndAgainAfterTheRequestChanges() async {
        let body = NetworkBody(data: Data(#"{"a":1}"#.utf8), contentType: "application/json")
        service.setBody(body, .response, of: 1)
        let model = NetworkModel(session: base, service: service)
        model.apply(.snapshot([request(1)]))
        #expect(model.bodyState(.response, of: 1) == nil)
        await model.loadBody(.response, of: 1)
        #expect(model.bodyState(.response, of: 1) == .loaded(body))
        await model.loadBody(.response, of: 1)
        #expect(service.calls == [.body(.response, 1)])

        await model.loadBody(.request, of: 1)
        #expect(model.bodyState(.request, of: 1) == .loaded(nil))

        model.apply(.request(request(1, status: 200)))
        #expect(model.bodyState(.response, of: 1) == nil)
        await model.loadBody(.response, of: 1)
        #expect(service.calls.count == 3)
    }

    @Test func aBodyFailureIsKeptWithTheBody() async {
        service.failBodies(with: "The request is no longer recorded.")
        let model = NetworkModel(session: base, service: service)
        model.apply(.snapshot([request(1)]))
        await model.loadBody(.response, of: 1)
        #expect(model.bodyState(.response, of: 1) == .failed("The request is no longer recorded."))
    }

    @Test func savesABody() async throws {
        let folder = try makeTemporaryFolder()
        service.setBody(NetworkBody(data: Data("hello".utf8), contentType: "text/plain"), .response, of: 1)
        let model = NetworkModel(session: base, service: service)
        let url = folder.appending(path: "response.txt")
        await model.saveBody(.response, of: 1, to: url)
        #expect(try String(contentsOf: url, encoding: .utf8) == "hello")
        await model.saveBody(.request, of: 1, to: folder.appending(path: "request.bin"))
        #expect(model.errorMessage == "The request has no request body.")
    }

    @Test func copiesCurlAndExportsHAR() async throws {
        service.setRequests([request(1, "POST", status: 500), request(2, status: 200)], for: deviceID)
        let model = NetworkModel(session: base, service: service)
        model.apply(.snapshot(await service.requests(for: deviceID)))
        #expect(await model.curlCommand(for: 1) == "curl -X POST 'https://api.example.com/v1/items'")
        #expect(await model.curlCommand(for: 99) == nil)
        #expect(model.errorMessage == "The request is no longer recorded.")

        model.errorMessage = nil
        let folder = try makeTemporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let url = folder.appending(path: "Test iPhone.har")
        await model.exportHAR(to: url)
        #expect(try String(contentsOf: url, encoding: .utf8).contains(#""status":200"#))
        model.showsErrorsOnly = true
        await model.exportHAR(to: url)
        #expect(try !String(contentsOf: url, encoding: .utf8).contains(#""status":200"#))
        #expect(service.calls.suffix(2) == [.exportHAR(deviceID, nil), .exportHAR(deviceID, [1])])
        #expect(model.errorMessage == nil)
        #expect(try FileManager.default.contentsOfDirectory(atPath: folder.path) == ["Test iPhone.har"])
    }

    @Test func aFailedExportLeavesTheFileThatWasThere() async throws {
        service.setRequests([request(1)], for: deviceID)
        let model = NetworkModel(session: base, service: service)
        let folder = try makeTemporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let url = folder.appending(path: "mine.har")
        try Data("an earlier export".utf8).write(to: url)
        service.setExportError(POSIXError(.ENOSPC))
        await model.exportHAR(to: url)
        #expect(model.errorMessage?.contains("mine.har") == true, "\(model.errorMessage ?? "no error")")
        #expect(try String(contentsOf: url, encoding: .utf8) == "an earlier export")
        #expect(try FileManager.default.contentsOfDirectory(atPath: folder.path) == ["mine.har"])
    }

    @Test func anExportThatCannotBeSavedSaysWhatFoundationSays() async throws {
        let model = NetworkModel(session: base, service: service)
        let folder = try makeTemporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        for url in [folder.appending(path: "missing/mine.har"), URL(filePath: "/System/mine.har")] {
            await model.exportHAR(to: url)
            let expected = #expect(throws: (any Error).self) { try Data().write(to: url, options: .atomic) }
            #expect(model.errorMessage == expected?.localizedDescription)
        }
    }

    @Test func anExportKeepsPermissionsAndLinks() async throws {
        let model = NetworkModel(session: base, service: service)
        let folder = try makeTemporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let (real, link) = (folder.appending(path: "real.har"), folder.appending(path: "link.har"))
        #expect(FileManager.default.createFile(atPath: real.path, contents: nil, attributes: [.posixPermissions: 0o600]))
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: real)
        await model.exportHAR(to: link)
        #expect(try FileManager.default.destinationOfSymbolicLink(atPath: link.path) == real.path)
        #expect(try String(contentsOf: real, encoding: .utf8).contains("entries"))
        #expect(try FileManager.default.attributesOfItem(atPath: real.path)[.posixPermissions] as? Int == 0o600)
    }

    @Test func anExportReplacesAReadOnlyFile() async throws {
        let model = NetworkModel(session: base, service: service)
        let folder = try makeTemporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let url = folder.appending(path: "mine.har")
        #expect(FileManager.default.createFile(atPath: url.path, contents: nil, attributes: [.posixPermissions: 0o444]))
        await model.exportHAR(to: url)
        #expect(model.errorMessage == nil)
        #expect(try String(contentsOf: url, encoding: .utf8).contains("entries"))
        #expect(try FileManager.default.attributesOfItem(atPath: url.path)[.posixPermissions] as? Int == 0o444)
    }

    @Test func anExportWritesInPlaceWhereItMayNotAddAFile() async throws {
        let model = NetworkModel(session: base, service: service)
        let folder = try makeTemporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let url = folder.appending(path: "mine.har")
        try Data("an earlier export".utf8).write(to: url)
        // Files here may be written and removed, but not added.
        let chmod = try Process.run(
            URL(filePath: "/bin/chmod"), arguments: ["+a", "everyone deny add_file", folder.path])
        chmod.waitUntilExit()
        #expect(chmod.terminationStatus == 0)
        #expect(throws: (any Error).self) { try Data().write(to: folder.appending(path: "other.har")) }
        await model.exportHAR(to: url)
        #expect(model.errorMessage == nil)
        #expect(try String(contentsOf: url, encoding: .utf8).contains("entries"))

        // A failure names the chosen file and does not remove it.
        service.setExportError(POSIXError(.ENOSPC))
        await model.exportHAR(to: url)
        #expect(model.errorMessage?.contains("mine.har") == true, "\(model.errorMessage ?? "no error")")
        #expect(try FileManager.default.contentsOfDirectory(atPath: folder.path) == ["mine.har"])
    }

    @Test func suggestsFileNamesFromTheMediaType() {
        #expect(NetworkModel.suggestedFileName(for: .response, contentType: "application/json; charset=utf-8") == "response.json")
        #expect(NetworkModel.suggestedFileName(for: .response, contentType: "application/problem+json") == "response.json")
        #expect(NetworkModel.suggestedFileName(for: .request, contentType: "image/png") == "request.png")
        #expect(NetworkModel.suggestedFileName(for: .response, contentType: nil) == "response.bin")
    }
}

@Suite struct NetworkFormatTests {
    @Test func prettyPrintsJSON() {
        let pretty = NetworkFormat.prettyJSON(Data(#"{"b":[1,2],"a":"x/y"}"#.utf8))
        #expect(pretty == """
            {
              "a" : "x/y",
              "b" : [
                1,
                2
              ]
            }
            """)
        #expect(NetworkFormat.prettyJSON(Data("42".utf8)) == "42")
        #expect(NetworkFormat.prettyJSON(Data("not json".utf8)) == nil)
    }

    @Test func choosesHowToShowABody() {
        func content(_ text: String, _ type: String?) -> NetworkModel.BodyContent {
            NetworkFormat.content(of: NetworkBody(data: Data(text.utf8), contentType: type))
        }
        #expect(content(#"{"a":1}"#, "application/json; charset=utf-8") == .json("{\n  \"a\" : 1\n}"))
        #expect(content("{broken", "application/json") == .text("{broken"))
        #expect(content("<p>Hi</p>", "text/html") == .text("<p>Hi</p>"))
        #expect(content("a=1&b=2", "application/x-www-form-urlencoded") == .text("a=1&b=2"))
        #expect(content("PNG", "image/png") == .image(Data("PNG".utf8)))
        #expect(content("plain words", nil) == .text("plain words"))
        let binary = NetworkFormat.content(of: NetworkBody(data: Data([0, 1, 2, 255]), contentType: "application/octet-stream"))
        #expect(binary == .binary(4, "application/octet-stream"))
        let pdf = NetworkFormat.content(of: NetworkBody(data: Data("%PDF".utf8), contentType: "application/pdf"))
        #expect(pdf == .binary(4, "application/pdf"))
        // The request's Content-Type stands in when the body has none.
        let fallback = NetworkFormat.content(of: NetworkBody(data: Data("[1]".utf8)), fallbackContentType: "application/json")
        #expect(fallback == .json("[\n  1\n]"))
    }

    @Test func formatsSizes() {
        #expect(NetworkFormat.byteCount(0) == "0 B")
        #expect(NetworkFormat.byteCount(512) == "512 B")
        #expect(NetworkFormat.byteCount(2_310).lowercased().hasSuffix("kb"))
        #expect(NetworkFormat.byteCount(4_812_330).lowercased().hasSuffix("mb"))
    }

    @Test func formatsDurations() {
        #expect(NetworkFormat.duration(0.0004) == "0 ms")
        #expect(NetworkFormat.duration(0.134) == "134 ms")
        #expect(NetworkFormat.duration(1.2449) == "1.24 s")
        #expect(NetworkFormat.duration(12.53) == "12.5 s")
        #expect(NetworkFormat.duration(125) == "2 min 5 s")
        #expect(NetworkFormat.duration(-1) == "0 ms")
    }
}
