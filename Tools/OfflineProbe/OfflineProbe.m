// A tiny iOS simulator app that shows what the app under test sees when Tether takes it offline.
// Once a second it writes to Documents/offline-probe.log:
//
//   kept ok | kept closed <reason>   a connection opened at launch and kept, pinged each second
//   new ok | new failed <reason>     a new connection to the same peer
//   loopback ok | loopback failed    a new connection to 127.0.0.1, which must keep working
//   reach-read reachable | not       SCNetworkReachabilityGetFlags for the peer
//
// and, whenever the system calls them:
//
//   c-path satisfied | unsatisfied   an nw_path_monitor update handler
//   reach-callback reachable | not   an SCNetworkReachability callback
//
// ProbeSwift.swift adds what URLSession, NWConnection and NWPathMonitor see.
//
// Arguments: --peer <IPv4 address> --port <number> --loopback-port <number> --http-port <number>.
// The peer is a TCP echo server on the Mac, at one of its own non-loopback addresses, with a small
// HTTP server beside it that answers "ok" and keeps its connections open.
#import <UIKit/UIKit.h>
#import <Network/Network.h>
#import <SystemConfiguration/SystemConfiguration.h>
#include <arpa/inet.h>
#include <errno.h>
#include <netinet/in.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

static NSFileHandle *ProbeLog;
static dispatch_queue_t ProbeQueue;

static void ProbeWrite(NSString *line) {
    NSString *text = [NSString stringWithFormat:@"%.2f %@\n", CFAbsoluteTimeGetCurrent(), line];
    @synchronized (ProbeLog) { [ProbeLog writeData:[text dataUsingEncoding:NSUTF8StringEncoding]]; }
}

// The Swift half writes through this.
void ProbeWriteLine(const char *line) { ProbeWrite([NSString stringWithUTF8String:line] ?: @"?"); }
extern void ProbeSwiftStart(const char *peer, int port, int httpPort);

static struct sockaddr_in ProbeAddress(const char *host, int port) {
    struct sockaddr_in address = {0};
    address.sin_len = sizeof(address);
    address.sin_family = AF_INET;
    address.sin_port = htons((uint16_t)port);
    inet_pton(AF_INET, host, &address.sin_addr);
    return address;
}

// A connected socket, or -errno.
static int ProbeConnect(const char *host, int port) {
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) return -errno;
    struct timeval timeout = {1, 0};
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout));
    setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof(timeout));
    int nosigpipe = 1;
    setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &nosigpipe, sizeof(nosigpipe));
    struct sockaddr_in address = ProbeAddress(host, port);
    if (connect(fd, (struct sockaddr *)&address, sizeof(address)) != 0) {
        int failure = errno;
        close(fd);
        return -failure;
    }
    return fd;
}

static NSString *ProbeReason(int failure) {
    return [NSString stringWithFormat:@"%s", strerror(failure)];
}

// Sends one byte and reads its echo. nil when it came back.
static NSString *ProbePing(int fd) {
    char byte = 'k';
    if (send(fd, &byte, 1, 0) != 1) return ProbeReason(errno);
    ssize_t count = recv(fd, &byte, 1, 0);
    if (count == 1) return nil;
    return count == 0 ? @"end of stream" : ProbeReason(errno);
}

static NSString *ProbeFlags(SCNetworkReachabilityFlags flags) {
    return (flags & kSCNetworkReachabilityFlagsReachable) ? @"reachable" : @"not";
}

static void ProbeReachabilityChanged(SCNetworkReachabilityRef target, SCNetworkReachabilityFlags flags, void *info) {
    ProbeWrite([@"reach-callback " stringByAppendingString:ProbeFlags(flags)]);
}

@interface ProbeDelegate : UIResponder <UIApplicationDelegate>
@end

@implementation ProbeDelegate {
    nw_path_monitor_t _monitor;
    SCNetworkReachabilityRef _reachability;
    dispatch_source_t _timer;
    int _kept;
    BOOL _keptClosed;
}

- (BOOL)application:(UIApplication *)application didFinishLaunchingWithOptions:(NSDictionary *)options {
    NSArray<NSString *> *arguments = NSProcessInfo.processInfo.arguments;
    NSString *(^value)(NSString *) = ^NSString *(NSString *flag) {
        NSUInteger index = [arguments indexOfObject:flag];
        return index != NSNotFound && index + 1 < arguments.count ? arguments[index + 1] : nil;
    };
    NSString *peer = value(@"--peer") ?: @"192.0.2.4";
    int port = value(@"--port").intValue, loopbackPort = value(@"--loopback-port").intValue;
    int httpPort = value(@"--http-port").intValue;

    NSURL *documents = [NSFileManager.defaultManager URLsForDirectory:NSDocumentDirectory inDomains:NSUserDomainMask].firstObject;
    NSURL *file = [documents URLByAppendingPathComponent:@"offline-probe.log"];
    [NSData.data writeToURL:file atomically:YES];
    ProbeLog = [NSFileHandle fileHandleForWritingToURL:file error:nil];
    ProbeQueue = dispatch_queue_create("probe", DISPATCH_QUEUE_SERIAL);
    ProbeWrite([NSString stringWithFormat:@"start pid %d", getpid()]);

    _monitor = nw_path_monitor_create();
    nw_path_monitor_set_queue(_monitor, ProbeQueue);
    nw_path_monitor_set_update_handler(_monitor, ^(nw_path_t path) {
        ProbeWrite(nw_path_get_status(path) == nw_path_status_satisfied ? @"c-path satisfied" : @"c-path unsatisfied");
    });
    nw_path_monitor_start(_monitor);

    struct sockaddr_in address = ProbeAddress(peer.UTF8String, port);
    _reachability = SCNetworkReachabilityCreateWithAddress(NULL, (struct sockaddr *)&address);
    SCNetworkReachabilityContext context = {0, NULL, NULL, NULL, NULL};
    SCNetworkReachabilitySetCallback(_reachability, ProbeReachabilityChanged, &context);
    SCNetworkReachabilitySetDispatchQueue(_reachability, ProbeQueue);

    const char *host = strdup(peer.UTF8String);
    _kept = ProbeConnect(host, port);
    ProbeWrite(_kept >= 0 ? @"kept open" : [@"kept failed " stringByAppendingString:ProbeReason(-_kept)]);
    _timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, ProbeQueue);
    dispatch_source_set_timer(_timer, dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC), NSEC_PER_SEC, NSEC_PER_SEC / 10);
    __weak ProbeDelegate *weakSelf = self;
    dispatch_source_set_event_handler(_timer, ^{ [weakSelf tick:host port:port loopbackPort:loopbackPort]; });
    dispatch_resume(_timer);
    if (httpPort > 0) ProbeSwiftStart(host, port, httpPort);
    return YES;
}

- (void)tick:(const char *)host port:(int)port loopbackPort:(int)loopbackPort {
    if (_kept >= 0) {
        NSString *failure = ProbePing(_kept);
        if (failure == nil) {
            ProbeWrite(@"kept ok");
        } else {
            ProbeWrite([@"kept closed " stringByAppendingString:failure]);
            close(_kept);
            _kept = -1;
        }
    }
    int fresh = ProbeConnect(host, port);
    if (fresh >= 0) {
        NSString *failure = ProbePing(fresh);
        ProbeWrite(failure == nil ? @"new ok" : [@"new failed " stringByAppendingString:failure]);
        close(fresh);
    } else {
        ProbeWrite([@"new failed " stringByAppendingString:ProbeReason(-fresh)]);
    }
    int loopback = ProbeConnect("127.0.0.1", loopbackPort);
    ProbeWrite(loopback >= 0 ? @"loopback ok" : [@"loopback failed " stringByAppendingString:ProbeReason(-loopback)]);
    if (loopback >= 0) close(loopback);
    SCNetworkReachabilityFlags flags = 0;
    SCNetworkReachabilityGetFlags(_reachability, &flags);
    ProbeWrite([@"reach-read " stringByAppendingString:ProbeFlags(flags)]);
}
@end

int main(int argc, char *argv[]) {
    @autoreleasepool {
        return UIApplicationMain(argc, argv, nil, NSStringFromClass(ProbeDelegate.class));
    }
}
