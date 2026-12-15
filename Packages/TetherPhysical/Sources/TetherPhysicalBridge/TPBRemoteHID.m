// Portions adapted from idb (MIT, Copyright (c) Meta Platforms, Inc. and affiliates). See NOTICE.

#import "TetherPhysicalBridge.h"

#import <arpa/inet.h>
#import <dlfcn.h>
#import <netdb.h>
#import <netinet/in.h>
#import <netinet/tcp.h>
#import <os/lock.h>
#import <poll.h>
#import <sys/socket.h>
#import <unistd.h>

NSErrorDomain const TPBErrorDomain = @"dev.tether.physical.bridge";
NSString *const TPBIndigoHIDServiceName = @"com.apple.coredevice.hid.indigo";
NSString *const TPBAccessibilityServiceName = @"com.apple.accessibility.axAuditDaemon.remoteAXService";

static NSError *TPBMakeError(TPBErrorCode code, NSString *description, NSError *_Nullable underlying) {
    NSMutableDictionary *info = [NSMutableDictionary dictionaryWithObject:description forKey:NSLocalizedDescriptionKey];
    if (underlying) info[NSUnderlyingErrorKey] = underlying;
    return [NSError errorWithDomain:TPBErrorDomain code:code userInfo:info];
}

// MARK: - RemoteXPC

// RemoteXPC.framework's C interface, as exported by macOS 27. A remote connection is an XPC
// object; the create function returns it retained.
typedef void *_Nullable (*TPBCreateWithConnectedFD)(int fd, dispatch_queue_t queue, uint64_t versionFlags, uint64_t modeFlags);
typedef void (*TPBSetEventHandler)(xpc_object_t connection, xpc_handler_t handler);
typedef void (*TPBConnectionAction)(xpc_object_t connection);
typedef void (*TPBSendMessage)(xpc_object_t connection, xpc_object_t message);
typedef void (*TPBSendBarrier)(xpc_object_t connection, dispatch_block_t barrier);
typedef uint64_t (*TPBVersionFlags)(void);

typedef struct {
    TPBCreateWithConnectedFD create;
    TPBSetEventHandler setEventHandler;
    TPBConnectionAction activate;
    TPBConnectionAction cancel;
    TPBSendMessage send;
    TPBSendBarrier barrier;
    TPBVersionFlags versionFlags;
} TPBRemoteXPC;

// The mode remoted uses for a device's RemoteXPC services (as
// remote_device_get_xpc_remote_connection_mode_flags reports it for a CoreDevice device): the
// Mac connects, the device listens. Modes 0 and 1 are refused by the device.
static const uint64_t TPBRemoteXPCModeFlags = 4;

static const TPBRemoteXPC *_Nullable TPBLoadRemoteXPC(NSError **error) {
    static TPBRemoteXPC functions;
    static BOOL loaded;
    static NSString *failure;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        void *handle = dlopen("/System/Library/PrivateFrameworks/RemoteXPC.framework/RemoteXPC", RTLD_LAZY | RTLD_LOCAL);
        if (!handle) {
            const char *reason = dlerror();
            failure = [NSString stringWithFormat:@"RemoteXPC.framework could not be loaded (%s).", reason ?: "unknown reason"];
            return;
        }
        functions.create = (TPBCreateWithConnectedFD)dlsym(handle, "xpc_remote_connection_create_with_connected_fd");
        functions.setEventHandler = (TPBSetEventHandler)dlsym(handle, "xpc_remote_connection_set_event_handler");
        functions.activate = (TPBConnectionAction)dlsym(handle, "xpc_remote_connection_activate");
        functions.cancel = (TPBConnectionAction)dlsym(handle, "xpc_remote_connection_cancel");
        functions.send = (TPBSendMessage)dlsym(handle, "xpc_remote_connection_send_message");
        functions.barrier = (TPBSendBarrier)dlsym(handle, "xpc_remote_connection_send_barrier");
        functions.versionFlags = (TPBVersionFlags)dlsym(handle, "xpc_remote_connection_get_version_flags");
        if (!functions.create || !functions.setEventHandler || !functions.activate || !functions.cancel
            || !functions.send || !functions.barrier || !functions.versionFlags) {
            failure = @"RemoteXPC.framework no longer exports the xpc_remote_connection functions Tether uses.";
            return;
        }
        loaded = YES;
    });
    if (!loaded) {
        if (error) *error = TPBMakeError(TPBErrorFrameworkUnavailable, failure, nil);
        return NULL;
    }
    return &functions;
}

// MARK: - TCP through the tunnel

/// A connected, blocking TCP socket to `address` (numeric IPv6 or IPv4), or -1.
static int TPBConnectSocket(NSString *address, uint16_t port, NSTimeInterval timeout, NSError **error) {
    struct addrinfo hints = {0};
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_STREAM;
    hints.ai_flags = AI_NUMERICHOST | AI_NUMERICSERV;
    struct addrinfo *info = NULL;
    char service[8];
    snprintf(service, sizeof service, "%u", port);
    int status = getaddrinfo(address.UTF8String, service, &hints, &info);
    if (status != 0 || !info) {
        if (error) *error = TPBMakeError(TPBErrorConnectFailed, [NSString stringWithFormat:@"%@ is not a numeric address.", address], nil);
        return -1;
    }
    int fd = socket(info->ai_family, SOCK_STREAM, IPPROTO_TCP);
    if (fd < 0) {
        int code = errno;
        freeaddrinfo(info);
        if (error) *error = TPBMakeError(TPBErrorConnectFailed, @"Could not create a socket.", [NSError errorWithDomain:NSPOSIXErrorDomain code:code userInfo:nil]);
        return -1;
    }
    int on = 1;
    setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof on);
    // Touch frames are small and must not wait for more to fill a segment.
    setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &on, sizeof on);

    int flags = fcntl(fd, F_GETFL);
    fcntl(fd, F_SETFL, flags | O_NONBLOCK);
    int result = connect(fd, info->ai_addr, info->ai_addrlen);
    freeaddrinfo(info);
    int code = 0;
    if (result != 0 && errno == EINPROGRESS) {
        struct pollfd poller = {.fd = fd, .events = POLLOUT};
        int ready = poll(&poller, 1, (int)MAX(1, timeout * 1000));
        if (ready == 1) {
            socklen_t length = sizeof code;
            getsockopt(fd, SOL_SOCKET, SO_ERROR, &code, &length);
        } else {
            code = ready == 0 ? ETIMEDOUT : errno;
        }
    } else if (result != 0) {
        code = errno;
    }
    if (code != 0) {
        close(fd);
        if (error) {
            NSString *description = [NSString stringWithFormat:@"Could not connect to port %u through the device's tunnel.", port];
            *error = TPBMakeError(code == ETIMEDOUT ? TPBErrorTimedOut : TPBErrorConnectFailed, description,
                                  [NSError errorWithDomain:NSPOSIXErrorDomain code:code userInfo:nil]);
        }
        return -1;
    }
    fcntl(fd, F_SETFL, flags & ~O_NONBLOCK);
    return fd;
}

/// A remote connection over a socket just connected to `address`:`port`, not yet activated.
static xpc_object_t _Nullable TPBCreateConnection(const TPBRemoteXPC *remote, NSString *address, uint16_t port, NSTimeInterval timeout, dispatch_queue_t queue, NSError **error) {
    int fd = TPBConnectSocket(address, port, timeout, error);
    if (fd < 0) return nil;
    // The connection owns the socket from here on and closes it when cancelled.
    xpc_object_t connection = (__bridge_transfer xpc_object_t)remote->create(fd, queue, remote->versionFlags(), TPBRemoteXPCModeFlags);
    if (!connection) {
        close(fd);
        if (error) *error = TPBMakeError(TPBErrorFrameworkUnavailable, @"RemoteXPC could not create a connection on the socket.", nil);
        return nil;
    }
    return connection;
}

static NSError *TPBClosedError(xpc_object_t event) {
    const char *description = xpc_get_type(event) == XPC_TYPE_ERROR ? xpc_dictionary_get_string(event, XPC_ERROR_KEY_DESCRIPTION) : NULL;
    NSString *reason = description ? [NSString stringWithUTF8String:description] : @"closed";
    return TPBMakeError(TPBErrorConnectionClosed, [NSString stringWithFormat:@"The device closed the connection (%@).", reason], nil);
}

// MARK: - RemoteServiceDiscovery

@implementation TPBRemoteService

- (instancetype)initWithName:(NSString *)name port:(uint16_t)port features:(NSArray<NSString *> *)features
                  deviceUDID:(NSString *)udid acceptsDirectConnection:(BOOL)direct {
    if ((self = [super init])) {
        _name = [name copy];
        _port = port;
        _features = [features copy];
        _deviceUDID = [udid copy];
        _acceptsDirectConnection = direct;
    }
    return self;
}

- (NSString *)description {
    return [NSString stringWithFormat:@"%@ port %u (%@)", _name, _port, [_features componentsJoinedByString:@", "]];
}

@end

NSDictionary<NSString *, TPBRemoteService *> *TPBServicesFromHandshake(xpc_object_t message) {
    if (xpc_get_type(message) != XPC_TYPE_DICTIONARY) return nil;
    const char *type = xpc_dictionary_get_string(message, "MessageType");
    xpc_object_t services = xpc_dictionary_get_value(message, "Services");
    if (!type || strcmp(type, "Handshake") != 0 || !services || xpc_get_type(services) != XPC_TYPE_DICTIONARY) return nil;
    xpc_object_t device = xpc_dictionary_get_dictionary(message, "Properties");
    const char *identifier = device ? xpc_dictionary_get_string(device, "UniqueDeviceID") : NULL;
    NSString *udid = identifier ? [NSString stringWithUTF8String:identifier] : nil;
    NSMutableDictionary<NSString *, TPBRemoteService *> *result = [NSMutableDictionary dictionary];
    xpc_dictionary_apply(services, ^bool(const char *key, xpc_object_t value) {
        if (xpc_get_type(value) != XPC_TYPE_DICTIONARY) return true;
        NSString *name = [NSString stringWithUTF8String:key];
        // The port is a decimal string.
        const char *portText = xpc_dictionary_get_string(value, "Port");
        char *end = NULL;
        long port = portText ? strtol(portText, &end, 10) : 0;
        if (!end || *end || port < 1 || port > UINT16_MAX) port = 0;
        NSMutableArray<NSString *> *features = [NSMutableArray array];
        xpc_object_t properties = xpc_dictionary_get_dictionary(value, "Properties");
        xpc_object_t list = properties ? xpc_dictionary_get_value(properties, "Features") : nil;
        if (list && xpc_get_type(list) == XPC_TYPE_ARRAY) {
            xpc_array_apply(list, ^bool(size_t index, xpc_object_t item) {
                if (xpc_get_type(item) == XPC_TYPE_STRING) [features addObject:[NSString stringWithUTF8String:xpc_string_get_string_ptr(item)]];
                return true;
            });
        }
        BOOL direct = properties && xpc_dictionary_get_bool(properties, "UsesRemoteXPC")
            && !xpc_dictionary_get_bool(properties, "EncryptSocketData");
        result[name] = [[TPBRemoteService alloc] initWithName:name port:(uint16_t)port features:features
                                                  deviceUDID:udid acceptsDirectConnection:direct];
        return true;
    });
    return result;
}

void TPBReadServiceListing(NSString *address, uint16_t port, NSTimeInterval timeout,
                           void (^completion)(NSDictionary<NSString *, TPBRemoteService *> *, NSError *)) {
    dispatch_queue_t queue = dispatch_queue_create("dev.tether.physical.rsd", DISPATCH_QUEUE_SERIAL);
    dispatch_async(queue, ^{
        NSError *error = nil;
        const TPBRemoteXPC *remote = TPBLoadRemoteXPC(&error);
        xpc_object_t connection = remote ? TPBCreateConnection(remote, address, port, timeout, queue, &error) : nil;
        if (!connection) {
            completion(nil, error);
            return;
        }
        // Everything below runs on `queue`, so `finished` needs no lock.
        __block BOOL finished = NO;
        void (^finish)(NSDictionary *, NSError *) = ^(NSDictionary *services, NSError *failure) {
            if (finished) return;
            finished = YES;
            remote->cancel(connection);
            completion(services, failure);
        };
        remote->setEventHandler(connection, ^(xpc_object_t event) {
            if (xpc_get_type(event) == XPC_TYPE_ERROR) {
                finish(nil, TPBClosedError(event));
                return;
            }
            NSDictionary *services = TPBServicesFromHandshake(event);
            finish(services, services ? nil : TPBMakeError(TPBErrorUnexpectedReply, @"The device did not list its services.", nil));
        });
        remote->activate(connection);
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(timeout * NSEC_PER_SEC)), queue, ^{
            finish(nil, TPBMakeError(TPBErrorTimedOut, @"The device did not list its services in time.", nil));
        });
    });
}

// MARK: - dtuhidd messages

// The device's dtuhidd is the daemon simulators run for the same purpose, and takes the same
// messages: an XPC dictionary naming the event type, whether it is a barrier, the CoreDevice
// feature it belongs to, and the event. TetherSimulatorBridge builds these too, but it is a
// separate package tied to SimulatorKit, so the few builders are repeated here rather than
// shared. dtuhidd routes by message type; the feature only labels the message, and the
// digitizer's is the one that works for every type on a simulator.
static const char *const TPBDigitizerFeature = "com.apple.coredevice.feature.remote.hid.digitizer";

static xpc_object_t TPBMessage(const char *type, xpc_object_t payload) {
    xpc_object_t message = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_string(message, "messageType", type);
    xpc_dictionary_set_bool(message, "isBarrier", false);
    xpc_dictionary_set_string(message, "featureIdentifier", TPBDigitizerFeature);
    xpc_dictionary_set_value(message, "payload", payload);
    return message;
}

// HIDButtonState is 1-based: 0 is rejected by the daemon.
static uint64_t TPBButtonState(BOOL down) { return down ? 1 : 2; }

static xpc_object_t TPBPoint(CGPoint point) {
    xpc_object_t value = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_double(value, "x", point.x);
    xpc_dictionary_set_double(value, "y", point.y);
    return value;
}

/// `target` 0 is the device's main screen. dtuhidd tracks at most two contacts: `pointOne` and,
/// while a second finger is down, `pointTwo`.
static xpc_object_t TPBDigitizerMessage(CGPoint first, CGPoint second, BOOL hasSecond, TPBDigitizerEvent event, uint64_t edge) {
    xpc_object_t payload = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_value(payload, "pointOne", TPBPoint(first));
    if (hasSecond) xpc_dictionary_set_value(payload, "pointTwo", TPBPoint(second));
    xpc_dictionary_set_uint64(payload, "eventType", event);
    xpc_dictionary_set_uint64(payload, "edge", edge);
    xpc_dictionary_set_uint64(payload, "target", 0);
    return TPBMessage("IndigoDigitizerEvent", payload);
}

static xpc_object_t TPBButtonMessage(uint64_t page, uint64_t usage, BOOL down) {
    xpc_object_t payload = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_uint64(payload, "usagePage", page);
    xpc_dictionary_set_uint64(payload, "usageCode", usage);
    xpc_dictionary_set_uint64(payload, "state", TPBButtonState(down));
    return TPBMessage("IndigoButtonEvent", payload);
}

static xpc_object_t TPBKeyMessage(uint64_t usage, BOOL down) {
    xpc_object_t payload = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_uint64(payload, "usageCode", usage);
    xpc_dictionary_set_uint64(payload, "state", TPBButtonState(down));
    return TPBMessage("IndigoKeyboardButtonEvent", payload);
}

/// The Foundation equivalent of the XPC values these messages use.
static id TPBFoundationValue(xpc_object_t value) {
    xpc_type_t type = xpc_get_type(value);
    if (type == XPC_TYPE_DICTIONARY) {
        NSMutableDictionary *result = [NSMutableDictionary dictionary];
        xpc_dictionary_apply(value, ^bool(const char *key, xpc_object_t item) {
            result[[NSString stringWithUTF8String:key]] = TPBFoundationValue(item);
            return true;
        });
        return result;
    }
    if (type == XPC_TYPE_STRING) return [NSString stringWithUTF8String:xpc_string_get_string_ptr(value)];
    if (type == XPC_TYPE_BOOL) return @(xpc_bool_get_value(value));
    if (type == XPC_TYPE_UINT64) return @(xpc_uint64_get_value(value));
    if (type == XPC_TYPE_INT64) return @(xpc_int64_get_value(value));
    if (type == XPC_TYPE_DOUBLE) return @(xpc_double_get_value(value));
    return [NSNull null];
}

NSDictionary<NSString *, id> *TPBDigitizerMessageSummary(CGPoint first, CGPoint second, BOOL hasSecond, TPBDigitizerEvent event, uint64_t edge) {
    return TPBFoundationValue(TPBDigitizerMessage(first, second, hasSecond, event, edge));
}

NSDictionary<NSString *, id> *TPBButtonMessageSummary(uint64_t page, uint64_t usage, BOOL down) {
    return TPBFoundationValue(TPBButtonMessage(page, usage, down));
}

NSDictionary<NSString *, id> *TPBKeyMessageSummary(uint64_t usage, BOOL down) {
    return TPBFoundationValue(TPBKeyMessage(usage, down));
}

// MARK: - The HID connection

@implementation TPBHIDConnection {
    const TPBRemoteXPC *_remote;
    xpc_object_t _connection;
    dispatch_queue_t _queue;
    os_unfair_lock _lock;
    BOOL _invalidated;
    BOOL _cancelled;
}

@synthesize invalidationHandler = _invalidationHandler;

- (instancetype)initWithRemote:(const TPBRemoteXPC *)remote connection:(xpc_object_t)connection queue:(dispatch_queue_t)queue {
    if ((self = [super init])) {
        _remote = remote;
        _connection = connection;
        _queue = queue;
        _lock = OS_UNFAIR_LOCK_INIT;
    }
    return self;
}

+ (void)openToAddress:(NSString *)address port:(uint16_t)port timeout:(NSTimeInterval)timeout completion:(void (^)(TPBHIDConnection *, NSError *))completion {
    dispatch_queue_t queue = dispatch_queue_create("dev.tether.physical.hid", DISPATCH_QUEUE_SERIAL);
    dispatch_async(queue, ^{
        NSError *error = nil;
        const TPBRemoteXPC *remote = TPBLoadRemoteXPC(&error);
        xpc_object_t connection = remote ? TPBCreateConnection(remote, address, port, timeout, queue, &error) : nil;
        if (!connection) {
            completion(nil, error);
            return;
        }
        TPBHIDConnection *hid = [[TPBHIDConnection alloc] initWithRemote:remote connection:connection queue:queue];
        // Everything below runs on `queue`, so these need no lock. `pending` holds the new
        // connection until the open settles; the blocks the connection keeps hold no strong
        // reference to it afterwards, so it is freed (and closed) when its owner lets it go.
        __block TPBHIDConnection *pending = hid;
        __block BOOL settled = NO;
        void (^settle)(NSError *) = ^(NSError *result) {
            if (settled) return;
            settled = YES;
            TPBHIDConnection *opened = pending;
            pending = nil;
            if (result) {
                [opened markInvalidated];
                [opened cancelConnection];
                completion(nil, result);
            } else {
                completion(opened, nil);
            }
        };
        __weak TPBHIDConnection *weakHID = hid;
        remote->setEventHandler(connection, ^(xpc_object_t event) {
            // dtuhidd sends nothing but protocol traffic; only errors matter.
            if (xpc_get_type(event) != XPC_TYPE_ERROR) return;
            NSError *closed = TPBClosedError(event);
            if (!settled) {
                settle(closed);
                return;
            }
            [weakHID connectionClosed:closed];
        });
        remote->activate(connection);
        // A barrier runs once the handshake has been settled either way. When it failed, the
        // error event follows on this queue at once; give it a moment to arrive.
        remote->barrier(connection, ^{
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 100 * NSEC_PER_MSEC), queue, ^{ settle(nil); });
        });
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(timeout * NSEC_PER_SEC)), queue, ^{
            settle(TPBMakeError(TPBErrorTimedOut, @"The device's input service did not answer in time.", nil));
        });
    });
}

- (BOOL)isInvalidated {
    os_unfair_lock_lock(&_lock);
    BOOL invalidated = _invalidated;
    os_unfair_lock_unlock(&_lock);
    return invalidated;
}

/// Marks the connection unusable; returns whether it was usable until now.
- (BOOL)markInvalidated {
    os_unfair_lock_lock(&_lock);
    BOOL was = _invalidated;
    _invalidated = YES;
    os_unfair_lock_unlock(&_lock);
    return !was;
}

/// Cancels the RemoteXPC connection, once, which closes the socket.
- (void)cancelConnection {
    os_unfair_lock_lock(&_lock);
    BOOL was = _cancelled;
    _cancelled = YES;
    os_unfair_lock_unlock(&_lock);
    if (!was) _remote->cancel(_connection);
}

- (void)connectionClosed:(NSError *)error {
    [self cancelConnection];
    if (![self markInvalidated]) return;
    void (^handler)(NSError *) = self.invalidationHandler;
    if (handler) handler(error);
}

- (BOOL)send:(xpc_object_t)message error:(NSError **)error {
    // Checked and sent under the lock, so nothing is sent after `invalidate` returns.
    os_unfair_lock_lock(&_lock);
    BOOL invalidated = _invalidated;
    if (!invalidated) _remote->send(_connection, message);
    os_unfair_lock_unlock(&_lock);
    if (invalidated) {
        if (error) *error = TPBMakeError(TPBErrorInvalidated, @"The connection to the device's input service is closed.", nil);
        return NO;
    }
    return YES;
}

- (BOOL)sendDigitizerFrameWithFirst:(CGPoint)first second:(CGPoint)second hasSecond:(BOOL)hasSecond event:(TPBDigitizerEvent)event edge:(uint64_t)edge error:(NSError **)error {
    return [self send:TPBDigitizerMessage(first, second, hasSecond, event, edge) error:error];
}

- (BOOL)sendButtonWithPage:(uint64_t)page usage:(uint64_t)usage down:(BOOL)down error:(NSError **)error {
    return [self send:TPBButtonMessage(page, usage, down) error:error];
}

- (BOOL)sendKeyWithUsage:(uint64_t)usage down:(BOOL)down error:(NSError **)error {
    return [self send:TPBKeyMessage(usage, down) error:error];
}

- (void)flushWithCompletion:(void (^)(void))completion {
    if (self.isInvalidated) {
        dispatch_async(_queue, completion);
        return;
    }
    _remote->barrier(_connection, completion);
}

- (void)invalidate {
    if (![self markInvalidated]) return;
    // Cancelling at once could drop the last frames (a finger's lift); write them first. The
    // barrier keeps the connection alive until then.
    _remote->barrier(_connection, ^{ [self cancelConnection]; });
}

- (void)dealloc {
    [self cancelConnection];
}

@end
