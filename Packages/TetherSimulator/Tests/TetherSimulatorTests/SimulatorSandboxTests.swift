import Darwin
import Foundation
import Testing
import TetherCore
import TetherSimulatorBridge

@testable import TetherSimulator

/// A new folder that is removed with the value.
private final class TemporaryFolder {
    let url: URL

    init() throws {
        url = FileManager.default.temporaryDirectory.appending(path: "tether-sandbox-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
    }

    deinit { try? FileManager.default.removeItem(at: url) }
}

struct SimulatorSandboxAccessibilityTests {
    private let udid = "00000000-0000-0000-0000-00000000A001"
    private let key = "ApplicationAccessibilityEnabled"
    private let path = "Library/Preferences/com.apple.Accessibility.plist"

    private func newDevice(in folder: TemporaryFolder) throws -> URL {
        let device = folder.url.appending(path: udid, directoryHint: .isDirectory)
        let data = device.appending(path: "data", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: data, withIntermediateDirectories: true)
        return data
    }

    @Test func missingDeviceDataIsNotRecreated() throws {
        let folder = try TemporaryFolder()
        let data = try newDevice(in: folder)
        try FileManager.default.removeItem(at: data)
        #expect(throws: SimulatorSandboxFailure.unusableFolder) {
            try SimulatorSandbox.prepareAccessibility(dataPath: data.path, udid: udid)
        }
        #expect(!FileManager.default.fileExists(atPath: data.path))
    }

    @Test func aFreshDeviceHasApplicationAccessibilityBeforeSpringBoardStarts() throws {
        let folder = try TemporaryFolder()
        let data = try newDevice(in: folder)
        let file = data.appending(path: path)
        #expect(!FileManager.default.fileExists(atPath: file.path))
        try SimulatorSandbox.prepareAccessibility(dataPath: data.path, udid: udid)
        let bytes = try Data(contentsOf: file)
        let values = try PropertyListSerialization.propertyList(from: bytes, format: nil) as? [String: Bool]
        #expect(values == [key: true])
        let original = try FileManager.default.attributesOfItem(atPath: file.path)[.systemFileNumber] as? NSNumber
        try SimulatorSandbox.prepareAccessibility(dataPath: data.path, udid: udid)
        #expect(try FileManager.default.attributesOfItem(atPath: file.path)[.systemFileNumber] as? NSNumber == original)
    }

    @Test func aCopyKeepsItsOtherPreferencesAndAnUnreadableFileIsLeftAlone() throws {
        let folder = try TemporaryFolder()
        let data = try newDevice(in: folder)
        let file = data.appending(path: path)
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        let saved = try PropertyListSerialization.data(fromPropertyList: [key: false, "ReduceMotionEnabled": true], format: .xml, options: 0)
        try saved.write(to: file)
        try SimulatorSandbox.prepareAccessibility(dataPath: data.path, udid: udid)
        let actual = try PropertyListSerialization.propertyList(from: Data(contentsOf: file), format: nil) as? [String: Bool]
        #expect(actual == [key: true, "ReduceMotionEnabled": true])
        let invalid = Data("unreadable".utf8)
        try invalid.write(to: file)
        #expect(throws: SimulatorSandboxFailure.unusableFolder) {
            try SimulatorSandbox.prepareAccessibility(dataPath: data.path, udid: udid)
        }
        #expect(try Data(contentsOf: file) == invalid)
    }

    @Test func anotherDevicesFolderAndLinksInACopyAreRefused() throws {
        let folder = try TemporaryFolder()
        let data = try newDevice(in: folder)
        let other = try TemporaryFolder()
        let manager = FileManager.default
        #expect(throws: SimulatorSandboxFailure.unusableFolder) {
            try SimulatorSandbox.prepareAccessibility(dataPath: data.path, udid: UUID().uuidString)
        }
        #expect(try manager.contentsOfDirectory(atPath: data.path).isEmpty)
        let file = data.appending(path: path)
        let library = data.appending(path: "Library")
        try manager.createSymbolicLink(at: library, withDestinationURL: other.url)
        #expect(throws: SimulatorSandboxFailure.unusableFolder) {
            try SimulatorSandbox.prepareAccessibility(dataPath: data.path, udid: udid)
        }
        #expect(try manager.contentsOfDirectory(atPath: other.url.path).isEmpty)
        try manager.removeItem(at: library)
        try manager.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        let outside = other.url.appending(path: "outside")
        let saved = try PropertyListSerialization.data(fromPropertyList: [key: false], format: .binary, options: 0)
        try saved.write(to: outside)
        try manager.createSymbolicLink(at: file, withDestinationURL: outside)
        #expect(throws: SimulatorSandboxFailure.unusableFolder) {
            try SimulatorSandbox.prepareAccessibility(dataPath: data.path, udid: udid)
        }
        try manager.removeItem(at: file)
        try manager.linkItem(at: outside, to: file)
        #expect(throws: SimulatorSandboxFailure.unusableFolder) {
            try SimulatorSandbox.prepareAccessibility(dataPath: data.path, udid: udid)
        }
        #expect(try Data(contentsOf: outside) == saved)
    }

    @Test func theDeviceItselfCannotBeALink() throws {
        let folder = try TemporaryFolder()
        let other = try TemporaryFolder()
        let target = other.url.appending(path: "data", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: target, withIntermediateDirectories: false)
        let device = folder.url.appending(path: udid)
        try FileManager.default.createSymbolicLink(at: device, withDestinationURL: other.url)
        #expect(throws: SimulatorSandboxFailure.unusableFolder) {
            try SimulatorSandbox.prepareAccessibility(dataPath: device.appending(path: "data").path, udid: udid)
        }
        #expect(try FileManager.default.contentsOfDirectory(atPath: target.path).isEmpty)
    }
}

struct SimulatorSandboxProfileTests {
    private func folders(device: String = "/private/tmp/set/A/data", tools: [String] = []) -> SimulatorSandboxFolders {
        SimulatorSandboxFolders(
            device: device, runtime: "/private/tmp/runtime", scratch: "/private/var/tmp/scratch", logs: "/private/tmp/logs",
            sockets: "/private/tmp/sockets", staging: "/private/tmp/staging", tools: tools)
    }

    @Test func aPathCannotEndItsString() throws {
        #expect(try SimulatorSandboxProfile.quoted(#"/a "b" \c"#) == #""/a \"b\" \\c""#)
        for path in ["/a\nb", "/a\u{0}b", "/a\tb", "/a\u{7F}", "relative", "", "/"] {
            #expect(throws: SimulatorSandboxProfile.PathError.unusable) { try SimulatorSandboxProfile.quoted(path) }
        }
    }

    @Test func everyDeclaredPortHasOneRule() throws {
        let text = try SimulatorSandboxProfile.text(for: folders(), ports: [8081...8081, 3000...3002, 3002...3003])
        let rules = text.split(separator: "\n").filter { $0.hasPrefix("(allow network-outbound (remote ip \"localhost:") }
        #expect(rules.count == 5)
        #expect(rules.first == "(allow network-outbound (remote ip \"localhost:3000\"))")
        #expect(try !SimulatorSandboxProfile.text(for: folders(), ports: []).contains("remote ip \"localhost:3"))
    }

    @Test func aNewWorkerMarksItsRoutingFolderForCreationBeforeBoot() throws {
        let state = try TemporaryFolder()
        let routing = state.url.appending(path: "NetworkRouting")
        let backend = SimulatorBackend(networkRouteDirectory: routing)
        let tool = try #require(backend.sandboxTools.first { $0.path == routing.path })
        #expect(!FileManager.default.fileExists(atPath: routing.path))
        #expect(tool.hasDirectoryPath)
    }

    @Test func aDeviceKeepsItsPortForACaptureProxy() throws {
        let folder = try TemporaryFolder()
        let udid = "00000000-0000-0000-0000-00000000A001"
        try SimulatorSandbox.makePrivate(folder.url.appending(path: udid))
        let sandbox = SimulatorSandbox(ports: [], directory: folder.url)
        #expect(sandbox.proxyPort(udid) == nil)
        let port = try sandbox.keepProxyPort(udid, starts: true)
        #expect(SimulatorSandbox.proxyPorts.contains(port) && sandbox.proxyPort(udid) == port)
        #expect(try sandbox.keepProxyPort(udid, starts: false) == port)
        // Declared for something else since: a device that runs keeps it, one that starts does not.
        let declared = SimulatorSandbox(ports: [port...port], directory: folder.url)
        #expect(try declared.keepProxyPort(udid, starts: false) == port)
        #expect(try declared.keepProxyPort(udid, starts: true) != port)
        let text = try SimulatorSandboxProfile.text(for: folders(), ports: [], proxyPort: port)
        #expect(text.contains("(allow network-outbound (remote ip \"localhost:\(port)\"))"))
    }

    @Test func thisMacCompilesTheProfile() throws {
        let text = try SimulatorSandboxProfile.text(
            for: folders(device: #"/private/tmp/a "quote" \ and é"#, tools: ["/private/tmp/tool"]), ports: [2000...3023])
        #expect(try !SimulatorSandboxProfile.compiled(text).isEmpty)
        #expect(throws: (any Error).self) { try SimulatorSandboxProfile.compiled("(version 1)(allow nonsense)") }
    }

    /// The kernel's own answer for each way to write this Mac's loopback address. `localhost` in the
    /// rule language does not cover all of them.
    @Test(arguments: ["127.0.0.1", "0.0.0.0", "::1", "::", "::ffff:127.0.0.1", "::ffff:0.0.0.0"])
    func onlyADeclaredPortOfThisMacCanBeReached(_ address: String) async throws {
        let six = address.contains(":")
        let (listener, port) = try listen(six && !address.contains("ffff") ? "::1" : "127.0.0.1")
        defer { close(listener) }
        func reaches(_ profile: String) async throws -> Bool {
            try await Subprocess.run(
                URL(filePath: "/usr/bin/sandbox-exec"),
                arguments: ["-p", profile, "/usr/bin/nc", six ? "-6" : "-4", "-n", "-z", "-w", "2", address, String(port)],
                timeout: .seconds(20)
            ).succeeded
        }
        // What `nc` needs to start on the Mac, where the profile only knows a simulator's programs.
        let start = "(allow process-exec* file-read* file-map-executable mach-lookup)\n"
        #expect(try await reaches("(version 1)(allow default)"))
        #expect(try await !reaches(SimulatorSandboxProfile.text(for: folders(), ports: []) + start))
        if address == "127.0.0.1" || address == "::1" {
            #expect(try await reaches(SimulatorSandboxProfile.text(for: folders(), ports: [port...port]) + start))
        }
    }

    private func listen(_ host: String) throws -> (descriptor: Int32, port: UInt16) {
        var hints = addrinfo()
        hints.ai_flags = AI_NUMERICHOST | AI_NUMERICSERV
        hints.ai_socktype = SOCK_STREAM
        var result: UnsafeMutablePointer<addrinfo>?
        try #require(getaddrinfo(host, "0", &hints, &result) == 0)
        let address = try #require(result)
        defer { freeaddrinfo(address) }
        let descriptor = socket(address.pointee.ai_family, SOCK_STREAM, 0)
        try #require(descriptor >= 0)
        var bound = sockaddr_storage()
        var length = socklen_t(MemoryLayout<sockaddr_storage>.size)
        let status = withUnsafeMutablePointer(to: &bound) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(descriptor, address.pointee.ai_addr, address.pointee.ai_addrlen) == 0
                    && Darwin.listen(descriptor, 8) == 0 && getsockname(descriptor, $0, &length) == 0
            }
        }
        try #require(status)
        // The port sits in the same place for both families.
        let port = withUnsafeBytes(of: &bound) { UInt16(bigEndian: $0.loadUnaligned(fromByteOffset: 2, as: UInt16.self)) }
        return (descriptor, port)
    }

    /// The kernel's own answer: a folder whose name tries to add a rule opens itself and no more.
    @Test func aFolderWithAQuoteOpensOnlyItself() async throws {
        let root = try TemporaryFolder()
        let real = try SimulatorSandbox.realPath(root.url.path)
        // Unquoted, this would name a second folder: the one around it.
        let folder = real + #"/x")(subpath ""# + real
        try FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true)
        try Data("in".utf8).write(to: URL(filePath: folder + "/file"))
        try Data("out".utf8).write(to: URL(filePath: real + "/file"))
        let profile = """
            (version 1)(allow default)(deny file-read-data (subpath \(try SimulatorSandboxProfile.quoted(real))))
            (allow file-read-data (subpath \(try SimulatorSandboxProfile.quoted(folder))))
            """
        func read(_ path: String) async throws -> ProcessOutput {
            try await Subprocess.run(URL(filePath: "/usr/bin/sandbox-exec"), arguments: ["-p", profile, "/bin/cat", path], timeout: .seconds(20))
        }
        #expect(try await read(folder + "/file").standardOutput == "in")
        #expect(try await !read(real + "/file").succeeded)
    }

    @Test func portListsAreReadLikeTheHubsLists() {
        #expect(SimulatorSandbox.ports(from: "8081, 3000-3010") == [8081...8081, 3000...3010])
        for wrong in ["", "80", "8081,", "3010-3000", "1-2-3", "a", "65536", "-5", "+8081", Array(repeating: "8081", count: 33).joined(separator: ",")] {
            #expect(SimulatorSandbox.ports(from: wrong) == nil, "\(wrong)")
        }
    }

    @Test func anInstallationWithoutTheLibraryIsAProblem() throws {
        let folder = try TemporaryFolder()
        #expect(SimulatorSandbox(ports: [], directory: folder.url, library: { nil }).problem() == .libraryMissing)
        #expect(SimulatorSandbox(ports: [], directory: folder.url, library: { URL(filePath: "/a:b") }).problem() == .libraryMissing)
        let library = URL(filePath: "/usr/lib/a.dylib")
        #expect(SimulatorSandbox(ports: [], directory: folder.url, library: { library }).problem() == nil)
        #expect(SimulatorSandbox(ports: [1024...2048], directory: folder.url, library: { library }).problem() == .tooManyPorts)
    }

    @Test func aLinkInThePlaceOfADevicesFolderIsRefused() throws {
        let folder = try TemporaryFolder()
        let data = folder.url.appending(path: "data")
        #expect(try SimulatorSandbox.realFolder(data.path).hasSuffix("/data"))  // the boot makes it
        try FileManager.default.createSymbolicLink(at: data, withDestinationURL: URL(filePath: NSHomeDirectory()))
        #expect(throws: (any Error).self) { try SimulatorSandbox.realFolder(data.path) }
    }

    @Test func aLinkBelowTheDevicesFolderIsFound() throws {
        let folder = try TemporaryFolder()
        let data = folder.url.appending(path: "data")
        try FileManager.default.createDirectory(at: data.appending(path: "tmp/real"), withIntermediateDirectories: true)
        try FileManager.default.createSymbolicLink(at: data.appending(path: "tmp/link"), withDestinationURL: URL(filePath: NSHomeDirectory()))
        func leads(_ path: String) -> Bool { SimulatorDeviceLinks.lead(data.path + path, outOf: data.path) }
        #expect(!leads("/tmp/real") && !leads("/tmp/real/missing/file"))
        #expect(leads("/tmp/link") && leads("/tmp/link/file") && leads("/tmp/../../out"))
        #expect(SimulatorDeviceLinks.lead("/usr/share", outOf: data.path))
        let real = try SimulatorSandbox.realFolder(data.path)
        #expect(!SimulatorDeviceLinks.lead(real + "/tmp/real", outOf: data.path))
    }

    @Test func aFolderOthersCanOpenIsRefusedAndTheProfileIsPrivate() throws {
        let folder = try TemporaryFolder()
        let own = folder.url.appending(path: "own")
        try SimulatorSandbox.makePrivate(own)
        let file = own.appending(path: "profile")
        try SimulatorSandbox.write(Data("one".utf8), to: file)
        try SimulatorSandbox.write(Data("two".utf8), to: file)
        #expect(try Data(contentsOf: file) == Data("two".utf8))
        #expect(try FileManager.default.attributesOfItem(atPath: file.path)[.posixPermissions] as? Int == 0o600)
        #expect(try FileManager.default.contentsOfDirectory(atPath: own.path) == ["profile"])
        #expect(chmod(own.path, 0o755) == 0)
        #expect(throws: (any Error).self) { try SimulatorSandbox.makePrivate(own) }
    }

    @Test func everyReasonIsOneSentenceWithoutAPath() {
        for failure in SimulatorSandboxFailure.allCases {
            #expect(failure.sentence.hasSuffix(".") && !failure.sentence.contains("/") && failure.sentence.lowercased().contains("sandbox"))
            #expect(!failure.sentence.contains("\n"))
        }
    }

    @Test func aStagedCopyIsInTheFolderOnlyWhileItIsUsed() async throws {
        let folder = try TemporaryFolder()
        let app = folder.url.appending(path: "One.app")
        try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
        try Data("x".utf8).write(to: app.appending(path: "Info.plist"))
        let staging = folder.url.appending(path: "staging")
        try FileManager.default.createDirectory(at: staging, withIntermediateDirectories: true)
        let copies = try await SimulatorStaging(directory: staging).copies(of: [app, app])
        #expect(copies.paths.count == 2 && copies.paths.allSatisfy { $0.hasPrefix(staging.path) && $0.hasSuffix("/One.app") })
        #expect(copies.paths.allSatisfy { FileManager.default.fileExists(atPath: $0 + "/Info.plist") })
        copies.remove()
        #expect(try FileManager.default.contentsOfDirectory(atPath: staging.path).isEmpty)
        #expect(try await SimulatorStaging(directory: nil).copies(of: [app]).paths == [app.path])
    }
}

struct SimulatorSandboxCheckTests {
    private static let udid = "00000000-0000-0000-0000-00000000A001"

    private func check(inside: [pid_t: Bool], programs: [pid_t: String] = [:], belonging: Set<pid_t> = []) -> SimulatorSandboxCheck {
        let table = [
            MacProcess(pid: 10, parent: 1, name: "launchd_sim", arguments: ["launchd_sim", "/set/\(Self.udid)/data/var/run/launchd_bootstrap.plist"]),
            MacProcess(pid: 11, parent: 10, name: "SpringBoard", arguments: []),
            MacProcess(pid: 12, parent: 1, name: "App", arguments: []),
            MacProcess(pid: 13, parent: 1, name: "backboardd", arguments: []),
            MacProcess(pid: 14, parent: 1, name: "Finder", arguments: []),
        ]
        return SimulatorSandboxCheck(
            udid: Self.udid, dataPath: "/set/\(Self.udid)/data", runtimePath: "/runtime",
            source: .init(
                processes: { table }, program: { programs[$0] }, belongs: { pid, _ in belonging.contains(pid) },
                isSandboxed: { inside[$0] }))
    }

    private let programs: [pid_t: String] = [
        12: "/set/00000000-0000-0000-0000-00000000A001/data/Containers/Bundle/App", 13: "/runtime/usr/libexec/backboardd",
        14: "/System/Finder",
    ]

    @Test func everyProcessOfTheDeviceHasToBeInside() throws {
        try check(inside: [10: true, 11: true, 14: false]).requireAllInside()
        #expect(throws: SimulatorSandboxFailure.processOutside) {
            try check(inside: [10: true, 11: false]).requireAllInside()
        }
        // Gone since the list was read.
        try check(inside: [10: true]).requireAllInside()
        #expect(throws: SimulatorSandboxFailure.noProcess) { try check(inside: [:]).requireAllInside() }
    }

    @Test func aProcessThatLeftTheTreeIsFoundByItsProgram() throws {
        #expect(throws: SimulatorSandboxFailure.processOutside) {
            try check(inside: [10: true, 11: true, 12: false], programs: programs).requireAllInside()
        }
    }

    @Test func aRuntimeProgramStartedForTheDeviceElsewhereIsFound() throws {
        let inside: [pid_t: Bool] = [10: true, 11: true, 12: true, 13: false]
        #expect(throws: SimulatorSandboxFailure.processOutside) {
            try check(inside: inside, programs: programs, belonging: [13]).requireAllInside()
        }
        try check(inside: inside, programs: programs).requireAllInside()  // another device's
    }

    @Test func aDeviceWithoutProcessesIsNoSandboxedDevice() {
        let empty = SimulatorSandboxCheck(
            udid: Self.udid, dataPath: "/set", runtimePath: "/runtime",
            source: .init(processes: { [] }, program: { _ in nil }, belongs: { _, _ in false }, isSandboxed: { _ in true }))
        #expect(throws: SimulatorSandboxFailure.noProcess) { try empty.requireAllInside() }
    }

    @Test func theLiveSourceTellsASandboxedProcessFromAnother() async throws {
        #expect(SimulatorSandboxCheck.Source.live.isSandboxed(getpid()) == (TSBProcessIsSandboxed(getpid()) == 1))
        #expect(SimulatorSandboxCheck.Source.live.isSandboxed(99_999_999) == nil)
        let process = Process()
        process.executableURL = URL(filePath: "/usr/bin/sandbox-exec")
        process.arguments = ["-p", "(version 1)(allow default)", "/bin/sleep", "30"]
        process.environment = ["TETHER_TEST_MARK": "a b"]
        try process.run()
        defer { process.terminate() }
        let pid = process.processIdentifier
        try await waitForSimulator(until: .now + .seconds(20), interval: .milliseconds(20), operation: "the sandbox") { _ in
            SimulatorSandboxCheck.Source.live.isSandboxed(pid) == true
        }
        #expect(SimulatorSandboxCheck.Source.live.program(pid) == "/bin/sleep")
    }

    @Test func onlyRefusalsPassTheTestInsideTheDevice() throws {
        let good = "file=refused\nport=refused\nport6=refused\nmapped=refused\nprogram=refused\nown=works\n"
        try SimulatorSandboxTest.judge(good, wasReached: false)
        #expect(throws: SimulatorSandboxFailure.testReached) { try SimulatorSandboxTest.judge(good, wasReached: true) }
        for what in ["file", "port", "port6", "mapped", "program"] {
            #expect(throws: SimulatorSandboxFailure.testNotRun) {
                try SimulatorSandboxTest.judge(good.replacing("\(what)=refused\n", with: ""), wasReached: false)
            }
            #expect(throws: SimulatorSandboxFailure.testReached) {
                try SimulatorSandboxTest.judge("\(what)=reached\n" + good, wasReached: false)
            }
            #expect(throws: SimulatorSandboxFailure.testNotRun) {
                try SimulatorSandboxTest.judge("\(what)=refused\n" + good, wasReached: false)
            }
            #expect(throws: SimulatorSandboxFailure.testReached) {
                try SimulatorSandboxTest.judge(good.replacing("\(what)=refused", with: "\(what)=reached"), wasReached: false)
            }
            #expect(throws: SimulatorSandboxFailure.testNotRun) {
                try SimulatorSandboxTest.judge(good.replacing("\(what)=refused", with: "\(what)=No such file or directory"), wasReached: false)
            }
        }
        #expect(throws: SimulatorSandboxFailure.testFailed) {
            try SimulatorSandboxTest.judge(good.replacing("own=works", with: "own=Operation not permitted"), wasReached: false)
        }
        #expect(throws: SimulatorSandboxFailure.testNotRun) { try SimulatorSandboxTest.judge("Darwin Bootstrapper Version 7.0.0", wasReached: false) }
    }

    @Test func refusalsPassWhenBothListenersStayQuiet() async throws {
        let folder = try TemporaryFolder()
        let sandbox = SimulatorSandbox(ports: [], directory: folder.url)
        let simctl = Simctl(developerDirectory: folder.url) { _, _, _, _ in
            let answer = "file=refused\nport=refused\nport6=refused\nmapped=refused\nprogram=refused\nown=works\n"
            return ProcessOutput(status: 0, standardOutput: answer, standardError: "")
        }
        try await SimulatorSandboxTest.run(udid: "TetherTest-sandbox", sandbox: sandbox, environment: [:], simctl: simctl)
        #expect(try FileManager.default.contentsOfDirectory(atPath: folder.url.path).isEmpty)
    }

    @Test(arguments: [false, true])
    func anUnsuccessfulSelfTestReportsCancellationOnlyWhenCancelled(_ cancel: Bool) async throws {
        let folder = try TemporaryFolder()
        let sandbox = SimulatorSandbox(ports: [], directory: folder.url)
        let simctl = Simctl(developerDirectory: folder.url) { _, _, _, _ in
            if cancel { withUnsafeCurrentTask { $0?.cancel() } }
            return ProcessOutput(status: 1, standardOutput: "", standardError: "")
        }
        let task = Task {
            try await SimulatorSandboxTest.run(udid: "TetherTest-sandbox", sandbox: sandbox, environment: [:], simctl: simctl)
        }
        if cancel {
            await #expect(throws: CancellationError.self) { try await task.value }
        } else {
            await #expect(throws: SimulatorSandboxFailure.testNotRun) { try await task.value }
        }
        #expect(try FileManager.default.contentsOfDirectory(atPath: folder.url.path).isEmpty)
    }

    @Test(arguments: ["127.0.0.1", "::1"])
    func aConnectionToEitherListenerFailsTheCheckEvenIfTheDeviceReportsRefusals(_ host: String) async throws {
        let folder = try TemporaryFolder()
        let sandbox = SimulatorSandbox(ports: [8081...8081], directory: folder.url)
        let simctl = Simctl(developerDirectory: folder.url) { _, _, environment, _ in
            let test = try #require(environment["SIMCTL_CHILD_" + SimulatorSandboxLibrary.testVariable])
            let fields = test.split(separator: " ", maxSplits: 2)
            try #require(fields.count == 3)
            #expect(FileManager.default.fileExists(atPath: String(fields[2])))
            let port = try #require(UInt16(fields[host == "::1" ? 1 : 0]))
            try #require(port != 0 && port != 8081)
            var hints = addrinfo()
            hints.ai_flags = AI_NUMERICHOST | AI_NUMERICSERV
            hints.ai_socktype = SOCK_STREAM
            var result: UnsafeMutablePointer<addrinfo>?
            let lookup = getaddrinfo(host, String(port), &hints, &result)
            try #require(lookup == 0)
            let address = try #require(result)
            defer { freeaddrinfo(address) }
            let descriptor = socket(address.pointee.ai_family, SOCK_STREAM, 0)
            try #require(descriptor >= 0)
            defer { close(descriptor) }
            try #require(connect(descriptor, address.pointee.ai_addr, address.pointee.ai_addrlen) == 0)
            let answer = "file=refused\nport=refused\nport6=refused\nmapped=refused\nprogram=refused\nown=works\n"
            return ProcessOutput(status: 0, standardOutput: answer, standardError: "")
        }
        await #expect(throws: SimulatorSandboxFailure.testReached) {
            try await SimulatorSandboxTest.run(udid: "TetherTest-sandbox", sandbox: sandbox, environment: [:], simctl: simctl)
        }
        #expect(try FileManager.default.contentsOfDirectory(atPath: folder.url.path).isEmpty)
    }

    @Test func onlyTheBootThatCompletedTheCheckGetsARecord() async throws {
        let folder = try TemporaryFolder()
        let state = SimulatorBootState(directory: folder.url)
        let sandbox = SimulatorSandbox(ports: [8081...8081], directory: folder.url)
        let launcher = try #require(SimulatorBootState.Launcher.identity(of: getpid()))
        let boot = SimulatorSandbox.Boot(time: "first", launcher: launcher)
        let replacement = SimulatorBootState.Launcher(pid: launcher.pid, seconds: launcher.seconds + 1, microseconds: launcher.microseconds)
        let changes: [SimulatorSandbox.Boot?] = [
            nil, .init(time: "second", launcher: launcher), .init(time: boot.time, launcher: replacement),
        ]
        for change in changes {
            var current: SimulatorSandbox.Boot? = boot
            await #expect(throws: SimulatorSandboxFailure.noProcess) {
                try await sandbox.confirmBoot(udid: Self.udid, state: state, current: { current }) {
                    current = change
                }
            }
            #expect(state.record(udid: Self.udid, bootTime: boot.time) == nil)
            #expect(state.record(udid: Self.udid, bootTime: change?.time) == nil)
        }
        try await sandbox.confirmBoot(udid: Self.udid, state: state, current: { boot }) {
            #expect(state.record(udid: Self.udid, bootTime: boot.time) == nil)
        }
        let record = try #require(state.record(udid: Self.udid, bootTime: boot.time))
        #expect(record.checkedLauncher == launcher)
        #expect(record.sandboxPorts == sandbox.ports)
    }

    @Test func aFailedOrCancelledSelfTestLeavesNoBootRecord() async throws {
        let folder = try TemporaryFolder()
        let state = SimulatorBootState(directory: folder.url)
        let sandbox = SimulatorSandbox(directory: folder.url)
        let launcher = try #require(SimulatorBootState.Launcher.identity(of: getpid()))
        let boot = SimulatorSandbox.Boot(time: "first", launcher: launcher)
        await #expect(throws: SimulatorSandboxFailure.testFailed) {
            try await sandbox.confirmBoot(udid: Self.udid, state: state, current: { boot }) {
                throw SimulatorSandboxFailure.testFailed
            }
        }
        #expect(state.record(udid: Self.udid, bootTime: boot.time) == nil)
        let task = Task {
            try await sandbox.confirmBoot(udid: Self.udid, state: state, current: { boot }) {
                withUnsafeCurrentTask { $0?.cancel() }
            }
        }
        await #expect(throws: CancellationError.self) { try await task.value }
        #expect(state.record(udid: Self.udid, bootTime: boot.time) == nil)
    }

    @Test func aRunningSimulatorMustHavePassedWithTheRequestedPorts() throws {
        let folder = try TemporaryFolder()
        let sandbox = SimulatorSandbox(ports: [8081...8081], directory: folder.url)
        var record = SimulatorBootState.Record(bootTime: "boot")
        #expect(throws: SimulatorSandboxFailure.testNotRun) { try sandbox.requireVerifiedBoot(nil) }
        #expect(throws: SimulatorSandboxFailure.testNotRun) { try sandbox.requireVerifiedBoot(record) }
        record.sandboxPorts = [8081...8082]
        #expect(throws: SimulatorSandboxFailure.testNotRun) { try sandbox.requireVerifiedBoot(record) }
        record.sandboxPorts = sandbox.ports
        #expect(throws: SimulatorSandboxFailure.testNotRun) { try sandbox.requireVerifiedBoot(record) }
        let launcher = SimulatorBootState.Launcher(pid: 123, seconds: 100, microseconds: 456)
        record.checkedLauncher = launcher
        let later = SimulatorBootState.Launcher(pid: 123, seconds: 100, microseconds: 457)
        #expect(record.verified(for: nil).sandboxPorts == nil)
        #expect(record.verified(for: later).sandboxPorts == nil)
        #expect(record.verified(for: launcher) == record)
        try sandbox.requireVerifiedBoot(record)
        let closed = SimulatorSandbox(ports: [], directory: folder.url)
        #expect(throws: SimulatorSandboxFailure.testNotRun) { try closed.requireVerifiedBoot(record) }
        record.sandboxPorts = []
        try closed.requireVerifiedBoot(record)
    }

    @Test func aRunningDeviceRequiresEvidenceAndAColdOfferRequiresACheckBeforeUse() throws {
        var record = SimulatorRecord(
            udid: Self.udid, name: "Test iPhone", state: 3, isAvailable: true,
            runtimeIdentifier: "com.apple.CoreSimulator.SimRuntime.iOS-27-0", runtimeVersion: "27.0",
            runtimePlatformIdentifier: "com.apple.platform.iphonesimulator", deviceTypeIdentifier: nil, deviceTypeName: nil,
            productFamily: "iPhone", modelIdentifier: nil, mainScreenScale: 3)
        #expect(SimulatorMapping.descriptor(for: record)?.inventoryCapabilities?.contains(.sandboxed) == false)
        #expect(SimulatorMapping.descriptor(for: record)?.inventoryCapabilities?.contains(.logs) == true)
        let running = try #require(SimulatorMapping.descriptor(for: record))
        #expect(SimulatorSandbox.offer(running).inventoryCapabilities?.contains(.sandboxed) == false)
        record.isSandboxed = true
        #expect(SimulatorMapping.descriptor(for: record)?.inventoryCapabilities?.contains(.sandboxed) == true)
        #expect(SimulatorMapping.descriptor(for: record)?.inventoryCapabilities?.contains(.logs) == false)
        record.state = 1
        #expect(SimulatorMapping.descriptor(for: record)?.inventoryCapabilities?.contains(.sandboxed) == false)
        let cold = try #require(SimulatorMapping.descriptor(for: record))
        #expect(SimulatorSandbox.offer(cold).inventoryCapabilities?.contains(.sandboxed) == true)
        #expect(SimulatorSandbox.offer(cold).inventoryCapabilities?.contains(.logs) == false)
        let blueprint = DeviceBlueprint(
            templateID: "phone", runtimeID: "system", platform: .iOS, modelName: "Phone",
            osVersion: "27.0", facts: DeviceFacts(), capabilities: [.logs, .display]
        )
        #expect(SimulatorSandbox.offer(blueprint).capabilities == [.display, .sandboxed])
    }
}

/// On the simulator in `TETHER_SIM_UDID`, which `tether-sim --sandbox=<ports> boot` started, with
/// the same ports in `TETHER_SIM_SANDBOX_PORTS`: at least one, free on this Mac. Set the two for
/// the other live suites as well to run them inside the sandbox.
@Suite(
    .serialized,
    .enabled(
        if: LiveSimulator.enabled && LiveSimulator.udid != nil && LiveSimulator.sandbox?.ports.isEmpty == false,
        "set TETHER_SIM_TESTS=1, TETHER_SIM_UDID and TETHER_SIM_SANDBOX_PORTS to a simulator in a sandbox"))
struct SimulatorSandboxLiveTests {
    @Test func anAppReachesTheDeclaredPortAndACaptureReachesTheProxy() async throws {
        let folder = try TemporaryFolder()
        let sandbox = try #require(LiveSimulator.sandbox)
        let session = try await LiveSimulator.backend().openSimulatorSession(for: DeviceID(try #require(LiveSimulator.udid)))
        let app = try await NetworkFixtureApp.build(in: folder.url)
        let (declared, other, proxy) = (LoggingServer(), LoggingServer(), LoggingServer())
        let result: Result<Void, any Error>
        do {
            try await session.installApp(at: app)
            let declaredPort = try await declared.start(port: Int(try #require(sandbox.ports.first).lowerBound))
            let otherPort = try await other.start()
            #expect(try await outcome(session, port: declaredPort, folder: folder.url) == "200 ok")
            #expect(try await outcome(session, port: otherPort, folder: folder.url)?.hasPrefix("error") == true)
            #expect(declared.lines.count == 1)
            #expect(other.lines.isEmpty, "an app reached a port that is not declared")

            let proxyPort = try await proxy.start(port: Int(try #require(session.networkProxyPort)))
            try await session.setNetworkRoute(
                NetworkRoute(proxyHost: "127.0.0.1", proxyPort: proxyPort, certificateURL: makeTestCertificate(in: folder.url)))
            _ = try await outcome(session, port: otherPort, folder: folder.url)
            #expect(proxy.lines.contains { $0.hasPrefix("GET http://example.com/shared?") }, "\(proxy.lines)")
            result = .success(())
        } catch {
            result = .failure(error)
        }
        for server in [declared, other, proxy] { server.stop() }
        try? await session.setNetworkRoute(nil)
        try? await session.terminateApp(bundleID: NetworkFixtureApp.bundleID)
        try? await session.uninstallApp(bundleID: NetworkFixtureApp.bundleID)
        await session.invalidate()
        try result.get()
    }

    /// Launches the fixture and returns what its request to `localhost` on `port` got.
    private func outcome(_ session: SimulatorSession, port: Int, folder: URL) async throws -> String? {
        let token = UUID().uuidString.prefix(8).lowercased()
        try await session.launchApp(
            bundleID: NetworkFixtureApp.bundleID,
            options: AppLaunchOptions(arguments: ["--token", String(token), "--local-port", String(port)], terminateRunning: true))
        let container = try await Subprocess.run(
            URL(filePath: "/usr/bin/xcrun"),
            arguments: ["simctl", "get_app_container", session.device.id.rawValue, NetworkFixtureApp.bundleID, "data"])
        let file = URL(filePath: container.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines))
            .appending(path: "Documents").appending(path: NetworkFixtureApp.resultsFileName(token: String(token)))
        let deadline = ContinuousClock.now + .seconds(90)
        while ContinuousClock.now < deadline {
            if let data = try? Data(contentsOf: file) {
                return try JSONDecoder().decode(NetworkFixtureApp.Results.self, from: data).results["local"]
            }
            try await Task.sleep(for: .milliseconds(300))
        }
        throw DeviceError.timedOut("the fixture app to write its results")
    }
}
