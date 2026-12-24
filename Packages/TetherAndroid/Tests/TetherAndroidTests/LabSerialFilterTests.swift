import Darwin
import Foundation
import Synchronization
import Testing
import TetherCore
@testable import TetherAndroid

/// A Mac that offers its enrolled lab phones lists only those over ADB. Every other phone is
/// dropped from the server's list before anything is asked of it: no `getprop`, no shell, no
/// session.
@Suite struct LabSerialFilterTests {
    static let enrolled = "0A1B2C3D4E"
    static let other = "9Z8Y7X6W5V"

    /// A loopback ADB server that answers `host:devices-l` with two phones and refuses anything
    /// routed to a device, writing down every request.
    final class RecordingAdbServer: Sendable {
        let requests = Mutex<[String]>([])
        /// Off, it answers as a web server on adb's port would.
        let speaksAdb = Mutex(true)
        let port: Int
        private let listener: Int32

        init() throws {
            let listener = socket(AF_INET, SOCK_STREAM, 0)
            var address = sockaddr_in()
            address.sin_family = sa_family_t(AF_INET)
            address.sin_addr.s_addr = inet_addr("127.0.0.1")
            address.sin_port = 0
            let bound = withUnsafePointer(to: &address) {
                $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(listener, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
            }
            try #require(bound == 0 && listen(listener, 16) == 0)
            var length = socklen_t(MemoryLayout<sockaddr_in>.size)
            _ = withUnsafeMutablePointer(to: &address) {
                $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(listener, $0, &length) }
            }
            self.listener = listener
            port = Int(UInt16(bigEndian: address.sin_port))
            Thread.detachNewThread { [self] in
                while true {
                    let client = accept(listener, nil, nil)
                    if client < 0 { return }
                    serve(client)
                }
            }
        }

        func close() { Darwin.close(listener) }

        private func read(_ client: Int32, _ count: Int) -> Data? {
            var data = Data()
            var buffer = [UInt8](repeating: 0, count: count)
            while data.count < count {
                let got = Darwin.read(client, &buffer, count - data.count)
                if got <= 0 { return nil }
                data.append(contentsOf: buffer[0..<got])
            }
            return data
        }

        private func write(_ client: Int32, _ text: String) {
            let bytes = Array(text.utf8)
            _ = bytes.withUnsafeBytes { Darwin.write(client, $0.baseAddress, bytes.count) }
        }

        private func serve(_ client: Int32) {
            defer { Darwin.close(client) }
            while let header = read(client, 4), let length = Int(String(decoding: header, as: UTF8.self), radix: 16),
                  let body = read(client, length) {
                let request = String(decoding: body, as: UTF8.self)
                requests.withLock { $0.append(request) }
                guard speaksAdb.withLock({ $0 }) else {
                    write(client, "HTTP/1.1 400 Bad Request\r\n\r\n")
                    return
                }
                if request == "host:devices-l" {
                    let list = """
                        \(LabSerialFilterTests.enrolled) device usb:1-1 product:lab model:Test_Phone device:lab transport_id:1
                        \(LabSerialFilterTests.other) device usb:1-2 product:own model:Test_Phone device:own transport_id:2

                        """
                    write(client, "OKAY" + String(format: "%04x", list.utf8.count) + list)
                    return
                }
                // Anything routed to a device: refused, so the probe ends without properties.
                let message = "device offline"
                write(client, "FAIL" + String(format: "%04x", message.utf8.count) + message)
                return
            }
        }

        /// Every request that names `serial`.
        func requests(naming serial: String) -> [String] {
            requests.withLock { $0 }.filter { $0.contains(serial) }
        }
    }

    @Test func anUnenrolledPhoneIsNeverAskedAnything() async throws {
        let server = try RecordingAdbServer()
        defer { server.close() }
        let enrolled = Mutex<Set<String>>([Self.enrolled])
        let backend = AndroidPhysicalBackend(
            server: AdbServerClient(port: server.port, adbExecutable: { nil }),
            onlySerials: { enrolled.withLock { $0 } }
        )
        #expect(try await backend.devices().map(\.id) == [DeviceID(Self.enrolled)])
        // A guessed serial opens nothing.
        await #expect(throws: (any Error).self) { _ = try await backend.openSession(for: DeviceID(Self.other)) }
        #expect(server.requests(naming: Self.other).isEmpty)
        #expect(!server.requests(naming: Self.enrolled).isEmpty)
        // Enrolled while the backend runs: listed from the next listing.
        enrolled.withLock { _ = $0.insert(Self.other) }
        #expect(Set(try await backend.devices().map(\.id)) == [DeviceID(Self.enrolled), DeviceID(Self.other)])
    }

    @Test func withoutAListEveryRealPhoneIsListedAsBefore() async throws {
        let server = try RecordingAdbServer()
        defer { server.close() }
        let backend = AndroidPhysicalBackend(server: AdbServerClient(port: server.port, adbExecutable: { nil }))
        #expect(Set(try await backend.devices().map(\.id)) == [DeviceID(Self.enrolled), DeviceID(Self.other)])
    }

    @Test func anotherProgramOnTheAdbPortIsToldOnceUntilAServerAnswersAgain() async throws {
        let server = try RecordingAdbServer()
        defer { server.close() }
        let refusals = Mutex(0)
        let ends = Mutex(0)
        let backend = AndroidPhysicalBackend(server: AdbServerClient(
            port: server.port, adbExecutable: { nil }, refused: { refusals.withLock { $0 += 1 } },
            accepted: { ends.withLock { $0 += 1 } }
        ))
        _ = try await backend.devices()
        #expect(refusals.withLock { $0 } == 0)
        #expect(ends.withLock { $0 } == 0, "nothing was refused before")
        for expected in 1...2 {
            server.speaksAdb.withLock { $0 = false }
            for _ in 0..<2 { await #expect(throws: DeviceError.self) { _ = try await backend.devices() } }
            #expect(refusals.withLock { $0 } == expected)
            server.speaksAdb.withLock { $0 = true }
            for _ in 0..<2 { #expect(try await backend.devices().count == 2) }
            #expect(ends.withLock { $0 } == expected)
        }
    }
}
