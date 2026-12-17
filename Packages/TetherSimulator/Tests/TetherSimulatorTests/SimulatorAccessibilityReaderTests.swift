import Darwin
import Foundation
import Testing
import TetherCore
import TetherSimulatorBridge

@testable import TetherSimulator

/// The connection to the reader inside the simulator, with the test writing the program's side.
struct SimulatorAccessibilityReaderTests {
    private let answers = Pipe()
    private let reader: TSBAXReader

    init() {
        let questions = Pipe()
        reader = TSBAXReader(
            input: dup(questions.fileHandleForWriting.fileDescriptor), output: dup(answers.fileHandleForReading.fileDescriptor))
    }

    /// A message with `body` and the sequence number `sequence`.
    private func message(_ sequence: UInt32, _ body: Data = Data()) -> Data {
        var header = [UInt32(body.count).littleEndian, sequence.littleEndian]
        return Data(bytes: &header, count: 8) + body
    }

    @Test func waitsForTheWholeTimeout() {
        let start = ContinuousClock.now
        #expect(!reader.waitUntilReady(0.4))
        let waited = ContinuousClock.now - start
        #expect(waited >= .milliseconds(380))
        #expect(waited < .seconds(5))
    }

    @Test func isReadyOnceTheProgramSaysSo() throws {
        try answers.fileHandleForWriting.write(contentsOf: message(0, Data([1, 2, 3])))
        #expect(reader.waitUntilReady(5))
    }

    @Test func readsAMessageThatArrivesInPieces() async throws {
        let pieces = message(0, Data(repeating: 7, count: 12))
        let output = answers.fileHandleForWriting
        let writer = Task.detached {
            for piece in [pieces.prefix(3), pieces.dropFirst(3).prefix(9), pieces.dropFirst(12)] {
                try output.write(contentsOf: piece)
                try await Task.sleep(for: .milliseconds(30))
            }
        }
        let reader = self.reader
        #expect(try await runBlocking { reader.waitUntilReady(5) })
        try await writer.value
    }

    @Test func anAnswerToAQuestionIsNotReadiness() throws {
        try answers.fileHandleForWriting.write(contentsOf: message(4))
        #expect(!reader.waitUntilReady(5))
    }

    @Test func doesNotWaitForAProgramThatEnded() throws {
        try answers.fileHandleForWriting.close()
        let start = ContinuousClock.now
        #expect(!reader.waitUntilReady(10))
        #expect(ContinuousClock.now - start < .seconds(5))
    }

    @Test func refusesAMessageOfAnImpossibleSize() throws {
        try answers.fileHandleForWriting.write(contentsOf: Data([0xff, 0xff, 0xff, 0x7f, 0, 0, 0, 0]))
        let start = ContinuousClock.now
        #expect(!reader.waitUntilReady(10))
        #expect(ContinuousClock.now - start < .seconds(5))
    }
}
