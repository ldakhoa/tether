/// The library Tether loads into the app under test on a simulator, so that the app learns that
/// it is offline when the holder of the simulator takes it offline.
///
/// Take Offline alone blocks new connections of the whole simulator in a network filter: the app
/// is not told, and connections it already has stay open. With this library the app under test,
/// and only that app, is meant to:
///
/// - read "no connection" from `SCNetworkReachabilityGetFlags` and `nw_path_get_status`, and get
///   a call of its `SCNetworkReachability` callbacks and `nw_path_monitor` update handlers when
///   the state changes, both ways ("reachability" and "paths");
/// - lose its open TCP connections and connected UDP (QUIC) sockets to other hosts at once
///   (loopback stays), and fail to open new ones with "network is down" (`ENETDOWN`) ("sockets").
///
/// It replaces public C functions with dyld's interposing table (`__DATA,__interpose`). Whether
/// dyld applied the table in this process is not assumed: before the first change the library
/// loads `OfflineNoticeCheck`, a second image that makes one harmless call per group through its
/// own imports, and counts which of its replacements ran. Only those groups are acted on and
/// acknowledged; the Mac reports the app as told only when all three are.
///
/// Swift's `NWPathMonitor` is handled by `OfflineNoticeSwiftLibrary`, when it loads; it reports
/// "swift_paths" once the app's own calls went through it. Other limits:
///
/// - Only the app's own process: a web view's networking process, extensions and other apps are
///   separate processes that never load the library (the filter covers them when it is
///   installed).
/// - Only apps launched with the library: the app is restarted to load it.
///
/// Environment: `TETHER_OFFLINE_STATE` (the state file), `TETHER_OFFLINE_BUNDLE_ID` (the only app
/// that acts on it) and `TETHER_OFFLINE_CHECK` (the checking image). The library polls the state
/// file four times a second: "offline <generation> <host>" takes the app offline while the process
/// `host` (the Tether that wrote it) runs; anything else or no file at all is online, so neither
/// removing the file nor Tether ending can leave the app offline. After each change
/// it writes `<state>.ack`, "<pid> <generation> offline|online <parts>", where `<parts>` lists the
/// groups that work, separated by commas, or is "none".
enum OfflineNoticeLibrary: NetworkRouteBinary {
    static let fileName = "libTetherOfflineNotice.dylib"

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
        #include <dlfcn.h>
        #include <errno.h>
        #include <fcntl.h>
        #include <netinet/in.h>
        #include <signal.h>
        #include <stdatomic.h>
        #include <stdio.h>
        #include <stdlib.h>
        #include <string.h>
        #include <sys/socket.h>
        #include <unistd.h>

        #define TETHER_INTERPOSE(replacement, original) \
            __attribute__((used)) static const struct { const void *r; const void *o; } \
            tether_interpose_##original __attribute__((section("__DATA,__interpose"))) = \
            { (const void *)(unsigned long)&replacement, (const void *)(unsigned long)&original };

        // Set once, before any hook acts: this process is the app under test.
        static atomic_bool TetherActive = false;
        // The groups of replacements, as the self-check and the acknowledgement name them.
        enum { TetherSockets = 0, TetherReachabilityGroup = 1, TetherPaths = 2, TetherGroups = 3 };
        static const char *TetherGroupNames[TetherGroups] = {"sockets", "reachability", "paths"};
        // How often each group's replacements ran: the self-check looks for its own call here.
        static atomic_long TetherHits[TetherGroups];
        // The groups whose replacements dyld applied, as bits; set by the self-check.
        static atomic_uint TetherWorking = 0;
        static bool TetherChecked = false;
        static atomic_bool TetherOffline = false;
        static char TetherStatePath[1024];
        static long TetherGeneration = -1;
        static dispatch_queue_t TetherQueue;

        // MARK: Which addresses count

        static bool TetherIsRemote(const struct sockaddr *address) {
            if (address == NULL) return false;
            if (address->sa_family == AF_INET) {
                const struct sockaddr_in *v4 = (const struct sockaddr_in *)address;
                uint32_t host = ntohl(v4->sin_addr.s_addr);
                return (host >> 24) != 127 && host != INADDR_ANY;
            }
            if (address->sa_family == AF_INET6) {
                const struct sockaddr_in6 *v6 = (const struct sockaddr_in6 *)address;
                if (IN6_IS_ADDR_LOOPBACK(&v6->sin6_addr) || IN6_IS_ADDR_UNSPECIFIED(&v6->sin6_addr)) return false;
                if (IN6_IS_ADDR_V4MAPPED(&v6->sin6_addr)) {
                    uint8_t first = v6->sin6_addr.s6_addr[12];
                    return first != 127 && !(first == 0 && v6->sin6_addr.s6_addr[13] == 0
                        && v6->sin6_addr.s6_addr[14] == 0 && v6->sin6_addr.s6_addr[15] == 0);
                }
                return true;
            }
            return false;
        }

        static bool TetherActs(int group) {
            return atomic_load(&TetherActive) && atomic_load(&TetherOffline) && (atomic_load(&TetherWorking) & (1u << group));
        }

        static bool TetherRefuses(const struct sockaddr *address) {
            return TetherActs(TetherSockets) && TetherIsRemote(address);
        }

        // MARK: New connections fail

        static int TetherConnect(int fd, const struct sockaddr *address, socklen_t length) {
            atomic_fetch_add(&TetherHits[TetherSockets], 1);
            if (TetherRefuses(address)) { errno = ENETDOWN; return -1; }
            return connect(fd, address, length);
        }
        TETHER_INTERPOSE(TetherConnect, connect)

        static int TetherConnectx(int fd, const sa_endpoints_t *endpoints, sae_associd_t association,
                                  unsigned int flags, const struct iovec *data, unsigned int count,
                                  size_t *sent, sae_connid_t *connection) {
            if (endpoints != NULL && TetherRefuses(endpoints->sae_dstaddr)) { errno = ENETDOWN; return -1; }
            return connectx(fd, endpoints, association, flags, data, count, sent, connection);
        }
        TETHER_INTERPOSE(TetherConnectx, connectx)

        static ssize_t TetherSendto(int fd, const void *buffer, size_t length, int flags,
                                    const struct sockaddr *address, socklen_t addressLength) {
            if (TetherRefuses(address)) { errno = ENETDOWN; return -1; }
            return sendto(fd, buffer, length, flags, address, addressLength);
        }
        TETHER_INTERPOSE(TetherSendto, sendto)

        static ssize_t TetherSendmsg(int fd, const struct msghdr *message, int flags) {
            if (message != NULL && TetherRefuses((const struct sockaddr *)message->msg_name)) { errno = ENETDOWN; return -1; }
            return sendmsg(fd, message, flags);
        }
        TETHER_INTERPOSE(TetherSendmsg, sendmsg)

        // MARK: Open connections close

        // Shuts down every TCP socket and connected UDP socket whose peer is another host.
        // Returns how many.
        static int TetherCloseRemoteSockets(void) {
            int closed = 0;
            int limit = getdtablesize();
            for (int fd = 0; fd < limit; fd++) {
                int type = 0;
                socklen_t typeLength = sizeof(type);
                if (getsockopt(fd, SOL_SOCKET, SO_TYPE, &type, &typeLength) != 0) continue;
                if (type != SOCK_STREAM && type != SOCK_DGRAM) continue;
                struct sockaddr_storage peer;
                socklen_t peerLength = sizeof(peer);
                if (getpeername(fd, (struct sockaddr *)&peer, &peerLength) != 0) continue;
                if (!TetherIsRemote((struct sockaddr *)&peer)) continue;
                if (shutdown(fd, SHUT_RDWR) == 0) closed++;
            }
            return closed;
        }

        // MARK: Reachability

        @interface TetherReachability : NSObject
        @property (nonatomic) SCNetworkReachabilityRef target;
        @property (nonatomic) SCNetworkReachabilityCallBack callout;
        @property (nonatomic) SCNetworkReachabilityContext context;
        @property (nonatomic, strong) dispatch_queue_t queue;
        @property (nonatomic) CFRunLoopRef runLoop;
        @property (nonatomic) CFStringRef mode;
        @end
        @implementation TetherReachability
        @end

        static NSMutableArray<TetherReachability *> *TetherReachabilities;
        static const NSUInteger TetherMaximumWatchers = 64;

        static TetherReachability *TetherReachabilityFor(SCNetworkReachabilityRef target) {
            for (TetherReachability *entry in TetherReachabilities) {
                if (entry.target == target) return entry;
            }
            return nil;
        }

        // The entry for `target`, made when `create` and there is room. An entry keeps the queue or
        // run loop the app gave, in either order with the callback, so a change can be delivered
        // where the app expects it.
        static TetherReachability *TetherReachabilityEntry(SCNetworkReachabilityRef target, bool create) {
            TetherReachability *entry = TetherReachabilityFor(target);
            if (entry != nil || !create || TetherReachabilities.count >= TetherMaximumWatchers) return entry;
            entry = [TetherReachability new];
            entry.target = (SCNetworkReachabilityRef)CFRetain(target);
            SCNetworkReachabilityContext empty = {0, NULL, NULL, NULL, NULL};
            entry.context = empty;
            [TetherReachabilities addObject:entry];
            return entry;
        }

        static void TetherReleaseContext(SCNetworkReachabilityContext context) {
            if (context.release != NULL && context.info != NULL) context.release(context.info);
        }

        static void TetherForget(TetherReachability *entry) {
            TetherReleaseContext(entry.context);
            if (entry.mode != NULL) CFRelease(entry.mode);
            if (entry.runLoop != NULL) CFRelease(entry.runLoop);
            CFRelease(entry.target);
            [TetherReachabilities removeObject:entry];
        }

        // Forgets an entry that has nothing left: no callback, no queue and no run loop.
        static void TetherForgetIfUnused(TetherReachability *entry) {
            if (entry != nil && entry.callout == NULL && entry.queue == nil && entry.runLoop == NULL) TetherForget(entry);
        }

        static void TetherReachabilityCallout(SCNetworkReachabilityRef target, SCNetworkReachabilityFlags flags, void *info) {
            SCNetworkReachabilityCallBack callout = NULL;
            void *appInfo = NULL;
            @synchronized (TetherReachabilities) {
                TetherReachability *entry = TetherReachabilityFor(target);
                if (entry == nil) return;
                callout = entry.callout;
                appInfo = entry.context.info;
            }
            if (TetherActs(TetherReachabilityGroup)) flags = 0;
            if (callout != NULL) callout(target, flags, appInfo);
        }

        static Boolean TetherGetFlags(SCNetworkReachabilityRef target, SCNetworkReachabilityFlags *flags) {
            atomic_fetch_add(&TetherHits[TetherReachabilityGroup], 1);
            if (TetherActs(TetherReachabilityGroup) && flags != NULL) {
                *flags = 0;
                return true;
            }
            return SCNetworkReachabilityGetFlags(target, flags);
        }
        TETHER_INTERPOSE(TetherGetFlags, SCNetworkReachabilityGetFlags)

        static Boolean TetherSetCallback(SCNetworkReachabilityRef target, SCNetworkReachabilityCallBack callout,
                                         SCNetworkReachabilityContext *context) {
            if (!atomic_load(&TetherActive) || target == NULL) return SCNetworkReachabilitySetCallback(target, callout, context);
            @synchronized (TetherReachabilities) {
                if (callout == NULL) {
                    Boolean cleared = SCNetworkReachabilitySetCallback(target, NULL, NULL);
                    TetherReachability *entry = TetherReachabilityFor(target);
                    if (cleared && entry != nil) {
                        TetherReleaseContext(entry.context);
                        SCNetworkReachabilityContext empty = {0, NULL, NULL, NULL, NULL};
                        entry.context = empty;
                        entry.callout = NULL;
                        TetherForgetIfUnused(entry);
                    }
                    return cleared;
                }
                TetherReachability *entry = TetherReachabilityEntry(target, true);
                if (entry == nil) return SCNetworkReachabilitySetCallback(target, callout, context);
                SCNetworkReachabilityContext copy = {0, NULL, NULL, NULL, NULL};
                if (context != NULL) {
                    copy = *context;
                    if (copy.retain != NULL && copy.info != NULL) copy.info = (void *)copy.retain(copy.info);
                }
                SCNetworkReachabilityContext ours = {0, NULL, NULL, NULL, NULL};
                if (!SCNetworkReachabilitySetCallback(target, TetherReachabilityCallout, &ours)) {
                    // Nothing changed for the app: keep what the entry had, and drop it if empty.
                    TetherReleaseContext(copy);
                    TetherForgetIfUnused(entry);
                    return false;
                }
                // A second callback replaces the first; the queue or run loop stays.
                TetherReleaseContext(entry.context);
                entry.callout = callout;
                entry.context = copy;
                return true;
            }
        }
        TETHER_INTERPOSE(TetherSetCallback, SCNetworkReachabilitySetCallback)

        static Boolean TetherSetDispatchQueue(SCNetworkReachabilityRef target, dispatch_queue_t queue) {
            if (!atomic_load(&TetherActive) || target == NULL) return SCNetworkReachabilitySetDispatchQueue(target, queue);
            @synchronized (TetherReachabilities) {
                Boolean set = SCNetworkReachabilitySetDispatchQueue(target, queue);
                if (set) {
                    TetherReachability *entry = TetherReachabilityEntry(target, queue != nil);
                    entry.queue = queue;
                    TetherForgetIfUnused(entry);
                }
                return set;
            }
        }
        TETHER_INTERPOSE(TetherSetDispatchQueue, SCNetworkReachabilitySetDispatchQueue)

        static Boolean TetherSchedule(SCNetworkReachabilityRef target, CFRunLoopRef runLoop, CFStringRef mode) {
            if (!atomic_load(&TetherActive) || target == NULL) return SCNetworkReachabilityScheduleWithRunLoop(target, runLoop, mode);
            @synchronized (TetherReachabilities) {
                Boolean scheduled = SCNetworkReachabilityScheduleWithRunLoop(target, runLoop, mode);
                TetherReachability *entry = scheduled ? TetherReachabilityEntry(target, true) : nil;
                if (entry != nil && entry.runLoop == NULL && runLoop != NULL && mode != NULL) {
                    entry.runLoop = (CFRunLoopRef)CFRetain(runLoop);
                    entry.mode = (CFStringRef)CFRetain(mode);
                }
                return scheduled;
            }
        }
        TETHER_INTERPOSE(TetherSchedule, SCNetworkReachabilityScheduleWithRunLoop)

        static Boolean TetherUnschedule(SCNetworkReachabilityRef target, CFRunLoopRef runLoop, CFStringRef mode) {
            if (!atomic_load(&TetherActive) || target == NULL) return SCNetworkReachabilityUnscheduleFromRunLoop(target, runLoop, mode);
            @synchronized (TetherReachabilities) {
                Boolean unscheduled = SCNetworkReachabilityUnscheduleFromRunLoop(target, runLoop, mode);
                TetherReachability *entry = TetherReachabilityFor(target);
                if (unscheduled && entry != nil && entry.runLoop != NULL) {
                    CFRelease(entry.runLoop);
                    CFRelease(entry.mode);
                    entry.runLoop = NULL;
                    entry.mode = NULL;
                    TetherForgetIfUnused(entry);
                }
                return unscheduled;
            }
        }
        TETHER_INTERPOSE(TetherUnschedule, SCNetworkReachabilityUnscheduleFromRunLoop)

        static void TetherTellReachabilities(void) {
            @synchronized (TetherReachabilities) {
                for (TetherReachability *entry in TetherReachabilities) {
                    if (entry.callout == NULL) continue;
                    SCNetworkReachabilityRef target = entry.target;
                    void (^deliver)(void) = ^{
                        SCNetworkReachabilityFlags flags = 0;
                        if (!TetherActs(TetherReachabilityGroup)) SCNetworkReachabilityGetFlags(target, &flags);
                        TetherReachabilityCallout(target, flags, NULL);
                    };
                    if (entry.queue != nil) {
                        CFRetain(target);
                        dispatch_async(entry.queue, ^{ deliver(); CFRelease(target); });
                    } else if (entry.runLoop != NULL) {
                        CFRetain(target);
                        CFRunLoopPerformBlock(entry.runLoop, entry.mode, ^{ deliver(); CFRelease(target); });
                        CFRunLoopWakeUp(entry.runLoop);
                    }
                }
            }
        }

        // MARK: Path monitors

        @interface TetherPathMonitor : NSObject
        @property (nonatomic, strong) nw_path_monitor_t monitor;
        @property (nonatomic, copy) nw_path_monitor_update_handler_t handler;
        @property (nonatomic, strong) dispatch_queue_t queue;
        @property (nonatomic, strong) nw_path_t last;
        @end
        @implementation TetherPathMonitor
        @end

        static NSMutableArray<TetherPathMonitor *> *TetherPathMonitors;

        static TetherPathMonitor *TetherPathMonitorFor(nw_path_monitor_t monitor) {
            for (TetherPathMonitor *entry in TetherPathMonitors) {
                if (entry.monitor == monitor) return entry;
            }
            return nil;
        }

        static nw_path_status_t TetherPathStatus(nw_path_t path) {
            atomic_fetch_add(&TetherHits[TetherPaths], 1);
            if (TetherActs(TetherPaths)) return nw_path_status_unsatisfied;
            return nw_path_get_status(path);
        }
        TETHER_INTERPOSE(TetherPathStatus, nw_path_get_status)

        static void TetherSetPathQueue(nw_path_monitor_t monitor, dispatch_queue_t queue) {
            if (atomic_load(&TetherActive)) {
                @synchronized (TetherPathMonitors) {
                    TetherPathMonitor *entry = TetherPathMonitorFor(monitor);
                    if (entry == nil && TetherPathMonitors.count < TetherMaximumWatchers) {
                        entry = [TetherPathMonitor new];
                        entry.monitor = monitor;
                        [TetherPathMonitors addObject:entry];
                    }
                    entry.queue = queue;
                }
            }
            nw_path_monitor_set_queue(monitor, queue);
        }
        TETHER_INTERPOSE(TetherSetPathQueue, nw_path_monitor_set_queue)

        static void TetherSetPathHandler(nw_path_monitor_t monitor, nw_path_monitor_update_handler_t handler) {
            atomic_fetch_add(&TetherHits[TetherPaths], 1);
            if (!atomic_load(&TetherActive) || handler == nil) {
                nw_path_monitor_set_update_handler(monitor, handler);
                return;
            }
            __weak TetherPathMonitor *weakEntry = nil;
            @synchronized (TetherPathMonitors) {
                TetherPathMonitor *entry = TetherPathMonitorFor(monitor);
                if (entry == nil && TetherPathMonitors.count < TetherMaximumWatchers) {
                    entry = [TetherPathMonitor new];
                    entry.monitor = monitor;
                    [TetherPathMonitors addObject:entry];
                }
                if (entry == nil) {
                    nw_path_monitor_set_update_handler(monitor, handler);
                    return;
                }
                entry.handler = handler;
                weakEntry = entry;
            }
            nw_path_monitor_set_update_handler(monitor, ^(nw_path_t path) {
                TetherPathMonitor *entry = weakEntry;
                if (entry != nil) {
                    @synchronized (TetherPathMonitors) { entry.last = path; }
                }
                handler(path);
            });
        }
        TETHER_INTERPOSE(TetherSetPathHandler, nw_path_monitor_set_update_handler)

        static void TetherCancelPath(nw_path_monitor_t monitor) {
            if (atomic_load(&TetherActive)) {
                @synchronized (TetherPathMonitors) {
                    TetherPathMonitor *entry = TetherPathMonitorFor(monitor);
                    if (entry != nil) [TetherPathMonitors removeObject:entry];
                }
            }
            nw_path_monitor_cancel(monitor);
        }
        TETHER_INTERPOSE(TetherCancelPath, nw_path_monitor_cancel)

        static void TetherTellPathMonitors(void) {
            @synchronized (TetherPathMonitors) {
                for (TetherPathMonitor *entry in TetherPathMonitors) {
                    nw_path_t path = entry.last;
                    nw_path_monitor_update_handler_t handler = entry.handler;
                    if (path == nil || handler == nil || entry.queue == nil) continue;
                    dispatch_async(entry.queue, ^{ handler(path); });
                }
            }
        }

        // MARK: The state file

        // Swift's NWPathMonitor, when `OfflineNoticeSwiftLibrary` is loaded: whether the app's
        // calls went through it, and the call that tells its monitors.
        static bool (*TetherSwiftPathsUsed)(void);
        static void (*TetherSwiftPathsTell)(bool offline);

        static void TetherAcknowledge(long generation, bool offline) {
            char ack[1100], temporary[1200], line[160], parts[96] = {0};
            unsigned working = atomic_load(&TetherWorking);
            for (int group = 0; group < TetherGroups; group++) {
                if (!(working & (1u << group))) continue;
                if (parts[0] != 0) strlcat(parts, ",", sizeof(parts));
                strlcat(parts, TetherGroupNames[group], sizeof(parts));
            }
            if (TetherSwiftPathsUsed != NULL && TetherSwiftPathsUsed()) {
                if (parts[0] != 0) strlcat(parts, ",", sizeof(parts));
                strlcat(parts, "swift_paths", sizeof(parts));
            }
            if (parts[0] == 0) strlcpy(parts, "none", sizeof(parts));
            snprintf(ack, sizeof(ack), "%s.ack", TetherStatePath);
            snprintf(temporary, sizeof(temporary), "%s.%d", ack, getpid());
            int length = snprintf(line, sizeof(line), "%d %ld %s %s\n", getpid(), generation, offline ? "offline" : "online", parts);
            int fd = open(temporary, O_WRONLY | O_CREAT | O_TRUNC, 0600);
            if (fd < 0) return;
            bool written = write(fd, line, (size_t)length) == length;
            close(fd);
            if (!written || rename(temporary, ack) != 0) unlink(temporary);
        }

        // Loads the checking image and makes its harmless call for each group: a group works
        // when its replacement ran during that call. Runs once, before the first change.
        static void TetherSelfCheck(void) {
            if (TetherChecked) return;
            TetherChecked = true;
            TetherSwiftPathsUsed = (bool (*)(void))dlsym(RTLD_DEFAULT, "tether_offline_swift_paths_used");
            TetherSwiftPathsTell = (void (*)(bool))dlsym(RTLD_DEFAULT, "tether_offline_swift_paths_tell");
            const char *path = getenv("TETHER_OFFLINE_CHECK");
            if (path == NULL) return;
            void *image = dlopen(path, RTLD_NOW | RTLD_LOCAL);
            if (image == NULL) return;
            static const char *checks[TetherGroups] = {
                "tether_offline_check_sockets", "tether_offline_check_reachability", "tether_offline_check_paths",
            };
            unsigned working = 0;
            for (int group = 0; group < TetherGroups; group++) {
                void (*check)(void) = (void (*)(void))dlsym(image, checks[group]);
                if (check == NULL) continue;
                long before = atomic_load(&TetherHits[group]);
                check();
                if (atomic_load(&TetherHits[group]) > before) working |= 1u << group;
            }
            atomic_store(&TetherWorking, working);
        }

        // Reads "offline <generation> <host>"; anything else, or no file, is online with generation
        // 0. `host` is the Tether process that wrote it: once it is gone, the app is online.
        static bool TetherReadState(long *generation) {
            *generation = 0;
            int fd = open(TetherStatePath, O_RDONLY);
            if (fd < 0) return false;
            char text[64] = {0};
            ssize_t count = read(fd, text, sizeof(text) - 1);
            close(fd);
            if (count <= 0) return false;
            char word[16] = {0};
            long number = 0;
            int host = 0;
            if (sscanf(text, "%15s %ld %d", word, &number, &host) != 3 || number < 0 || host <= 0) return false;
            *generation = number;
            if (kill(host, 0) != 0 && errno == ESRCH) return false;
            return strcmp(word, "offline") == 0;
        }

        static void TetherPoll(void) {
            TetherSelfCheck();
            long generation = 0;
            bool offline = TetherReadState(&generation);
            bool changed = offline != atomic_load(&TetherOffline);
            if (!changed && generation == TetherGeneration) return;
            atomic_store(&TetherOffline, offline);
            TetherGeneration = generation;
            if (changed) {
                unsigned working = atomic_load(&TetherWorking);
                if (offline && (working & (1u << TetherSockets))) TetherCloseRemoteSockets();
                if (working & (1u << TetherReachabilityGroup)) TetherTellReachabilities();
                if (working & (1u << TetherPaths)) TetherTellPathMonitors();
                if (TetherSwiftPathsTell != NULL) TetherSwiftPathsTell(offline);
            }
            TetherAcknowledge(generation, offline);
        }

        __attribute__((constructor))
        static void TetherOfflineNoticeStart(void) {
            const char *state = getenv("TETHER_OFFLINE_STATE");
            const char *bundle = getenv("TETHER_OFFLINE_BUNDLE_ID");
            if (state == NULL || bundle == NULL || strlen(state) >= sizeof(TetherStatePath) - 16) return;
            NSString *identifier = NSBundle.mainBundle.bundleIdentifier;
            if (identifier == nil || strcmp(identifier.UTF8String, bundle) != 0) return;
            strncpy(TetherStatePath, state, sizeof(TetherStatePath) - 1);
            TetherReachabilities = [NSMutableArray new];
            TetherPathMonitors = [NSMutableArray new];
            atomic_store(&TetherActive, true);
            TetherQueue = dispatch_queue_create("dev.tether.offline-notice", DISPATCH_QUEUE_SERIAL);
            dispatch_source_t timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, TetherQueue);
            dispatch_source_set_timer(timer, dispatch_time(DISPATCH_TIME_NOW, 0), 250 * NSEC_PER_MSEC, 50 * NSEC_PER_MSEC);
            dispatch_source_set_event_handler(timer, ^{ TetherPoll(); });
            dispatch_resume(timer);
            // Kept for the life of the process.
            static dispatch_source_t keep;
            keep = timer;
        }
        """#
}
