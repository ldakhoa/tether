import Foundation
import TetherCore

/// Hardware a Fleet Android recipe asks for, written into the private worker's `config.ini`.
/// The value travels from the recipe to the daemon as `cores=4,memory=4096,gpu=host`; each part is
/// optional and a missing one keeps the default the AVD would have had.
public struct AndroidWorkerHardware: Equatable, Sendable {
    public static let cores = 1...16
    public static let memoryMB = 512...65_536
    /// Modes the emulator accepts on a Mac without a guest driver.
    public static let gpuModes: Set<String> = ["auto", "host", "swiftshader_indirect"]

    public var cores: Int?
    public var memoryMB: Int?
    public var gpu: String?

    public init(cores: Int? = nil, memoryMB: Int? = nil, gpu: String? = nil) {
        self.cores = cores
        self.memoryMB = memoryMB
        self.gpu = gpu
    }

    public var isEmpty: Bool { cores == nil && memoryMB == nil && gpu == nil }

    /// Reads `cores=N,memory=N,gpu=MODE`. Each key at most once, every value inside the emulator's
    /// range. Returns nil for anything else.
    public init?(argument: String) {
        guard argument.utf8.count <= 64 else { return nil }
        var value = AndroidWorkerHardware()
        for part in argument.split(separator: ",", omittingEmptySubsequences: false) {
            let pair = part.split(separator: "=", maxSplits: 1, omittingEmptySubsequences: false)
            guard pair.count == 2 else { return nil }
            let text = String(pair[1])
            switch pair[0] {
            case "cores" where value.cores == nil:
                guard let n = Self.number(text), Self.cores.contains(n) else { return nil }
                value.cores = n
            case "memory" where value.memoryMB == nil:
                guard let n = Self.number(text), Self.memoryMB.contains(n) else { return nil }
                value.memoryMB = n
            case "gpu" where value.gpu == nil:
                guard Self.gpuModes.contains(text) else { return nil }
                value.gpu = text
            default:
                return nil
            }
        }
        guard !value.isEmpty else { return nil }
        self = value
    }

    private static func number(_ text: String) -> Int? {
        guard !text.isEmpty, text.utf8.count <= 5, text.utf8.allSatisfy({ (48...57).contains($0) }) else { return nil }
        return Int(text)
    }

    /// A recipe asks for no more cores than this Mac has, and no more than half its memory for one
    /// emulator. The recipe was checked where it was saved; the pool may since have moved.
    public func check(processors: Int = ProcessInfo.processInfo.activeProcessorCount,
                      physicalMemory: UInt64 = ProcessInfo.processInfo.physicalMemory) throws {
        if let cores, cores > processors {
            throw DeviceError.operationFailed("The recipe asks for \(cores) cores; this Mac has \(processors).")
        }
        if let memoryMB, UInt64(memoryMB) > physicalMemory >> 21 {
            throw DeviceError.operationFailed("The recipe asks for more than half of this Mac's memory.")
        }
    }

    /// Replaces the matching `config.ini` lines.
    func apply(to lines: inout [(String, String)]) {
        func set(_ key: String, _ value: String) {
            if let index = lines.firstIndex(where: { $0.0 == key }) { lines[index].1 = value }
            else { lines.append((key, value)) }
        }
        if let cores { set("hw.cpu.ncore", String(cores)) }
        if let memoryMB { set("hw.ramSize", String(memoryMB)) }
        if let gpu { set("hw.gpu.mode", gpu) }
    }
}
