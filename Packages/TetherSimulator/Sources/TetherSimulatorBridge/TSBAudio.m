#import "TSBPrivate.h"

#import <objc/runtime.h>
#import <os/lock.h>

NSString *const TSBAudioSystemDefaultUID = @"__sim__hostUseSystemDefaultDeviceUID";

/// The scopes `routeGuestDeviceScope:` takes, found by trying them: 1 routes input, 2 output.
static const unsigned long long TSBAudioScopeInput = 1;
static const unsigned long long TSBAudioScopeOutput = 2;

@implementation TSBAudioRoutes {
    id<TSBSimAudioHostRoutable> _port;
}

+ (instancetype)routesOfDevice:(TSBDevice *)device error:(NSError **)error {
    Protocol *routable = objc_getProtocol("SimAudioHostRoutable");
    if (!routable) {
        if (error) *error = TSBMakeError(TSBErrorAPIMismatch, @"CoreSimulator has no SimAudioHostRoutable protocol.", nil);
        return nil;
    }
    id simDevice = device.simDevice;
    if (!TSBRequireObjectResponds(simDevice, @[ @"io" ], @"SimDevice", error)) return nil;
    @try {
        id io = [(id<TSBSimDevice>)simDevice io];
        if (!TSBRequireObjectResponds(io, @[ @"ioPorts" ], @"SimDeviceIO", error)) return nil;
        for (id port in [(id<TSBSimDeviceIO>)io ioPorts]) {
            if (![port respondsToSelector:@selector(descriptor)]) continue;
            id descriptor = [(id<TSBSimDeviceIOPort>)port descriptor];
            if (![descriptor conformsToProtocol:routable]) continue;
            if (!TSBRequireObjectResponds(descriptor, @[ @"guestOutputHostDeviceUID", @"guestInputHostDeviceUID", @"routeGuestDeviceScope:toHostDeviceUID:completionQueue:completionHandler:" ], @"SimAudioHostRoutable", error)) return nil;
            TSBAudioRoutes *routes = [[self alloc] initPrivate];
            routes->_port = descriptor;
            return routes;
        }
        if (error) *error = TSBMakeError(TSBErrorAPIMismatch, @"The simulator has no audio routing port.", nil);
        return nil;
    } @catch (NSException *exception) {
        if (error) *error = TSBErrorFromException(exception, @"Finding the audio port");
        return nil;
    }
}

- (instancetype)initPrivate {
    return [super init];
}

- (NSString *)hostDeviceUIDForInput:(BOOL)input error:(NSError **)error {
    @try {
        id uid = input ? [_port guestInputHostDeviceUID] : [_port guestOutputHostDeviceUID];
        if ([uid isKindOfClass:[NSString class]]) return uid;
        if (error) *error = TSBMakeError(TSBErrorOperationFailed, @"The simulator did not report its audio route.", nil);
        return nil;
    } @catch (NSException *exception) {
        if (error) *error = TSBErrorFromException(exception, @"Reading the audio route");
        return nil;
    }
}

- (void)routeInput:(BOOL)input toHostDeviceUID:(NSString *)uid timeout:(NSTimeInterval)timeout completion:(void (^)(NSError *))completion {
    __block os_unfair_lock once = OS_UNFAIR_LOCK_INIT;
    __block BOOL finished = NO;
    void (^finish)(NSError *) = ^(NSError *error) {
        os_unfair_lock_lock(&once);
        BOOL first = !finished;
        finished = YES;
        os_unfair_lock_unlock(&once);
        if (first) completion(error);
    };
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(timeout * NSEC_PER_SEC)), dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        finish(TSBMakeError(TSBErrorTimedOut, @"The simulator did not answer the audio route change in time.", nil));
    });
    @try {
        [_port routeGuestDeviceScope:input ? TSBAudioScopeInput : TSBAudioScopeOutput
                     toHostDeviceUID:uid
                     completionQueue:dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0)
                   completionHandler:^(NSError *error) {
                       finish(error ? TSBMakeError(TSBErrorOperationFailed, error.localizedDescription ?: @"The audio route did not change.", error) : nil);
                   }];
    } @catch (NSException *exception) {
        finish(TSBErrorFromException(exception, @"Changing the audio route"));
    }
}

@end
