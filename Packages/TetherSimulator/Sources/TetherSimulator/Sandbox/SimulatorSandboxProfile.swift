import Foundation
import TetherSimulatorBridge

/// The folders of the Mac one sandboxed simulator uses. Every path is a real one, without
/// symbolic links, because the kernel compares real paths.
struct SimulatorSandboxFolders: Equatable, Sendable {
    /// The device's `data` folder.
    var device: String
    var runtime: String
    /// The device's own folder below /private/var/tmp, where launchd keeps its state.
    var scratch: String
    var logs: String
    /// Where the view probe of an app on this device makes its socket.
    var sockets: String
    /// What Tether puts on the device, such as an app to install. The device only reads it.
    var staging: String
    /// Tether's own programs and libraries that run on the device: files, or folders of them.
    var tools: [String]
}

/// The rules for one sandboxed simulator, in the language of the kernel's sandbox.
///
/// Apple documents neither the language nor its compiler. Everything the profile does not name is
/// refused, so what a new runtime needs in addition shows as a boot that fails, not as a hole.
enum SimulatorSandboxProfile {
    enum PathError: Error, Equatable {
        /// Relative, or with a character no path of a simulator has.
        case unusable
    }

    /// The profile's text for one device.
    /// - Parameter ports: The ports of this Mac's loopback address that programs on the device
    ///   may connect to.
    /// - Parameter proxyPort: Where Tether's capture proxy listens while the device is captured.
    static func text(for folders: SimulatorSandboxFolders, ports: [ClosedRange<UInt16>], proxyPort: UInt16? = nil) throws -> String {
        var lines = ["(version 1)"]
        for (name, path) in [
            ("DEVICE", folders.device), ("RUNTIME", folders.runtime), ("SCRATCH", folders.scratch), ("LOGS", folders.logs),
            ("SOCKETS", folders.sockets), ("STAGING", folders.staging),
        ] {
            lines.append("(define \(name) \(try quoted(path)))")
        }
        lines.append(rules)
        for tool in folders.tools {
            let path = try quoted(tool)
            lines.append("(allow process-exec* file-map-executable file-read* (subpath \(path)))")
            lines.append("(allow file-read-metadata file-test-existence (path-ancestors \(path)))")
        }
        // The rule takes one port, not a range.
        for port in Set(ports.joined()).union(proxyPort.map { [$0] } ?? []).sorted() {
            lines.append("(allow network-outbound (remote ip \"localhost:\(port)\"))")
        }
        return lines.joined(separator: "\n") + "\n"
    }

    static func compiled(_ text: String) throws -> Data {
        var error: NSError?
        guard let profile = TSBCompileSandboxProfile(text, &error) else { throw error ?? CocoaError(.featureUnsupported) }
        return profile
    }

    /// `path` as a string of the profile language. A quote and a backslash are escaped. Control
    /// characters are refused rather than escaped: a path that has one is not worth trusting.
    static func quoted(_ path: String) throws -> String {
        guard path.hasPrefix("/"), path != "/", !path.unicodeScalars.contains(where: { $0.value < 0x20 || $0.value == 0x7F }) else {
            throw PathError.unusable
        }
        return "\"" + path.replacing("\\", with: "\\\\").replacing("\"", with: "\\\"") + "\""
    }

    static let rules = #"""
        ; What a simulator and everything it starts may do on the Mac. Everything not named is refused.
        ; The lines before this one name the folders of the device.

        (deny default)
        (import "dyld-support.sb")

        ; Programs: only the runtime's own, the ones CoreSimulator adds to every device, and what is
        ; installed on the device.
        (allow process-fork)
        (allow process-exec* (subpath RUNTIME) (subpath DEVICE)
            (subpath "/Library/Developer/PrivateFrameworks/CoreSimulator.framework/Versions/A/Resources/Platforms"))
        (allow file-map-executable file-read*
            (subpath RUNTIME) (subpath DEVICE)
            (subpath "/usr/lib") (subpath "/System/Library")
            (subpath "/System/Volumes/Preboot/Cryptexes")
            (subpath "/private/preboot/Cryptexes")
            (subpath "/Library/Developer/CoreSimulator")
            (subpath "/Library/Developer/PrivateFrameworks"))

        ; Files: the device's folders to write, and what every program of macOS reads.
        (allow file-read* file-write* file-ioctl (subpath DEVICE) (subpath SCRATCH) (subpath LOGS))
        (allow file-link file-clone file-issue-extension (subpath DEVICE) (subpath SCRATCH))
        ; The view probe's socket. Tether makes the folder and the device fills it.
        (allow file-read* file-write* (subpath SOCKETS))
        (allow network* (subpath SOCKETS))
        ; What Tether puts there to install: to read only.
        (allow file-read* (subpath STAGING))
        ; The folders themselves stay what they are. A program that put a symbolic link in the place of one
        ; would choose what the next start of the device may use.
        (deny file-write-unlink (literal DEVICE) (literal SCRATCH) (literal LOGS) (literal SOCKETS))
        (allow file-read* file-test-existence
            (literal "/")
            (subpath "/usr/share") (subpath "/private/var/db/timezone")
            (literal "/private/etc/passwd") (literal "/private/etc/group") (literal "/private/etc/hosts")
            (literal "/private/etc/services") (literal "/private/etc/protocols") (literal "/private/etc/localtime")
            (literal "/private/etc/resolv.conf") (literal "/private/var/run/resolv.conf")
            (literal "/dev/random") (literal "/dev/urandom") (literal "/dev/autofs_nowait"))
        (allow file-read* file-write-data file-ioctl
            (literal "/dev/null") (literal "/dev/zero") (literal "/dev/dtracehelper") (literal "/dev/console"))
        (allow file-read-data file-write-data (subpath "/dev/fd"))
        ; Names of the folders above, without what is in them.
        (allow file-read-metadata file-test-existence
            (path-ancestors DEVICE) (path-ancestors RUNTIME) (path-ancestors SCRATCH) (path-ancestors LOGS)
            (path-ancestors SOCKETS) (path-ancestors STAGING)
            (literal "/etc") (literal "/tmp") (literal "/var") (literal "/private/tmp")
            ; The device's installer asks which volume an app is on.
            (literal "/System/Volumes") (literal "/System/Volumes/Data"))

        ; Network: anything but this Mac, over IPv4. The rule language knows this Mac only as "localhost",
        ; and an IPv6 or multipath socket has ways to write that address the rule does not recognize, such
        ; as ::ffff:0.0.0.0. So no other kind of socket connects anywhere but to the ports opened below.
        ; The device's own services talk to each other over sockets in its folder.
        (allow system-socket)
        (allow network-outbound (require-all (socket-domain AF_INET) (remote ip)))
        (deny network-outbound (remote ip "localhost:*"))
        (allow network-inbound (local ip))
        (allow network-bind (local ip))
        (allow network* (subpath DEVICE) (subpath SCRATCH))
        (allow network-outbound (literal "/private/var/run/mDNSResponder") (literal "/private/var/run/syslog"))

        ; The kernel and the graphics card.
        (allow sysctl-read)
        (allow sysctl-write (sysctl-name "kern.grade_cputype" "kern.wq_limit_cooperative_threads"))
        (allow mach-bootstrap)
        (allow iokit-open* (iokit-user-client-class "IOSurfaceRootUserClient" "RootDomainUserClient"))
        (allow signal process-info* mach-priv-task-port mach-task-name (target same-sandbox))
        ; Shared memory by any name: the device does not start with Apple's names alone. An app can open
        ; shared memory of another program when it knows the name; it cannot list names.
        (allow ipc-posix-shm*)
        (allow ipc-posix-sem* (ipc-posix-name-prefix "apple.") (ipc-posix-name-prefix "com.apple.")
            (ipc-posix-name-prefix "/com.apple.") (ipc-posix-name-prefix "/apple."))
        (allow mach-register)
        ; The device's own runningboardd, without which no app installs. It names the processes it watches
        ; by task name ports, which tell who a process is and give no control over it.
        (allow mach-lookup (global-name "com.apple.runningboard"))
        (allow mach-task-name)
        (allow user-preference-read (preference-domain "kCFPreferencesAnyApplication"))

        ; No list of the Mac's processes. This does not stop an app that guesses the number of a process of
        ; the same user from reading its arguments and environment (kern.procargs2): macOS does not ask the
        ; sandbox about that, and no rule here changes it. Only another macOS account does.
        (deny process-info-listpids)
        (deny sysctl-read (sysctl-name-prefix "kern.proc"))
        """#
}
