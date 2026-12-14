enum NetworkRouteHelper: NetworkRouteBinary {
    static let fileName = "TetherNetworkProxy"
    static let compilerArguments = [
        "--sdk", "iphonesimulator", "clang", "-fobjc-arc", "-Os",
        "-arch", "arm64", "-arch", "x86_64", "-mios-simulator-version-min=15.0",
        "-framework", "Foundation", "-framework", "CoreFoundation", "-framework", "CFNetwork", "-framework", "SystemConfiguration",
    ]

    static let source = #"""
        #import <Foundation/Foundation.h>
        #import <CFNetwork/CFNetwork.h>
        #import <SystemConfiguration/SystemConfiguration.h>
        #import <dlfcn.h>

        static SCDynamicStoreRef store;
        static CFPropertyListRef (*copyValue)(SCDynamicStoreRef, CFStringRef);
        static Boolean (*setValue)(SCDynamicStoreRef, CFStringRef, CFPropertyListRef);
        static Boolean (*removeValue)(SCDynamicStoreRef, CFStringRef);
        static CFStringRef const proxiesKey = CFSTR("State:/Network/Global/Proxies");
        static CFStringRef const backupKey = CFSTR("State:/Network/Global/TetherSavedProxies");

        static NSDictionary *readDictionary(CFStringRef key) {
            id value = CFBridgingRelease(copyValue(store, key));
            if (!value && SCError() == kSCStatusNoKey) return nil;
            if (![value isKindOfClass:NSDictionary.class]) {
                fprintf(stderr, "Could not read simulator proxy settings\n");
                exit(1);
            }
            return value;
        }

        static BOOL restore(NSDictionary *backup) {
            NSDictionary *original = backup[@"Proxies"];
            if (original) {
                if (!setValue(store, proxiesKey, (__bridge CFDictionaryRef)original)) return NO;
            } else if (!removeValue(store, proxiesKey) && SCError() != kSCStatusNoKey) {
                return NO;
            }
            return removeValue(store, backupKey);
        }

        static BOOL update(NSString *host, int port) {
            NSDictionary *backup = readDictionary(backupKey);
            if (!host && backup) return restore(backup);

            NSDictionary *current = readDictionary(proxiesKey);
            NSMutableDictionary *settings = current ? current.mutableCopy : [NSMutableDictionary dictionary];
            if (!host) {
                if (![current[@"HTTPEnable"] boolValue] && ![current[@"HTTPSEnable"] boolValue]) return YES;
                settings[@"HTTPEnable"] = @0;
                settings[@"HTTPSEnable"] = @0;
                [settings removeObjectsForKeys:@[@"HTTPProxy", @"HTTPPort", @"HTTPSProxy", @"HTTPSPort"]];
                return setValue(store, proxiesKey, (__bridge CFDictionaryRef)settings);
            }

            BOOL firstSet = !backup;
            if (firstSet) {
                backup = current ? @{@"Proxies": current} : @{};
                if (!setValue(store, backupKey, (__bridge CFDictionaryRef)backup)) return NO;
            }
            [settings addEntriesFromDictionary:@{
                @"HTTPEnable": @1, @"HTTPProxy": host, @"HTTPPort": @(port),
                @"HTTPSEnable": @1, @"HTTPSProxy": host, @"HTTPSPort": @(port),
                @"ProxyAutoConfigEnable": @0, @"ProxyAutoDiscoveryEnable": @0,
            }];
            if (!setValue(store, proxiesKey, (__bridge CFDictionaryRef)settings)) {
                if (firstSet) removeValue(store, backupKey);
                return NO;
            }
            NSDictionary *active = CFBridgingRelease(CFNetworkCopySystemProxySettings());
            if ([active[@"HTTPEnable"] boolValue] && [active[@"HTTPProxy"] isEqual:host] && [active[@"HTTPPort"] intValue] == port &&
                [active[@"HTTPSEnable"] boolValue] && [active[@"HTTPSProxy"] isEqual:host] && [active[@"HTTPSPort"] intValue] == port &&
                ![active[@"ProxyAutoConfigEnable"] boolValue] && ![active[@"ProxyAutoDiscoveryEnable"] boolValue]) return YES;
            fprintf(stderr, "CFNetwork did not adopt the simulator proxy\n");
            restore(backup);
            return NO;
        }

        int main(int argc, const char **argv) {
            @autoreleasepool {
                if (!getenv("SIMULATOR_UDID")) return 1;
                SCDynamicStoreRef (*createStore)(CFAllocatorRef, CFStringRef, SCDynamicStoreCallBack, SCDynamicStoreContext *) =
                    dlsym(RTLD_DEFAULT, "SCDynamicStoreCreate");
                copyValue = dlsym(RTLD_DEFAULT, "SCDynamicStoreCopyValue");
                setValue = dlsym(RTLD_DEFAULT, "SCDynamicStoreSetValue");
                removeValue = dlsym(RTLD_DEFAULT, "SCDynamicStoreRemoveValue");
                if (!createStore || !copyValue || !setValue || !removeValue) return 1;
                store = createStore(NULL, CFSTR("TetherNetworkProxy"), NULL, NULL);
                if (!store) return 1;
                BOOL success = NO;
                if (argc == 2 && !strcmp(argv[1], "clear")) {
                    success = update(nil, 0);
                } else if (argc == 4 && !strcmp(argv[1], "set")) {
                    NSString *host = [NSString stringWithUTF8String:argv[2]];
                    int port = atoi(argv[3]);
                    if (host.length && port > 0 && port <= 65535) success = update(host, port);
                }
                if (!success) fprintf(stderr, "Could not change simulator proxy settings: %s\n", SCErrorString(SCError()));
                CFRelease(store);
                return success ? 0 : 1;
            }
        }
        """#
}
