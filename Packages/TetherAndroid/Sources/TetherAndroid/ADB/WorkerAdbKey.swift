import Foundation
import Security
import TetherCore

/// The adb key of one worker's emulator.
///
/// Whoever holds such an emulator may become root in it, and could put an adb daemon of their own
/// in the place of the real one. That daemon chooses what the other side signs: with this Mac's
/// key it could pass on the question of another device that trusts the key, and get in there. So
/// the emulator has a key that no other device knows, for as long as it runs.
enum WorkerAdbKey {
    /// The folder the emulator named `emulator` has for its own files, only for this account.
    static func folder(emulator: String) -> URL {
        FileManager.default.temporaryDirectory.appending(
            path: "tether-fleet-" + emulator.suffix(8), directoryHint: .isDirectory)
    }

    /// What the emulator uses in place of `~/.android`.
    static func home(emulator: String) -> URL {
        folder(emulator: emulator).appending(path: "android", directoryHint: .isDirectory)
    }

    static func file(emulator: String) -> URL { home(emulator: emulator).appending(path: "adbkey") }

    /// Puts the key in place before the emulator starts, which would otherwise take this Mac's.
    ///
    /// A Play Store image gives nobody root, so its daemon is the real one, and it lets in only
    /// who has the key. There the emulator keeps `shared`, this Mac's key, when there is one: the
    /// adb server of a native suite on this Mac signs in with it.
    static func prepare(emulator: String, imageTag: String?, shared: URL = AdbKey.defaultURL()) throws {
        let files = FileManager.default
        try files.createDirectory(
            at: home(emulator: emulator), withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let file = file(emulator: emulator)
        try? files.removeItem(at: file)
        if imageTag?.contains("playstore") == true, files.isReadableFile(atPath: shared.path(percentEncoded: false)) {
            try files.createSymbolicLink(at: file, withDestinationURL: shared)
            return
        }
        guard files.createFile(
            atPath: file.path(percentEncoded: false), contents: Data(try newKey().utf8),
            attributes: [.posixPermissions: 0o600])
        else { throw DeviceError.operationFailed("The adb key of the Fleet emulator could not be saved.") }
    }

    /// A new RSA key as adb and the emulator read it. It is in no keychain.
    static func newKey() throws -> String {
        let attributes: [CFString: Any] = [
            kSecAttrKeyType: kSecAttrKeyTypeRSA, kSecAttrKeySizeInBits: 2048,
            kSecPrivateKeyAttrs: [kSecAttrIsPermanent: false],
        ]
        var error: Unmanaged<CFError>?
        guard let key = SecKeyCreateRandomKey(attributes as CFDictionary, &error),
              let der = SecKeyCopyExternalRepresentation(key, &error) as Data? else {
            let reason = error?.takeRetainedValue().localizedDescription ?? "unknown error"
            throw DeviceError.operationFailed("No adb key could be made for the Fleet emulator: \(reason)")
        }
        let body = der.base64EncodedString(options: [.lineLength64Characters, .endLineWithLineFeed])
        return "-----BEGIN RSA PRIVATE KEY-----\n\(body)\n-----END RSA PRIVATE KEY-----\n"
    }
}
