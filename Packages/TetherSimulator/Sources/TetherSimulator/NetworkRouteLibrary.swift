import CryptoKit
import Foundation
import TetherCore

/// The library Tether injects into a simulator's apps to send their URL loading through a proxy.
///
/// A simulator shares the Mac's network and has no proxy setting of its own, so the route is set
/// per process: the library is loaded into every app launched in the simulator (see
/// `SimulatorSession.setNetworkRoute`) and points NSURLSession at the proxy. Source, builder and
/// the limits of the approach are here; the launchd side is in `SimulatorNetworkRouting.swift`.
///
/// Limits:
/// - Apps already running keep the route they started with until they are relaunched.
/// - WKWebView and Safari are not routed: WebKit's networking process does not load the library.
/// - Background URLSession configurations run in another process and are left alone.
/// - Sockets opened without NSURLSession (raw sockets, some third-party stacks) are not routed.
enum NetworkRouteLibrary {
    static let fileName = "libTetherNetworkRoute.dylib"

    /// Where built libraries live: `~/Library/Application Support/dev.tether.Tether/NetworkRouting`.
    /// Not in Caches: if the file vanished while a simulator still pointed at it, apps launched
    /// there could fail to start.
    static var defaultDirectory: URL {
        let support = (try? FileManager.default.url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: false))
            ?? FileManager.default.homeDirectoryForCurrentUser.appending(path: "Library/Application Support")
        return support.appending(path: "dev.tether.Tether/NetworkRouting", directoryHint: .isDirectory)
    }

    /// Both simulator slices, so the library loads into any simulator process; a low minimum so
    /// old runtimes load it too.
    static let compilerArguments = [
        "--sdk", "iphonesimulator", "clang", "-dynamiclib", "-fobjc-arc", "-Os",
        "-arch", "arm64", "-arch", "x86_64", "-mios-simulator-version-min=15.0",
        "-framework", "Foundation",
    ]

    /// The folder name of one version of the library: a hash of what goes into it, so changing the
    /// source builds a new file and never replaces one a simulator may be loading.
    static func versionName(source: String = Self.source) -> String {
        let digest = SHA256.hash(data: Data((source + compilerArguments.joined(separator: " ")).utf8))
        return digest.prefix(8).map { String(format: "%02x", $0) }.joined()
    }

    /// Where the library for `source` lives in `directory`, built or not.
    static func libraryURL(in directory: URL, source: String = Self.source) -> URL {
        directory.appending(path: versionName(source: source), directoryHint: .isDirectory).appending(path: fileName)
    }

    /// The library's path, building it first when it is not there. Safe to call from several
    /// tasks and processes: each builds in a folder of its own and moves the result into place.
    static func ensureBuilt(in directory: URL = defaultDirectory, developerDirectory: URL? = nil, source: String = Self.source) async throws -> URL {
        let destination = libraryURL(in: directory, source: source)
        if isUsable(destination) { return destination }

        let fileManager = FileManager.default
        let versionDirectory = destination.deletingLastPathComponent()
        let scratch = versionDirectory.appending(path: ".build-\(UUID().uuidString)", directoryHint: .isDirectory)
        do {
            try fileManager.createDirectory(at: scratch, withIntermediateDirectories: true)
        } catch {
            throw DeviceError.operationFailed("Could not create \(scratch.path) to build the network routing library: \(error.localizedDescription)")
        }
        defer { try? fileManager.removeItem(at: scratch) }

        let sourceURL = scratch.appending(path: "TetherNetworkRoute.m")
        let output = scratch.appending(path: fileName)
        do {
            try Data(source.utf8).write(to: sourceURL)
        } catch {
            throw DeviceError.operationFailed("Could not write the network routing library source: \(error.localizedDescription)")
        }
        let environment = developerDirectory.map { ["DEVELOPER_DIR": $0.path] }

        let compile = try await Subprocess.run(
            URL(filePath: "/usr/bin/xcrun"),
            arguments: compilerArguments + [sourceURL.path, "-o", output.path],
            environment: environment,
            timeout: .seconds(120)
        )
        guard compile.succeeded else {
            throw DeviceError.operationFailed("Could not build the network routing library. Check that Xcode and its iOS Simulator SDK are installed. \(compile.failureMessage)")
        }
        let sign = try await Subprocess.run(URL(filePath: "/usr/bin/codesign"), arguments: ["--force", "--sign", "-", output.path], timeout: .seconds(30))
        guard sign.succeeded else {
            throw DeviceError.operationFailed("Could not sign the network routing library: \(sign.failureMessage)")
        }

        do {
            try fileManager.moveItem(at: output, to: destination)
        } catch {
            // Another build finished first: its file is as good as ours.
            if isUsable(destination) { return destination }
            throw DeviceError.operationFailed("Could not save the network routing library to \(destination.path): \(error.localizedDescription)")
        }
        return destination
    }

    private static func isUsable(_ url: URL) -> Bool {
        let size = (try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? Int) ?? 0
        return size > 0
    }

    /// Objective-C, because it runs inside any app and must not depend on a Swift runtime.
    ///
    /// Environment, set by `launchctl setenv` for the whole simulator: TETHER_PROXY_HOST and
    /// TETHER_PROXY_PORT. The library acts only in apps and app extensions (never in the
    /// simulator's daemons), and only when the proxy accepts a connection right now, so a stale
    /// setting never breaks an app's networking.
    ///
    /// `+[NSURLSession sharedSession]` ignores any configuration, so it is replaced by one session
    /// made from the proxied default configuration. WebKit and background sessions are not reached.
    static let source = #"""
        #import <Foundation/Foundation.h>
        #import <objc/runtime.h>
        #import <errno.h>
        #import <fcntl.h>
        #import <netdb.h>
        #import <poll.h>
        #import <stdlib.h>
        #import <string.h>
        #import <sys/socket.h>
        #import <unistd.h>

        static NSDictionary *TetherProxyDictionary = nil;

        static void TetherApply(NSURLSessionConfiguration *configuration) {
            if (TetherProxyDictionary == nil || configuration == nil) return;
            // An app that sets its own proxy keeps it.
            if (configuration.connectionProxyDictionary.count == 0) {
                configuration.connectionProxyDictionary = TetherProxyDictionary;
            }
        }

        static void TetherSwizzle(Class cls, SEL original, SEL replacement) {
            if (cls == Nil) return;
            Method a = class_getClassMethod(cls, original);
            Method b = class_getClassMethod(cls, replacement);
            if (a != NULL && b != NULL) method_exchangeImplementations(a, b);
        }

        // True when something accepts a TCP connection at host:port within the timeout.
        static BOOL TetherProxyAccepts(const char *host, const char *port, int timeoutMilliseconds) {
            struct addrinfo hints;
            memset(&hints, 0, sizeof(hints));
            hints.ai_family = AF_UNSPEC;
            hints.ai_socktype = SOCK_STREAM;
            struct addrinfo *results = NULL;
            if (getaddrinfo(host, port, &hints, &results) != 0 || results == NULL) return NO;
            BOOL accepted = NO;
            int descriptor = socket(results->ai_family, results->ai_socktype, results->ai_protocol);
            if (descriptor >= 0) {
                int flags = fcntl(descriptor, F_GETFL, 0);
                fcntl(descriptor, F_SETFL, flags | O_NONBLOCK);
                int result = connect(descriptor, results->ai_addr, results->ai_addrlen);
                if (result == 0) {
                    accepted = YES;
                } else if (errno == EINPROGRESS) {
                    struct pollfd wait = { .fd = descriptor, .events = POLLOUT, .revents = 0 };
                    if (poll(&wait, 1, timeoutMilliseconds) == 1) {
                        int error = 0;
                        socklen_t length = sizeof(error);
                        if (getsockopt(descriptor, SOL_SOCKET, SO_ERROR, &error, &length) == 0 && error == 0) accepted = YES;
                    }
                }
                close(descriptor);
            }
            freeaddrinfo(results);
            return accepted;
        }

        @implementation NSURLSessionConfiguration (TetherNetworkRoute)
        + (NSURLSessionConfiguration *)tether_defaultSessionConfiguration {
            NSURLSessionConfiguration *configuration = [self tether_defaultSessionConfiguration];
            TetherApply(configuration);
            return configuration;
        }
        + (NSURLSessionConfiguration *)tether_ephemeralSessionConfiguration {
            NSURLSessionConfiguration *configuration = [self tether_ephemeralSessionConfiguration];
            TetherApply(configuration);
            return configuration;
        }
        @end

        @implementation NSURLSession (TetherNetworkRoute)
        + (NSURLSession *)tether_sessionWithConfiguration:(NSURLSessionConfiguration *)configuration {
            TetherApply(configuration);
            return [self tether_sessionWithConfiguration:configuration];
        }
        + (NSURLSession *)tether_sessionWithConfiguration:(NSURLSessionConfiguration *)configuration delegate:(id)delegate delegateQueue:(NSOperationQueue *)queue {
            TetherApply(configuration);
            return [self tether_sessionWithConfiguration:configuration delegate:delegate delegateQueue:queue];
        }
        + (NSURLSession *)tether_sharedSession {
            static NSURLSession *shared = nil;
            static dispatch_once_t once;
            dispatch_once(&once, ^{
                shared = [NSURLSession sessionWithConfiguration:[NSURLSessionConfiguration defaultSessionConfiguration]];
            });
            return shared ?: [self tether_sharedSession];
        }
        @end

        __attribute__((constructor)) static void TetherNetworkRouteInit(void) {
            @autoreleasepool {
                // Apps and app extensions only: the simulator's own daemons stay untouched.
                NSString *bundlePath = NSBundle.mainBundle.bundlePath;
                if (![bundlePath hasSuffix:@".app"] && ![bundlePath hasSuffix:@".appex"]) return;

                const char *host = getenv("TETHER_PROXY_HOST");
                const char *port = getenv("TETHER_PROXY_PORT");
                if (host == NULL || port == NULL || host[0] == '\0') return;
                int portNumber = atoi(port);
                if (portNumber < 1 || portNumber > 65535) return;
                if (!TetherProxyAccepts(host, port, 150)) return;

                NSString *hostString = [NSString stringWithUTF8String:host];
                if (hostString == nil) return;
                NSNumber *portValue = @(portNumber);
                TetherProxyDictionary = @{
                    @"HTTPEnable": @1, @"HTTPProxy": hostString, @"HTTPPort": portValue,
                    @"HTTPSEnable": @1, @"HTTPSProxy": hostString, @"HTTPSPort": portValue,
                };

                TetherSwizzle(NSURLSessionConfiguration.class, @selector(defaultSessionConfiguration), @selector(tether_defaultSessionConfiguration));
                TetherSwizzle(NSURLSessionConfiguration.class, @selector(ephemeralSessionConfiguration), @selector(tether_ephemeralSessionConfiguration));
                TetherSwizzle(NSURLSession.class, @selector(sessionWithConfiguration:), @selector(tether_sessionWithConfiguration:));
                TetherSwizzle(NSURLSession.class, @selector(sessionWithConfiguration:delegate:delegateQueue:), @selector(tether_sessionWithConfiguration:delegate:delegateQueue:));
                TetherSwizzle(NSURLSession.class, @selector(sharedSession), @selector(tether_sharedSession));
                NSLog(@"[Tether] sending URL loading through the proxy at %@:%d", hostString, portNumber);
            }
        }
        """#
}
