#import "TSBPrivate.h"

#import <os/lock.h>

// dthidd answers two requests on its orientation service, both as an XPC dictionary whose
// `payload` names the request: `{currentOrientation: {}}` and `{changeOrientation: {_0: name}}`.
// Both replies carry `currentDeviceOrientation`. Other payloads crash the daemon (launchd then
// restarts it), so nothing else is ever sent.
static NSString *const TSBOrientationService = @"com.apple.coredevice.feature.remote.devicecontrol.orientation";

@implementation TSBOrientationClient {
    id _simDevice;
    dispatch_queue_t _queue;
    os_unfair_lock _lock;
    xpc_connection_t _connection;
    BOOL _invalidated;
}

- (instancetype)initWithDevice:(TSBDevice *)device error:(NSError **)error {
    self = [super init];
    if (!self) return nil;
    _simDevice = device.simDevice;
    _queue = dispatch_queue_create("dev.tether.simulator.orientation", DISPATCH_QUEUE_SERIAL);
    _lock = OS_UNFAIR_LOCK_INIT;
    // Connecting once up front tells the caller whether this runtime has the service at all.
    if (![self connectionWithError:error]) return nil;
    return self;
}

/// The live connection, made again after the daemon went away.
- (xpc_connection_t)connectionWithError:(NSError **)error {
    os_unfair_lock_lock(&_lock);
    xpc_connection_t connection = _connection;
    BOOL invalidated = _invalidated;
    os_unfair_lock_unlock(&_lock);
    if (invalidated) {
        if (error) *error = TSBMakeError(TSBErrorInvalidated, @"The orientation connection was closed.", nil);
        return nil;
    }
    if (connection) return connection;
    connection = TSBConnectToGuestService(_simDevice, TSBOrientationService, error);
    if (!connection) return nil;
    xpc_connection_set_target_queue(connection, _queue);
    __weak TSBOrientationClient *weakSelf = self;
    xpc_connection_t created = connection;
    xpc_connection_set_event_handler(connection, ^(xpc_object_t event) {
        if (xpc_get_type(event) != XPC_TYPE_ERROR || event != XPC_ERROR_CONNECTION_INVALID) return;
        TSBOrientationClient *strongSelf = weakSelf;
        if (!strongSelf) return;
        os_unfair_lock_lock(&strongSelf->_lock);
        if (strongSelf->_connection == created) strongSelf->_connection = nil;
        os_unfair_lock_unlock(&strongSelf->_lock);
    });
    xpc_connection_resume(connection);
    os_unfair_lock_lock(&_lock);
    _connection = connection;
    os_unfair_lock_unlock(&_lock);
    return connection;
}

- (void)sendPayload:(xpc_object_t)payload timeout:(NSTimeInterval)timeout completion:(void (^)(NSString *, NSError *))completion {
    NSError *error = nil;
    xpc_connection_t connection = [self connectionWithError:&error];
    if (!connection) {
        completion(nil, error);
        return;
    }
    xpc_object_t message = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_value(message, "payload", payload);
    // Exactly one of the reply and the timer calls `completion`.
    __block os_unfair_lock once = OS_UNFAIR_LOCK_INIT;
    __block BOOL finished = NO;
    BOOL (^claim)(void) = ^BOOL {
        os_unfair_lock_lock(&once);
        BOOL first = !finished;
        finished = YES;
        os_unfair_lock_unlock(&once);
        return first;
    };
    xpc_connection_send_message_with_reply(connection, message, _queue, ^(xpc_object_t reply) {
        if (!claim()) return;
        if (xpc_get_type(reply) == XPC_TYPE_ERROR) {
            const char *description = xpc_dictionary_get_string(reply, XPC_ERROR_KEY_DESCRIPTION);
            completion(nil, TSBMakeError(TSBErrorOperationFailed,
                                         [NSString stringWithFormat:@"The simulator's orientation service (dthidd) failed: %s", description ?: "no reply"], nil));
            return;
        }
        // Lying flat keeps the interface where it was; the non-flat value says where that is.
        const char *orientation = xpc_dictionary_get_string(reply, "currentDeviceNonFlatOrientation") ?: xpc_dictionary_get_string(reply, "currentDeviceOrientation");
        if (!orientation) {
            completion(nil, TSBMakeError(TSBErrorAPIMismatch, @"The simulator's orientation service answered without an orientation.", nil));
            return;
        }
        completion(@(orientation), nil);
    });
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(timeout * NSEC_PER_SEC)), _queue, ^{
        if (claim()) completion(nil, TSBMakeError(TSBErrorTimedOut, @"the simulator's orientation service", nil));
    });
}

- (void)currentOrientationWithTimeout:(NSTimeInterval)timeout completion:(void (^)(NSString *, NSError *))completion {
    xpc_object_t payload = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_value(payload, "currentOrientation", xpc_dictionary_create(NULL, NULL, 0));
    [self sendPayload:payload timeout:timeout completion:completion];
}

- (void)setOrientation:(NSString *)orientation timeout:(NSTimeInterval)timeout completion:(void (^)(NSString *, NSError *))completion {
    xpc_object_t change = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_string(change, "_0", orientation.UTF8String);
    xpc_object_t payload = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_value(payload, "changeOrientation", change);
    [self sendPayload:payload timeout:timeout completion:completion];
}

- (void)invalidate {
    os_unfair_lock_lock(&_lock);
    _invalidated = YES;
    xpc_connection_t connection = _connection;
    _connection = nil;
    os_unfair_lock_unlock(&_lock);
    if (connection) xpc_connection_cancel(connection);
}

- (void)dealloc {
    if (_connection) xpc_connection_cancel(_connection);
}

@end
