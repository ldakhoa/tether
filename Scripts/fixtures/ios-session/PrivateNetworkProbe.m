#import "PrivateNetworkProbe.h"
#import <CFNetwork/CFNetwork.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <poll.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <unistd.h>

static const char requestBytes[] = "GET /fleet-network HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";

static NSData *syntheticReply(void) {
    NSDateFormatter *date = [NSDateFormatter new];
    date.locale = [NSLocale localeWithLocaleIdentifier:@"en_US_POSIX"];
    date.timeZone = [NSTimeZone timeZoneForSecondsFromGMT:0];
    date.dateFormat = @"EEE, dd MMM yyyy HH:mm:ss 'GMT'";
    NSString *reply = [NSString stringWithFormat:
        @"HTTP/1.1 200 OK\r\nDate: %@\r\nContent-Type: text/plain\r\n"
        @"Content-Length: 9\r\nCache-Control: public, max-age=86400\r\n\r\nsynthetic",
        [date stringFromDate:[NSDate date]]];
    return [reply dataUsingEncoding:NSASCIIStringEncoding];
}

static BOOL waitForSocket(int fd, short event) {
    struct pollfd socket = {.fd = fd, .events = event};
    return poll(&socket, 1, 5000) == 1 && (socket.revents & event) != 0;
}

static BOOL connectLoopback(int fd, const struct sockaddr_in *address) {
    if (fcntl(fd, F_SETFL, O_NONBLOCK) == -1) return NO;
    if (connect(fd, (const struct sockaddr *)address, sizeof(*address)) == -1) {
        if (errno != EINPROGRESS || !waitForSocket(fd, POLLOUT)) return NO;
        int error = 0;
        socklen_t length = sizeof(error);
        if (getsockopt(fd, SOL_SOCKET, SO_ERROR, &error, &length) == -1 || error != 0) return NO;
    }
    return YES;
}

static BOOL configureConnection(int fd) {
    const struct timeval timeout = {.tv_sec = 5};
    const int enabled = 1;
    return fcntl(fd, F_SETFL, 0) == 0 &&
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &enabled, sizeof(enabled)) == 0 &&
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout)) == 0 &&
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof(timeout)) == 0;
}

// Both sockets belong to the fixture. Only connect after binding a fresh IPv4
// loopback port, and use TCP directly so no proxy configuration is consulted.
static NSData *fetchSyntheticResponse(void) {
    int listener = socket(AF_INET, SOCK_STREAM, 0);
    if (listener == -1) return nil;
    int client = -1;
    int server = -1;
    NSData *response = nil;
    struct sockaddr_in loopback = {
        .sin_len = sizeof(loopback), .sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)
    };
    struct sockaddr_in peer;
    struct sockaddr_in source;
    socklen_t length = sizeof(loopback);
    char request[sizeof(requestBytes) - 1];
    NSData *expected = syntheticReply();
    NSMutableData *reply = [NSMutableData dataWithLength:expected.length];
    if (!expected.length || !reply) goto cleanup;

    if (fcntl(listener, F_SETFL, O_NONBLOCK) == -1 ||
        bind(listener, (struct sockaddr *)&loopback, sizeof(loopback)) == -1 ||
        getsockname(listener, (struct sockaddr *)&loopback, &length) == -1 ||
        listen(listener, 1) == -1) goto cleanup;
    client = socket(AF_INET, SOCK_STREAM, 0);
    if (client == -1 || !connectLoopback(client, &loopback) ||
        getsockname(client, (struct sockaddr *)&source, &length) == -1 ||
        !waitForSocket(listener, POLLIN)) goto cleanup;
    server = accept(listener, (struct sockaddr *)&peer, &length);
    if (server == -1 || peer.sin_addr.s_addr != source.sin_addr.s_addr || peer.sin_port != source.sin_port ||
        !configureConnection(client) || !configureConnection(server)) goto cleanup;

    if (send(client, requestBytes, sizeof(request), 0) != sizeof(request) ||
        recv(server, request, sizeof(request), MSG_WAITALL) != sizeof(request) ||
        memcmp(request, requestBytes, sizeof(request)) != 0) goto cleanup;
    if (send(server, expected.bytes, expected.length, 0) == (ssize_t)expected.length &&
        recv(client, reply.mutableBytes, reply.length, MSG_WAITALL) == (ssize_t)reply.length &&
        [reply isEqualToData:expected]) {
        response = reply;
    }

cleanup:
    if (server != -1) close(server);
    if (client != -1) close(client);
    close(listener);
    return response;
}

static BOOL isSyntheticResponse(NSURLResponse *response, NSData *body, NSURL *url) {
    return [response isKindOfClass:NSHTTPURLResponse.class] &&
        ((NSHTTPURLResponse *)response).statusCode == 200 && [response.URL isEqual:url] &&
        [body isEqualToData:[@"synthetic" dataUsingEncoding:NSUTF8StringEncoding]];
}

static NSString *checkEntry(NSCachedURLResponse *entry, NSURL *url) {
    if (!entry) return @"network-cache";
    if (entry.storagePolicy != NSURLCacheStorageAllowed) return @"network-cache-policy";
    return isSyntheticResponse(entry.response, entry.data, url) ? nil : @"network-cache-content";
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
    NSFileManager *files = NSFileManager.defaultManager;
    NSURL *root = [files URLsForDirectory:NSCachesDirectory inDomains:NSUserDomainMask].firstObject;
    NSURL *directory = [root URLByAppendingPathComponent:@"FleetNetworkProbe" isDirectory:YES];
    if (!directory) return @"network-cache-directory";
    BOOL folder = NO;
    BOOL exists = [files fileExistsAtPath:directory.path isDirectory:&folder];
    if (seed) {
        // No preceding lease may have left even the private cache folder behind.
        if (exists) return @"network-inherited";
        if (![files createDirectoryAtURL:directory withIntermediateDirectories:YES
                              attributes:nil error:NULL]) return @"network-cache-directory";
    } else if (!exists || !folder) {
        // Opening the cache could otherwise create a new directory on a cold read.
        return @"network-cache-directory";
    }

    // Foundation can decline the store altogether with a zero memory budget.
    // Give it room to stage the response. Each cold launch starts with empty memory.
    const NSUInteger memory = 256 * 1024;
    const NSUInteger disk = 1024 * 1024;
    NSURLCache *cache = [[NSURLCache alloc] initWithMemoryCapacity:memory diskCapacity:disk
                                                     directoryURL:directory];
    if (!cache) return @"network-cache-open";
    if (cache.memoryCapacity != memory || cache.diskCapacity != disk) return @"network-cache-capacity";
    // Use the same cache key on both leases. The ephemeral listener port is
    // solely for the seed exchange. No request is sent to the cache key.
    NSURL *url = [NSURL URLWithString:@"http://127.0.0.1/fleet-network"];
    NSURLRequest *request = [NSURLRequest requestWithURL:url];
    NSCachedURLResponse *cached = [cache cachedResponseForRequest:request];
    // Resume and reinstall each run in a fresh process. Neither can repopulate the cache.
    if (!seed) {
        NSTimeInterval deadline = NSProcessInfo.processInfo.systemUptime + 5;
        while (!cached && NSProcessInfo.processInfo.systemUptime < deadline) {
            [NSThread sleepForTimeInterval:0.05];
            cached = [cache cachedResponseForRequest:request];
        }
        return checkEntry(cached, url);
    }
    if (cached) return @"network-inherited";

    NSData *wire = fetchSyntheticResponse();
    if (!wire) return @"network-http";
    CFHTTPMessageRef message = CFHTTPMessageCreateEmpty(kCFAllocatorDefault, false);
    BOOL parsed = CFHTTPMessageAppendBytes(message, wire.bytes, wire.length) && CFHTTPMessageIsHeaderComplete(message);
    NSInteger status = parsed ? CFHTTPMessageGetResponseStatusCode(message) : 0;
    NSData *body = parsed ? CFBridgingRelease(CFHTTPMessageCopyBody(message)) : nil;
    NSDictionary *headers = parsed ? CFBridgingRelease(CFHTTPMessageCopyAllHeaderFields(message)) : nil;
    CFRelease(message);
    if (status != 200) return @"network-http";
    NSHTTPURLResponse *response = [[NSHTTPURLResponse alloc] initWithURL:url statusCode:status HTTPVersion:@"HTTP/1.1"
                                                           headerFields:headers];
    if (!isSyntheticResponse(response, body, url)) return @"network-http";

    // Give the private cache the same bounded time to write. Disk usage is aggregate:
    // neither a positive count nor a successful read in this process proves retention.
    NSCachedURLResponse *entry = [[NSCachedURLResponse alloc] initWithResponse:response data:body
                                                                     userInfo:nil storagePolicy:NSURLCacheStorageAllowed];
    NSTimeInterval deadline = NSProcessInfo.processInfo.systemUptime + 5;
    [cache storeCachedResponse:entry forRequest:request];
    while (NSProcessInfo.processInfo.systemUptime < deadline) {
        cached = [cache cachedResponseForRequest:request];
        if (cached) {
            NSString *failure = checkEntry(cached, url);
            if (failure) return failure;
            if (cache.currentDiskUsage > 0) {
                *counted = YES;
                return nil;
            }
        }
        [NSThread sleepForTimeInterval:0.05];
    }
    return checkEntry(cached, url);
}
