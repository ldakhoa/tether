import Foundation
import Testing
import TetherRemoteKit
@testable import TetherRemoteHost

/// The files a build signed ad hoc keeps its remote control identity and pairings in, instead of
/// the Keychain: only the person can read them, a write never leaves half a file, and a missing
/// or damaged file is told apart from an empty one.
struct FileSecureStoreTests {
    /// A folder of the test's own, removed at the end. The store's folder is one level below it,
    /// so the store has to make it.
    private final class Scratch {
        let root: URL
        let directory: URL

        init() throws {
            root = FileManager.default.temporaryDirectory.appending(path: "FileSecureStoreTests-\(UUID().uuidString)", directoryHint: .isDirectory)
            directory = root.appending(path: "Remote Control", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        }

        deinit { try? FileManager.default.removeItem(at: root) }
    }

    private func permissions(_ url: URL) throws -> Int {
        let attributes = try FileManager.default.attributesOfItem(atPath: url.path(percentEncoded: false))
        return (attributes[.posixPermissions] as? NSNumber)?.intValue ?? -1
    }

    private func entries(_ url: URL) throws -> [String] {
        try FileManager.default.contentsOfDirectory(atPath: url.path(percentEncoded: false)).sorted()
    }

    @Test func roundTrips() throws {
        let scratch = try Scratch()
        let store = FileSecureStore(directory: scratch.directory)
        #expect(try store.data(for: "paired-clients") == nil)
        try store.set(Data("one".utf8), for: "paired-clients")
        #expect(try store.data(for: "paired-clients") == Data("one".utf8))
        try store.set(Data(), for: "empty")
        #expect(try store.data(for: "empty") == Data())
        try store.remove("paired-clients")
        #expect(try store.data(for: "paired-clients") == nil)
        // Removing what is not there is not an error.
        try store.remove("paired-clients")
    }

    @Test func onlyThePersonCanReadIt() throws {
        let scratch = try Scratch()
        let store = FileSecureStore(directory: scratch.directory)
        try store.set(Data("secret".utf8), for: "host-identity")
        #expect(try permissions(scratch.directory) == 0o700)
        #expect(try permissions(store.url(for: "host-identity")) == 0o600)
    }

    @Test func aFolderThatWasOpenIsClosedOnTheNextWrite() throws {
        let scratch = try Scratch()
        try FileManager.default.createDirectory(at: scratch.directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o755])
        try FileSecureStore(directory: scratch.directory).set(Data("secret".utf8), for: "host-identity")
        #expect(try permissions(scratch.directory) == 0o700)
    }

    @Test func aWriteReplacesTheFileWhole() throws {
        let scratch = try Scratch()
        let store = FileSecureStore(directory: scratch.directory)
        try store.set(Data("old contents".utf8), for: "paired-clients")
        // A reader that opened the old file keeps reading the old contents: the new ones went to
        // another file that took its place, rather than over it.
        let reader = try FileHandle(forReadingFrom: store.url(for: "paired-clients"))
        defer { try? reader.close() }
        try store.set(Data("new".utf8), for: "paired-clients")
        #expect(try reader.readToEnd() == Data("old contents".utf8))
        #expect(try store.data(for: "paired-clients") == Data("new".utf8))
        #expect(try permissions(store.url(for: "paired-clients")) == 0o600)
        // No temporary file is left behind.
        #expect(try entries(scratch.directory) == ["paired-clients"])
    }

    @Test func accountsStayInsideTheFolder() throws {
        let scratch = try Scratch()
        let store = FileSecureStore(directory: scratch.directory)
        for account in ["..", "../escape", "a/b", ".hidden", ""] {
            let url = store.url(for: account)
            #expect(url.deletingLastPathComponent().standardizedFileURL == scratch.directory.standardizedFileURL, "\(account)")
            #expect(!url.lastPathComponent.hasPrefix("."), "\(account)")
            try store.set(Data(account.utf8), for: account)
            #expect(try store.data(for: account) == Data(account.utf8))
        }
        #expect(try entries(scratch.root) == ["Remote Control"])
    }

    @Test func aDamagedFileFailsInsteadOfStartingOver() throws {
        let scratch = try Scratch()
        let store = FileSecureStore(directory: scratch.directory)
        try store.set(Data("not json".utf8), for: HostCredentials.identityAccount)
        // The Mac's identity is not replaced by a new one, which would end every pairing
        // silently: loading fails, and the file stays as it was.
        #expect(throws: (any Error).self) { try HostCredentials(store: store) }
        #expect(try store.data(for: HostCredentials.identityAccount) == Data("not json".utf8))
    }

    @Test func aMissingFileIsAFirstLaunch() throws {
        let scratch = try Scratch()
        let store = FileSecureStore(directory: scratch.directory)
        let credentials = try HostCredentials(store: store)
        #expect(try credentials.loadClients().isEmpty)
        // The identity made on first use is there for the next launch.
        #expect(try HostCredentials(store: store).hostID == credentials.hostID)
        #expect(try permissions(store.url(for: HostCredentials.identityAccount)) == 0o600)
    }

    @Test func somethingOtherThanAFileIsRefused() throws {
        let scratch = try Scratch()
        let store = FileSecureStore(directory: scratch.directory)
        try store.set(Data("x".utf8), for: "first")
        // A folder where the file should be.
        try FileManager.default.createDirectory(at: store.url(for: "folder"), withIntermediateDirectories: false)
        #expect(throws: FileSecureStoreError.self) { try store.data(for: "folder") }
        // A link is never followed, to the person's file or anywhere else.
        let elsewhere = scratch.root.appending(path: "elsewhere")
        try Data("planted".utf8).write(to: elsewhere)
        try FileManager.default.createSymbolicLink(at: store.url(for: "link"), withDestinationURL: elsewhere)
        #expect(throws: FileSecureStoreError.self) { try store.data(for: "link") }
    }

    @Test func aLinkInPlaceOfTheFolderIsRefused() throws {
        let scratch = try Scratch()
        let target = scratch.root.appending(path: "target", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: target, withIntermediateDirectories: false)
        try FileManager.default.createSymbolicLink(at: scratch.directory, withDestinationURL: target)
        #expect(throws: FileSecureStoreError.self) {
            try FileSecureStore(directory: scratch.directory).set(Data("x".utf8), for: "host-identity")
        }
        #expect(try entries(target).isEmpty)
    }
}
