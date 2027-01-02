#import "PrivateNetworkProbe.h"
#include <fcntl.h>
#include <netinet/in.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <unistd.h>

static NSData *payload(void) {
    return [@"synthetic" dataUsingEncoding:NSUTF8StringEncoding];
}

static NSData *syntheticReply(void) {
    NSDateFormatter *date = [NSDateFormatter new];
    date.locale = [NSLocale localeWithLocaleIdentifier:@"en_US_POSIX"];
    date.timeZone = [NSTimeZone timeZoneForSecondsFromGMT:0];
    date.dateFormat = @"EEE, dd MMM yyyy HH:mm:ss 'GMT'";
    NSString *headers = [NSString stringWithFormat:
        @"HTTP/1.1 200 OK\r\nDate: %@\r\nContent-Type: text/plain\r\n"
        @"Content-Length: %lu\r\nCache-Control: public, max-age=86400\r\n"
        @"ETag: \"fixture\"\r\nConnection: close\r\n\r\n",
        [date stringFromDate:[NSDate date]], (unsigned long)payload().length];
    NSMutableData *reply = [[headers dataUsingEncoding:NSASCIIStringEncoding] mutableCopy];
    [reply appendData:payload()];
    return reply;
}

static BOOL waitForSocket(int fd, short event) {
    struct pollfd socket = {.fd = fd, .events = event};
    return poll(&socket, 1, 5000) == 1 && (socket.revents & event) != 0;
}

// A real Foundation load supplies the cache metadata. Only the seed opens a
// socket, and only after binding this fixture's own ephemeral loopback port.
static int listenOnLoopback(uint16_t *port) {
    int listener = socket(AF_INET, SOCK_STREAM, 0);
    if (listener == -1) return -1;
    struct sockaddr_in loopback = {
        .sin_len = sizeof(loopback), .sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)
    };
    socklen_t length = sizeof(loopback);
    if (fcntl(listener, F_SETFL, O_NONBLOCK) == -1 ||
        bind(listener, (struct sockaddr *)&loopback, sizeof(loopback)) == -1 ||
        getsockname(listener, (struct sockaddr *)&loopback, &length) == -1 ||
        listen(listener, 1) == -1) {
        close(listener);
        return -1;
    }
    *port = ntohs(loopback.sin_port);
    return listener;
}

static BOOL serveRequest(int fd, NSString *challenge) {
    const struct timeval timeout = {.tv_sec = 5};
    const int enabled = 1;
    if (fcntl(fd, F_SETFL, 0) == -1 ||
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &enabled, sizeof(enabled)) == -1 ||
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout)) == -1 ||
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof(timeout)) == -1) return NO;

    char bytes[16384];
    size_t count = 0;
    NSTimeInterval deadline = NSProcessInfo.processInfo.systemUptime + 5;
    while (count < sizeof(bytes) && NSProcessInfo.processInfo.systemUptime < deadline) {
        ssize_t n = recv(fd, bytes + count, sizeof(bytes) - count, 0);
        if (n <= 0) return NO;
        count += (size_t)n;
        if (count < 4 || memcmp(bytes + count - 4, "\r\n\r\n", 4)) continue;
        NSString *request = [[NSString alloc] initWithBytes:bytes length:count encoding:NSISOLatin1StringEncoding];
        NSString *marker = [NSString stringWithFormat:@"\r\nx-fleet-probe: %@\r\n", challenge];
        if (![request hasPrefix:@"GET /fleet-network HTTP/1.1\r\n"] ||
            ![request.lowercaseString containsString:marker]) return NO;
        NSData *reply = syntheticReply();
        return reply.length && send(fd, reply.bytes, reply.length, 0) == (ssize_t)reply.length;
    }
    return NO;
}

static BOOL isSyntheticResponse(NSURLResponse *response, NSData *body, NSURL *url) {
    return [response isKindOfClass:NSHTTPURLResponse.class] &&
        ((NSHTTPURLResponse *)response).statusCode == 200 && [response.URL isEqual:url] &&
        [body isEqualToData:payload()];
}

static NSString *checkEntry(NSCachedURLResponse *entry, NSURL *url) {
    if (!entry) return @"network-cache";
    if (entry.storagePolicy != NSURLCacheStorageAllowed) return @"network-cache-policy";
    return isSyntheticResponse(entry.response, entry.data, url) ? nil : @"network-cache-content";
}

static BOOL finished(dispatch_semaphore_t signal) {
    return dispatch_semaphore_wait(signal, dispatch_time(DISPATCH_TIME_NOW, 6 * NSEC_PER_SEC)) == 0;
}

static NSString *fetch(NSURLSession *session, NSURLRequest *request, int listener) {
    dispatch_semaphore_t loaded = dispatch_semaphore_create(0);
    NSMutableURLRequest *get = [request mutableCopy];
    NSString *challenge = NSUUID.UUID.UUIDString.lowercaseString;
    [get setValue:challenge forHTTPHeaderField:@"X-Fleet-Probe"];
    __block BOOL ok = NO;
    NSURLSessionDataTask *task = [session dataTaskWithRequest:get completionHandler:
        ^(NSData *data, NSURLResponse *response, NSError *error) {
            ok = !error && isSyntheticResponse(response, data, request.URL);
            dispatch_semaphore_signal(loaded);
        }];
    [task resume];
    if (!waitForSocket(listener, POLLIN)) return @"network-listener";
    struct sockaddr_in peer = {0};
    socklen_t length = sizeof(peer);
    int fd = accept(listener, (struct sockaddr *)&peer, &length);
    if (fd == -1) return @"network-listener";
    BOOL sent = peer.sin_addr.s_addr == htonl(INADDR_LOOPBACK) && serveRequest(fd, challenge);
    close(fd);
    if (!sent || !finished(loaded) || !ok) return @"network-http";

    // Flush the session that actually performed the request before termination.
    dispatch_semaphore_t flushed = dispatch_semaphore_create(0);
    [session flushWithCompletionHandler:^{ dispatch_semaphore_signal(flushed); }];
    return finished(flushed) ? nil : @"network-cache-flush";
}

// A suspended task gives the cache the same session context for all three reads.
// No cold launch resumes a task, contacts a listener or writes a cache entry.
static NSString *verify(NSURLSession *session, NSURLCache *cache, NSURLRequest *request,
                        int listener, BOOL *counted) {
    BOOL seed = listener != -1;
    if (seed) {
        if ([cache cachedResponseForRequest:request]) return @"network-inherited";
        NSString *failure = fetch(session, request, listener);
        if (failure) return failure;
    }
    NSURLSessionDataTask *lookup = [session dataTaskWithRequest:request];
    NSTimeInterval deadline = NSProcessInfo.processInfo.systemUptime + 5;
    NSString *result = @"network-cache";
    do {
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        __block NSCachedURLResponse *entry;
        [cache getCachedResponseForDataTask:lookup completionHandler:^(NSCachedURLResponse *cached) {
            entry = cached;
            dispatch_semaphore_signal(done);
        }];
        if (!finished(done)) {
            result = @"network-cache-lookup";
            break;
        }
        result = checkEntry(entry, request.URL);
        if (entry) {
            if (result || !seed) break;
            // Disk accounting alone cannot certify that this response persisted.
            if (cache.currentDiskUsage > 0) {
                *counted = YES;
                break;
            }
        }
        [NSThread sleepForTimeInterval:0.05];
    } while (NSProcessInfo.processInfo.systemUptime < deadline);
    [lookup cancel];
    // Distinguish a task lookup failure from an absent entry. This second
    // lookup is diagnostic only and cannot satisfy either cold read.
    if ([result isEqualToString:@"network-cache"] &&
        !checkEntry([cache cachedResponseForRequest:request], request.URL)) {
        return @"network-cache-task";
    }
    return result;
}

static NSString *probe(NSURL *directory, BOOL seed, BOOL *counted) {
    NSFileManager *files = NSFileManager.defaultManager;
    if (!directory) return @"network-cache-directory";
    NSURL *responses = [directory URLByAppendingPathComponent:@"Responses" isDirectory:YES];
    NSURL *key = [directory URLByAppendingPathComponent:@"port"];
    BOOL folder = NO;
    if (seed) {
        // Reject any previous lease before choosing a port, even if its URL differed.
        if ([files fileExistsAtPath:directory.path]) return @"network-inherited";
        if (![files createDirectoryAtURL:responses withIntermediateDirectories:YES
                              attributes:nil error:NULL]) return @"network-cache-directory";
    } else if (![files fileExistsAtPath:responses.path isDirectory:&folder] || !folder) {
        return @"network-cache-directory";
    }

    uint16_t port = 0;
    if (!seed) {
        // Save only the port needed to reconstruct the exact URL, never the response.
        NSData *stored = [NSData dataWithContentsOfURL:key];
        if (stored.length != sizeof(port)) return @"network-cache-port";
        [stored getBytes:&port length:sizeof(port)];
        if (!port) return @"network-cache-port";
    }
    const NSUInteger memory = 256 * 1024;
    const NSUInteger disk = 8 * 1024 * 1024;
    NSURLCache *cache = [[NSURLCache alloc] initWithMemoryCapacity:memory diskCapacity:disk
                                                     directoryURL:responses];
    if (!cache) return @"network-cache-open";
    if (cache.memoryCapacity != memory || cache.diskCapacity != disk) return @"network-cache-capacity";

    int listener = -1;
    if (seed) {
        listener = listenOnLoopback(&port);
        if (listener == -1) return @"network-listener";
    }
    NSURLSessionConfiguration *config = NSURLSessionConfiguration.defaultSessionConfiguration;
    config.URLCache = cache;
    config.URLCredentialStorage = nil;
    config.HTTPCookieStorage = nil;
    config.HTTPShouldSetCookies = NO;
    config.connectionProxyDictionary = @{@"HTTPEnable": @NO, @"HTTPSEnable": @NO, @"SOCKSEnable": @NO,
                                         @"ProxyAutoConfigEnable": @NO, @"ProxyAutoDiscoveryEnable": @NO};
    config.timeoutIntervalForRequest = 5;
    config.timeoutIntervalForResource = 10;
    NSURLSession *session = [NSURLSession sessionWithConfiguration:config];
    NSURL *url = [NSURL URLWithString:[NSString stringWithFormat:@"http://127.0.0.1:%u/fleet-network", (unsigned)port]];
    NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:url];
    request.mainDocumentURL = url;
    NSString *failure = verify(session, cache, request, listener, counted);
    [session invalidateAndCancel];
    if (seed) {
        close(listener);
        if (!failure && ![[NSData dataWithBytes:&port length:sizeof(port)] writeToURL:key atomically:YES]) {
            return @"network-cache-port";
        }
    }
    return failure;
}

NSString *checkPrivateNetwork(BOOL seed, BOOL *counted) {
    *counted = NO;
    // Check the simulator's launch environment independently of the app container.
    // The driver sets only the two address fields. It installs no routing library.
    const char *host = getenv("TETHER_PROXY_HOST");
    const char *port = getenv("TETHER_PROXY_PORT");
    if (seed ? (host || port) : (!host || !port || strcmp(host, "127.0.0.1") || strcmp(port, "1"))) {
        return @"network-route";
    }
    NSURL *root = [NSFileManager.defaultManager URLsForDirectory:NSCachesDirectory inDomains:NSUserDomainMask].firstObject;
    return probe([root URLByAppendingPathComponent:@"FleetNetworkProbe" isDirectory:YES], seed, counted);
}
