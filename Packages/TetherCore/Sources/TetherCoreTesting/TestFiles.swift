import Foundation
import Synchronization

/// Temporary files for tests. Everything a test program makes here sits in one folder of its own,
/// which is removed when the program ends, whether its tests passed or not. Only a program that is
/// killed leaves its folder behind.
public enum TestFiles {
    private static let made = Atomic(0)
    private static let root: URL = {
        let root = FileManager.default.temporaryDirectory
            .appending(path: "tether-test-\(UUID().uuidString.prefix(8))", directoryHint: .isDirectory)
        atexit { try? FileManager.default.removeItem(at: TestFiles.root) }
        return root
    }()

    /// A new empty folder.
    public static func folder() -> URL {
        let folder = root.appending(path: "\(made.add(1, ordering: .relaxed).newValue)", directoryHint: .isDirectory)
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        } catch {
            fatalError("Could not make a folder for the tests: \(error)")
        }
        return folder
    }

    /// A path for a file or folder that does not exist yet, in a new folder that holds nothing else.
    public static func path(_ name: String) -> URL {
        folder().appending(path: name)
    }
}
