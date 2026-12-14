/// The library Tether injects into a simulator's apps to send their URL loading through a proxy.
///
/// Only used when the simulator cannot set its own proxy with `NetworkRouteHelper`. This fallback
/// points NSURLSession at the proxy in each newly launched app.
///
/// Limits:
/// - Only apps launched while the route is on carry the library; apps already running when it is
///   set are not routed until they are relaunched.
/// - A routed app follows the proxy for as long as it runs: the proxy is used while it accepts
///   connections and the app connects directly while it does not, so stopping the proxy never
///   leaves an app without a network. A new connection follows the proxy at once, but an open
///   one is kept: an HTTPS connection opened directly while the proxy was down is reused (in a
///   test for about three minutes) before the next one goes through the proxy.
/// - A proxy that refuses a connection (an error answer to CONNECT) sends that request directly.
/// - WKWebView and Safari are not routed: WebKit's networking process does not load the library.
/// - Background URLSession configurations run in another process and are left alone.
/// - Sockets opened without NSURLSession (raw sockets, some third-party stacks) are not routed.
enum NetworkRouteLibrary: NetworkRouteBinary {
    static let fileName = "libTetherNetworkRoute.dylib"

    /// Both simulator slices, so the library loads into any simulator process; a low minimum so
    /// old runtimes load it too.
    static let compilerArguments = [
        "--sdk", "iphonesimulator", "clang", "-dynamiclib", "-fobjc-arc", "-Os",
        "-arch", "arm64", "-arch", "x86_64", "-mios-simulator-version-min=15.0",
        "-framework", "Foundation",
    ]

    /// Objective-C, because it runs inside any app and must not depend on a Swift runtime.
    ///
    /// Environment, set by `launchctl setenv` for the whole simulator: TETHER_PROXY_HOST and
    /// TETHER_PROXY_PORT. The library acts only in apps and app extensions (never in the
    /// simulator's daemons).
    ///
    /// The proxy is given as an auto-configuration script, `PROXY host:port; DIRECT`, not as a
    /// fixed proxy: CFNetwork asks it for every new connection, uses the proxy while it accepts
    /// connections and connects directly when it does not. An app launched while capture was on
    /// therefore keeps its network after the proxy stops, and is captured again when a proxy
    /// listens on the same port (checked on iOS 26.3 and 18.6: a stopped proxy adds no
    /// measurable delay per request). A fixed proxy would leave such an app without a network
    /// until it is relaunched.
    ///
    /// `+[NSURLSession sharedSession]` ignores any configuration, so it is replaced by one session
    /// made from the proxied default configuration. WebKit and background sessions are not reached.
    static let source = #"""
        #import <Foundation/Foundation.h>
        #import <objc/runtime.h>
        #import <stdlib.h>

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

                // The host goes into JavaScript: only characters of a host name or an address.
                for (const char *c = host; *c != '\0'; c++) {
                    BOOL allowed = (*c >= '0' && *c <= '9') || (*c >= 'a' && *c <= 'z') || (*c >= 'A' && *c <= 'Z')
                        || *c == '.' || *c == '-' || *c == '_' || *c == ':' || *c == '[' || *c == ']';
                    if (!allowed) return;
                }
                NSString *hostString = [NSString stringWithUTF8String:host];
                if (hostString == nil) return;
                NSString *script = [NSString stringWithFormat:
                    @"function FindProxyForURL(url, host) { return \"PROXY %@:%d; DIRECT\"; }", hostString, portNumber];
                TetherProxyDictionary = @{
                    @"ProxyAutoConfigEnable": @1,
                    @"ProxyAutoConfigJavaScript": script,
                };

                TetherSwizzle(NSURLSessionConfiguration.class, @selector(defaultSessionConfiguration), @selector(tether_defaultSessionConfiguration));
                TetherSwizzle(NSURLSessionConfiguration.class, @selector(ephemeralSessionConfiguration), @selector(tether_ephemeralSessionConfiguration));
                TetherSwizzle(NSURLSession.class, @selector(sessionWithConfiguration:), @selector(tether_sessionWithConfiguration:));
                TetherSwizzle(NSURLSession.class, @selector(sessionWithConfiguration:delegate:delegateQueue:), @selector(tether_sessionWithConfiguration:delegate:delegateQueue:));
                TetherSwizzle(NSURLSession.class, @selector(sharedSession), @selector(tether_sharedSession));
                NSLog(@"[Tether] sending URL loading through the proxy at %@:%d (direct while it is down)", hostString, portNumber);
            }
        }
        """#
}
