/// The part of the offline notice for Swift's `NWPathMonitor` and `NWPath.status`, which an app
/// calls through Network.framework's Swift entry points rather than the C functions that
/// `OfflineNoticeLibrary` replaces. Optional: when it cannot be built, the app is told through the
/// C functions only.
///
/// `NWPathMonitor` is a final class and `NWPath` a struct of a library built for evolution, so an
/// app calls `NWPath.status`'s getter and the setter of `pathUpdateHandler` through their exported
/// symbols, which dyld can interpose. The replacements are Swift members of the same types with
/// the same shape, so they take their arguments the same way; a small C table generated from the
/// built object names both sides for dyld. `start(queue:)` and `currentPath` need no replacement:
/// the monitor's own `queue` says where to deliver, and a path read from `currentPath` reports its
/// status through the replaced getter.
///
/// The app counts as told for this part ("swift_paths") only once its own calls went through the
/// replacements. Whether they do is for the live run to show (`Tools/OfflineProbe`).
enum OfflineNoticeSwiftLibrary: NetworkRouteBinary {
    static let fileName = "libTetherOfflineNoticeSwift.dylib"
    static let compilerArguments: [String] = []
    static let sourceExtension = "swift"

    /// Builds each architecture: the Swift object, a C interpose table naming its two members by
    /// their mangled names (read with `nm`), one library of both, then one file of both
    /// architectures.
    static let buildScript: String? = #"""
        set -eu
        source="$1"; output="$2"; scratch="$3"
        status_original='_$s7Network6NWPathV6statusAC6StatusOvg'
        handler_original='_$s7Network13NWPathMonitorC17pathUpdateHandleryAA0B0VcSgvs'
        for arch in arm64 x86_64; do
            target="$arch-apple-ios15.0-simulator"
            /usr/bin/xcrun --sdk iphonesimulator swiftc -swift-version 5 -parse-as-library -O \
                -target "$target" -module-name TetherOfflineNoticeSwift -emit-object "$source" -o "$scratch/swift-$arch.o"
            symbols=$(/usr/bin/xcrun --sdk iphonesimulator nm -gU "$scratch/swift-$arch.o")
            status=$(printf '%s\n' "$symbols" | /usr/bin/awk '$3 ~ /tetherOfflineStatus.*vg$/ { print $3; exit }')
            handler=$(printf '%s\n' "$symbols" | /usr/bin/awk '$3 ~ /tetherOfflinePathUpdateHandler.*vs$/ { print $3; exit }')
            [ -n "$status" ] && [ -n "$handler" ]
            cat > "$scratch/table-$arch.c" <<TABLE
        extern void tether_status(void) __asm("$status");
        extern void network_status(void) __asm("$status_original");
        extern void tether_handler(void) __asm("$handler");
        extern void network_handler(void) __asm("$handler_original");
        __attribute__((used)) static const struct { const void *replacement; const void *original; }
            tether_interpose[] __attribute__((section("__DATA,__interpose"))) = {
            { (const void *)&tether_status, (const void *)&network_status },
            { (const void *)&tether_handler, (const void *)&network_handler },
        };
        TABLE
            /usr/bin/xcrun --sdk iphonesimulator clang -target "$target" -c "$scratch/table-$arch.c" -o "$scratch/table-$arch.o"
            /usr/bin/xcrun --sdk iphonesimulator swiftc -swift-version 5 -target "$target" -module-name TetherOfflineNoticeSwift \
                -emit-library "$scratch/swift-$arch.o" "$scratch/table-$arch.o" -o "$scratch/lib-$arch.dylib"
        done
        /usr/bin/xcrun lipo -create "$scratch/lib-arm64.dylib" "$scratch/lib-x86_64.dylib" -output "$output"
        """#

    static let source = #"""
        import Foundation
        import Network

        /// A monitor the app gave a handler, the handler, and the last path it was given.
        private final class Watched {
            weak var monitor: NWPathMonitor?
            let handler: (NWPath) -> Void
            var last: NWPath?

            init(monitor: NWPathMonitor, handler: @escaping (NWPath) -> Void) {
                self.monitor = monitor
                self.handler = handler
            }
        }

        private let lock = NSLock()

        private func locked<T>(_ body: () -> T) -> T {
            lock.lock()
            defer { lock.unlock() }
            return body()
        }
        nonisolated(unsafe) private var watched: [ObjectIdentifier: Watched] = [:]
        nonisolated(unsafe) private var offline = false
        nonisolated(unsafe) private var used = false

        extension NWPath {
            /// Replaces `status`: no connection while the app is offline.
            public var tetherOfflineStatus: NWPath.Status {
                let isOffline = locked { () -> Bool in used = true; return offline }
                return isOffline ? .unsatisfied : status
            }
        }

        extension NWPathMonitor {
            /// Replaces the setter of `pathUpdateHandler`: keeps the handler and the last path, so
            /// a change can be delivered again. The getter is the original's.
            public var tetherOfflinePathUpdateHandler: ((NWPath) -> Void)? {
                get { pathUpdateHandler }
                set {
                    let id = ObjectIdentifier(self)
                    guard let newValue else {
                        locked { used = true; watched[id] = nil }
                        pathUpdateHandler = nil
                        return
                    }
                    let entry = Watched(monitor: self, handler: newValue)
                    locked {
                        used = true
                        watched = watched.filter { $0.value.monitor != nil }
                        if watched.count < 64 { watched[id] = entry }
                    }
                    pathUpdateHandler = { [weak entry] path in
                        locked { entry?.last = path }
                        newValue(path)
                    }
                }
            }
        }

        /// Whether the app's own calls went through the replacements.
        @_cdecl("tether_offline_swift_paths_used")
        public func tetherOfflineSwiftPathsUsed() -> Bool {
            locked { used }
        }

        /// Takes the app's monitors offline or online: each gets its last path again on its queue,
        /// which now reports the new status.
        @_cdecl("tether_offline_swift_paths_tell")
        public func tetherOfflineSwiftPathsTell(_ isOffline: Bool) {
            let deliveries = locked { () -> [(DispatchQueue, (NWPath) -> Void, NWPath)] in
                offline = isOffline
                return watched.values.compactMap { entry in
                    guard let monitor = entry.monitor, let queue = monitor.queue, let last = entry.last else { return nil }
                    return (queue, entry.handler, last)
                }
            }
            for (queue, handler, path) in deliveries {
                queue.async { handler(path) }
            }
        }
        """#
}
