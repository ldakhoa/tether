/// The second image the offline notice loads to check itself (`OfflineNoticeLibrary`): one
/// harmless call per group of replaced functions, made through this image's own imports, which
/// dyld binds to the notice's replacements when its interposing applies in the process. The
/// notice counts whether its replacement ran. Nothing here touches the network: `connect` gets
/// an invalid descriptor, reachability asks about loopback, and the path monitor is never started.
enum OfflineNoticeCheck: NetworkRouteBinary {
    static let fileName = "libTetherOfflineCheck.dylib"

    static let compilerArguments = [
        "--sdk", "iphonesimulator", "clang", "-dynamiclib", "-fobjc-arc", "-Os",
        "-arch", "arm64", "-arch", "x86_64", "-mios-simulator-version-min=15.0",
        "-framework", "Foundation", "-framework", "SystemConfiguration", "-framework", "Network",
    ]

    static let source = #"""
        #import <Foundation/Foundation.h>
        #import <SystemConfiguration/SystemConfiguration.h>
        #import <Network/Network.h>
        #include <arpa/inet.h>
        #include <netinet/in.h>
        #include <sys/socket.h>

        __attribute__((visibility("default")))
        void tether_offline_check_sockets(void) {
            (void)connect(-1, NULL, 0);
        }

        __attribute__((visibility("default")))
        void tether_offline_check_reachability(void) {
            struct sockaddr_in loopback;
            memset(&loopback, 0, sizeof(loopback));
            loopback.sin_len = sizeof(loopback);
            loopback.sin_family = AF_INET;
            loopback.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
            SCNetworkReachabilityRef target = SCNetworkReachabilityCreateWithAddress(NULL, (const struct sockaddr *)&loopback);
            if (target == NULL) return;
            SCNetworkReachabilityFlags flags = 0;
            SCNetworkReachabilityGetFlags(target, &flags);
            CFRelease(target);
        }

        __attribute__((visibility("default")))
        void tether_offline_check_paths(void) {
            nw_path_monitor_t monitor = nw_path_monitor_create();
            nw_path_monitor_set_update_handler(monitor, ^(nw_path_t path) { (void)path; });
            nw_path_monitor_cancel(monitor);
        }
        """#
}
